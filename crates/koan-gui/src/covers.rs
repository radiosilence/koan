//! Record sleeves, fetched once per record and size, the ones drawn last kept
//! (`KEPT_BYTES`).
//!
//! Keyed by album rather than track: every row of a record shares one image.
//! A view that draws sleeves observes `Covers` and is redrawn as they land.
//! Each is decoded to the renderer's pixel format on the background executor,
//! so drawing one is a texture upload and never a decode on the main thread. It
//! is a still, no larger than was asked for, whatever a server sends.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};

use koan_kit::app::image::RenderImage;
use koan_kit::app::*;

use crate::components::CoverArt;
use crate::engine::engine;
use crate::pictures::{bytes, decode};

enum Held {
    /// Asked for and waiting its turn, or being fetched.
    Loading,
    /// Decoded, with when it was last drawn, by `Covers::tick`.
    Ready(Arc<RenderImage>, Cell<u64>),
    /// The record has no cover, or it would not decode.
    Missing,
    /// The engine failed to fetch it, a server out of reach say: asked
    /// again when drawn after `RETRY`.
    Failed(Instant),
}

/// How many sleeves are fetched at once. Each fetch holds one of the
/// engine's blocking threads and, on a remote library, an HTTP request.
const IN_FLIGHT: usize = 4;
/// How many asks wait their turn. A list scrolled fast asks for more than
/// it shows; past this the oldest asks are forgotten, and asked again if
/// their rows are drawn again.
const WAITING: usize = 48;
/// What decoded sleeves may hold, beside the one the viewer shows. Past this
/// the one drawn longest ago is dropped, its texture with it, and fetched
/// again if drawn again. A row's takes some tens of kilobytes, so what is on
/// screen is a small part of it.
const KEPT_BYTES: usize = 32 << 20;
/// How long after the viewer closes its cover is dropped: past the last frame
/// that drew it.
const LET_GO_AFTER: Duration = Duration::from_millis(600);
const RETRY: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Covers {
    held: HashMap<(i64, u32), Held>,
    /// Newest first: what is on screen now goes before what scrolled past.
    waiting: VecDeque<(i64, u32)>,
    running: usize,
    /// The sleeve the viewer shows. As large as the window, it would push out
    /// every row's, so it does not count against `KEPT_BYTES`.
    viewed: Option<(i64, u32)>,
    /// Those it showed a moment ago, which do not count either, each with what
    /// lets it go once no frame can be drawing it.
    leaving: HashMap<(i64, u32), Task<()>>,
    tick: Cell<u64>,
    /// Moves when every sleeve is dropped, so a fetch begun before lands
    /// nowhere.
    generation: u64,
    /// Moves for a record each time the library loses it, so a fetch begun
    /// before brings another record's sleeve, or none, and is dropped; a
    /// fetch asked for since is not.
    forgotten: HashMap<i64, u64>,
}

#[derive(Clone)]
pub struct CoversHandle(pub Entity<Covers>);

impl Global for CoversHandle {}

impl Covers {
    pub fn install(cx: &mut App) {
        let covers = cx.new(|_| Covers::default());
        cx.set_global(CoversHandle(covers));
    }

    /// The sleeve if it has landed, loading while it is on its way (asked
    /// for here if it was not), or missing.
    fn get(this: &Entity<Self>, album_id: i64, size: u32, cx: &mut App) -> CoverArt {
        let key = (album_id, size);
        let covers = this.read(cx);
        match covers.held.get(&key) {
            Some(Held::Ready(image, drawn)) => {
                let tick = covers.tick.get() + 1;
                covers.tick.set(tick);
                drawn.set(tick);
                return CoverArt::Image(image.clone());
            }
            Some(Held::Loading) => return CoverArt::Loading,
            Some(Held::Missing) => return CoverArt::Missing,
            Some(Held::Failed(at)) if at.elapsed() < RETRY => return CoverArt::Missing,
            Some(Held::Failed(_)) | None => {}
        }
        this.update(cx, |covers, cx| {
            covers.held.insert(key, Held::Loading);
            covers.waiting.push_front(key);
            if covers.waiting.len() > WAITING
                && let Some(forgotten) = covers.waiting.pop_back()
            {
                covers.held.remove(&forgotten);
            }
            covers.pump(cx);
        });
        CoverArt::Loading
    }

    /// Drops every sleeve: the library's ids now name other records, as
    /// after the index is rebuilt, which hands them out from 1 again.
    pub fn purge(cx: &mut App) {
        let Some(CoversHandle(covers)) = cx.try_global::<CoversHandle>().cloned() else {
            return;
        };
        covers.update(cx, |covers, cx| {
            covers.generation += 1;
            covers.waiting.clear();
            covers.leaving.clear();
            for (_, held) in covers.held.drain() {
                if let Held::Ready(image, _) = held {
                    cx.drop_image(image, None);
                }
            }
            cx.notify();
        });
    }

    /// Forgets the sleeves of records the library lost (`art_evictions`),
    /// whose ids may come back as other records.
    pub fn forget(albums: &[i64], cx: &mut App) {
        let Some(CoversHandle(covers)) = cx.try_global::<CoversHandle>().cloned() else {
            return;
        };
        let albums: HashSet<i64> = albums.iter().copied().collect();
        covers.update(cx, |covers, cx| {
            let keys: Vec<(i64, u32)> = covers
                .held
                .keys()
                .filter(|(album, _)| albums.contains(album))
                .copied()
                .collect();
            for album in &albums {
                *covers.forgotten.entry(*album).or_default() += 1;
            }
            covers.waiting.retain(|key| !albums.contains(&key.0));
            covers.leaving.retain(|key, _| !albums.contains(&key.0));
            for key in keys {
                // Every state goes, a fetch's `Loading` included, so the next
                // draw asks again under the new epoch.
                covers.drop_held(key, cx);
            }
            cx.notify();
        });
    }

    /// Forgets `key`, its texture with it.
    fn drop_held(&mut self, key: (i64, u32), cx: &mut Context<Self>) {
        if let Some(Held::Ready(image, _)) = self.held.remove(&key) {
            cx.drop_image(image, None);
        }
    }

    /// Keeps a sleeve that has been decoded.
    fn land(&mut self, key: (i64, u32), image: Arc<RenderImage>, cx: &mut Context<Self>) {
        let tick = self.tick.get() + 1;
        self.tick.set(tick);
        self.held.insert(key, Held::Ready(image, Cell::new(tick)));
        self.evict(cx);
    }

    /// Drops the sleeves drawn longest ago while they hold more than
    /// `KEPT_BYTES`. Neither counted nor dropped are the viewer's, and one held
    /// elsewhere too: by a view showing it, which may not draw again for a
    /// while.
    fn evict(&mut self, cx: &mut Context<Self>) {
        let mut loose: Vec<(u64, (i64, u32), usize)> = self
            .held
            .iter()
            .filter(|(key, _)| self.viewed != Some(**key) && !self.leaving.contains_key(*key))
            .filter_map(|(key, held)| match held {
                Held::Ready(image, drawn) if Arc::strong_count(image) == 1 => {
                    Some((drawn.get(), *key, bytes(image)))
                }
                _ => None,
            })
            .collect();
        let mut kept: usize = loose.iter().map(|(_, _, size)| size).sum();
        if kept <= KEPT_BYTES {
            return;
        }
        loose.sort_unstable();
        for (drawn, key, size) in loose {
            // The newest is what was just asked for.
            if kept <= KEPT_BYTES || drawn == self.tick.get() {
                return;
            }
            self.drop_held(key, cx);
            kept -= size;
        }
    }

    /// The viewer shows `key`, or nothing; what it showed before goes once no
    /// frame can be drawing it.
    fn view(&mut self, key: Option<(i64, u32)>, cx: &mut Context<Self>) {
        if self.viewed == key {
            return;
        }
        if let Some(key) = &key {
            self.leaving.remove(key);
        }
        let Some(before) = std::mem::replace(&mut self.viewed, key) else {
            return;
        };
        let goes = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LET_GO_AFTER).await;
            this.update(cx, |covers, cx| covers.let_go(before, cx)).ok();
        });
        self.leaving.insert(before, goes);
    }

    /// The viewer is done with `key`. One still on its way lands nowhere.
    fn let_go(&mut self, key: (i64, u32), cx: &mut Context<Self>) {
        self.leaving.remove(&key);
        match self.held.get(&key) {
            // Whoever else shows it keeps it. After them it is the first to go,
            // before any row's.
            Some(Held::Ready(image, drawn)) if Arc::strong_count(image) > 1 => drawn.set(0),
            _ => {
                self.waiting.retain(|waiting| *waiting != key);
                self.drop_held(key, cx);
            }
        }
    }

    /// Starts the newest waiting fetches while there is room.
    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.running < IN_FLIGHT {
            let Some((album_id, size)) = self.waiting.pop_front() else {
                return;
            };
            self.running += 1;
            let fetch = engine(cx).album_cover_art(album_id, Some(size));
            let background = cx.background_executor().clone();
            let generation = self.generation;
            let forgotten = self.forgotten.get(&album_id).copied();
            cx.spawn(async move |this, cx| {
                let held = background
                    .spawn(async move {
                        let art = match fetch.await {
                            Ok(Some(art)) => art,
                            Ok(None) => return Held::Missing,
                            Err(e) => {
                                log::debug!("cover for album {album_id}: {e}");
                                return Held::Failed(Instant::now());
                            }
                        };
                        match decode(&art.data, size) {
                            Some(image) => Held::Ready(Arc::new(image), Cell::new(0)),
                            None => {
                                log::debug!("cover for album {album_id} would not decode");
                                Held::Missing
                            }
                        }
                    })
                    .await;
                this.update(cx, |covers, cx| {
                    covers.running -= 1;
                    let key = (album_id, size);
                    if covers.generation != generation
                        || covers.forgotten.get(&album_id).copied() != forgotten
                        || !matches!(covers.held.get(&key), Some(Held::Loading))
                    {
                        if let Held::Ready(image, _) = held {
                            cx.drop_image(image, None);
                        }
                        covers.pump(cx);
                        return;
                    }
                    // Only a sleeve that landed changes what is drawn; a miss
                    // leaves the placeholder that was already there.
                    let failed = matches!(held, Held::Failed(_));
                    if let Held::Ready(image, _) = held {
                        covers.land(key, image, cx);
                        cx.notify();
                    } else {
                        covers.held.insert(key, held);
                    }
                    covers.pump(cx);
                    // Drawn again once the wait is up, so a view that does
                    // not redraw on its own asks for the sleeve again.
                    if failed {
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(RETRY).await;
                            this.update(cx, |_, cx| cx.notify()).ok();
                        })
                        .detach();
                    }
                })
                .ok();
            })
            .detach();
        }
    }
}

/// The sleeve for `album_id` drawn at `side` points on a display of
/// `scale`, if it has landed; asks for it otherwise. A view that keeps the
/// image while it shows it keeps it from being evicted.
pub fn image(
    album_id: Option<i64>,
    side: Pixels,
    scale: f32,
    cx: &mut App,
) -> Option<Arc<RenderImage>> {
    match art(album_id, side, scale, cx) {
        CoverArt::Image(image) => Some(image),
        _ => None,
    }
}

/// What a record's sleeve shows at `side` points on a display of `scale`:
/// the picture, loading while it is on its way, or missing.
pub fn art(album_id: Option<i64>, side: Pixels, scale: f32, cx: &mut App) -> CoverArt {
    let Some(album_id) = album_id else {
        return CoverArt::Missing;
    };
    let covers = cx.global::<CoversHandle>().0.clone();
    Covers::get(&covers, album_id, pixels(side, scale), cx)
}

/// The sleeve for `album_id` as the viewer shows it, `side` points large on a
/// display of `scale`: kept until the viewer shows another, or closes
/// (`viewer_closed`).
pub fn viewed(album_id: i64, side: Pixels, scale: f32, cx: &mut App) -> CoverArt {
    let covers = cx.global::<CoversHandle>().0.clone();
    let size = pixels(side, scale);
    covers.update(cx, |covers, cx| covers.view(Some((album_id, size)), cx));
    Covers::get(&covers, album_id, size, cx)
}

/// The viewer shows no sleeve now.
pub fn viewer_closed(cx: &mut App) {
    if let Some(CoversHandle(covers)) = cx.try_global::<CoversHandle>().cloned() {
        covers.update(cx, |covers, cx| covers.view(None, cx));
    }
}

fn pixels(side: Pixels, scale: f32) -> u32 {
    (f32::from(side) * scale).ceil() as u32
}

#[cfg(test)]
mod tests {
    use koan_kit::app::test::TestAppContext;
    use smallvec::smallvec;

    use super::*;

    fn installed(cx: &mut TestAppContext) -> Entity<Covers> {
        cx.update(|cx| {
            Covers::install(cx);
            cx.global::<CoversHandle>().0.clone()
        })
    }

    fn land(covers: &Entity<Covers>, album: i64, side: u32, cx: &mut TestAppContext) {
        covers.update(cx, |covers, cx| {
            let pixels = ::image::Frame::new(::image::RgbaImage::new(side, side));
            let image = Arc::new(RenderImage::new(smallvec![pixels]));
            covers.land((album, side), image, cx);
        });
    }

    fn view(covers: &Entity<Covers>, key: Option<(i64, u32)>, cx: &mut TestAppContext) {
        covers.update(cx, |covers, cx| covers.view(key, cx));
        cx.run_until_parked();
    }

    fn wait(by: Duration, cx: &mut TestAppContext) {
        cx.advance_clock(by);
        cx.run_until_parked();
    }

    fn albums(covers: &Entity<Covers>, cx: &mut TestAppContext) -> Vec<i64> {
        let mut held: Vec<i64> =
            covers.read_with(cx, |covers, _| covers.held.keys().map(|k| k.0).collect());
        held.sort();
        held
    }

    #[koan_kit::app::test::test]
    fn sleeves_are_kept_by_their_size(cx: &mut TestAppContext) {
        let covers = installed(cx);
        // Four megabytes each: eight fit.
        for album in 1..=8 {
            land(&covers, album, 1024, cx);
        }
        assert_eq!(albums(&covers, cx), [1, 2, 3, 4, 5, 6, 7, 8]);
        // Drawn again, the first outlasts the second.
        cx.update(|cx| Covers::get(&covers, 1, 1024, cx));
        land(&covers, 9, 1024, cx);
        assert_eq!(albums(&covers, cx), [1, 3, 4, 5, 6, 7, 8, 9]);
    }

    #[koan_kit::app::test::test]
    fn the_viewers_cover_pushes_nothing_out_and_goes_with_it(cx: &mut TestAppContext) {
        let covers = installed(cx);
        for album in 1..=8 {
            land(&covers, album, 1024, cx);
        }
        // Larger than all that is kept.
        view(&covers, Some((9, 3072)), cx);
        land(&covers, 9, 3072, cx);
        assert_eq!(albums(&covers, cx).len(), 9);
        cx.update(viewer_closed);
        cx.run_until_parked();
        land(&covers, 10, 16, cx);
        assert_eq!(albums(&covers, cx), [2, 3, 4, 5, 6, 7, 8, 9, 10]);
        wait(LET_GO_AFTER, cx);
        assert_eq!(albums(&covers, cx), [2, 3, 4, 5, 6, 7, 8, 10]);
    }

    #[koan_kit::app::test::test]
    fn a_cover_opened_again_at_once_stays(cx: &mut TestAppContext) {
        let covers = installed(cx);
        view(&covers, Some((9, 1024)), cx);
        land(&covers, 9, 1024, cx);
        view(&covers, None, cx);
        view(&covers, Some((9, 1024)), cx);
        wait(LET_GO_AFTER, cx);
        assert_eq!(albums(&covers, cx), [9]);
    }

    /// Each close has the whole of its time, however soon it follows another.
    #[koan_kit::app::test::test]
    fn a_cover_opened_and_closed_again_goes_after_the_last(cx: &mut TestAppContext) {
        let covers = installed(cx);
        view(&covers, Some((9, 1024)), cx);
        land(&covers, 9, 1024, cx);
        view(&covers, None, cx);
        wait(LET_GO_AFTER / 2, cx);
        view(&covers, Some((9, 1024)), cx);
        wait(LET_GO_AFTER / 4, cx);
        view(&covers, None, cx);
        wait(LET_GO_AFTER / 2, cx);
        assert_eq!(albums(&covers, cx), [9], "the first close is past");
        wait(LET_GO_AFTER / 2, cx);
        assert!(albums(&covers, cx).is_empty());
    }

    #[koan_kit::app::test::test]
    fn a_purge_leaves_nothing_to_drop_what_lands_after(cx: &mut TestAppContext) {
        let covers = installed(cx);
        view(&covers, Some((9, 1024)), cx);
        land(&covers, 9, 1024, cx);
        view(&covers, None, cx);
        cx.update(Covers::purge);
        land(&covers, 9, 1024, cx);
        wait(LET_GO_AFTER, cx);
        assert_eq!(albums(&covers, cx), [9]);
    }

    /// What the viewer showed and another view still does.
    #[koan_kit::app::test::test]
    fn a_cover_shown_elsewhere_too_costs_the_rows_nothing(cx: &mut TestAppContext) {
        let covers = installed(cx);
        for album in 1..=7 {
            land(&covers, album, 1024, cx);
        }
        view(&covers, Some((9, 3072)), cx);
        land(&covers, 9, 3072, cx);
        let elsewhere = cx.update(|cx| Covers::get(&covers, 9, 3072, cx));
        view(&covers, None, cx);
        wait(LET_GO_AFTER, cx);
        land(&covers, 10, 16, cx);
        assert_eq!(albums(&covers, cx), [1, 2, 3, 4, 5, 6, 7, 9, 10]);
        // Let go of there, it is the first to go.
        drop(elsewhere);
        land(&covers, 11, 16, cx);
        assert_eq!(albums(&covers, cx), [1, 2, 3, 4, 5, 6, 7, 10, 11]);
    }
}
