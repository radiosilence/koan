//! Further pictures of an artist, whole and at whatever shape they are, for
//! the row on their page and the gallery it opens (`artwork`). Each says which
//! it shows (`show`), and what none does goes but for the last few (`RETAIN`).
//! Never on disk: they are listed afresh each time a page opens.
//!
//! A view that draws one observes `Pictures` and is redrawn as they land.

use std::cell::Cell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::Cursor;
use std::sync::Arc;
use std::time::{Duration, Instant};

use koan_kit::app::image::RenderImage;
use koan_kit::app::*;
use smallvec::smallvec;

use crate::components::{CoverArt, Masthead};
use crate::engine::engine;
use crate::theme::Motion;

/// Fetches at once: they are other people's servers.
const IN_FLIGHT: usize = 4;
/// What decoded pictures may hold, beside the whole ones on show. Past it the
/// one drawn longest ago goes.
const KEPT_BYTES: usize = 160 << 20;
/// What stays beside the pictures shown, for a page gone back to.
const RETAIN: usize = 32 << 20;
/// How long after a page or the viewer goes its pictures are let go: past the
/// last frame that drew them.
const LET_GO_AFTER: Duration = Duration::from_millis(600);
/// The longest side a picture is decoded at, whole and in a page's row. One
/// size each, whatever the window's, so resizing it fetches nothing again.
const WHOLE: u32 = 3072;
const SMALL: u32 = 1024;
/// How long until a fetch that failed is tried again.
const RETRY: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    id: i64,
    /// The original, rather than the small rendition the row is made of.
    whole: bool,
}

enum Held {
    Loading,
    /// Asked for again, having failed.
    Retrying,
    /// Here since then, and last drawn at that tick.
    Ready(Arc<RenderImage>, Instant, Cell<u64>),
    /// There is none, or it would not decode.
    Missing,
    Failed(Instant),
}

#[derive(Default)]
pub struct Pictures {
    held: HashMap<Key, Held>,
    waiting: VecDeque<Key>,
    running: usize,
    tick: Cell<u64>,
    /// What each page, and the viewer, shows.
    shown: HashMap<EntityId, HashSet<Key>>,
    trimming: Option<Task<()>>,
}

struct PicturesHandle(Entity<Pictures>);

impl Global for PicturesHandle {}

pub fn pictures(cx: &mut App) -> Entity<Pictures> {
    if let Some(handle) = cx.try_global::<PicturesHandle>() {
        return handle.0.clone();
    }
    let entity = cx.new(|_| Pictures::default());
    cx.set_global(PicturesHandle(entity.clone()));
    entity
}

/// Whether `owner` shows any pictures.
#[cfg(test)]
pub fn shown_by(owner: EntityId, cx: &mut App) -> bool {
    pictures(cx).read(cx).shown.contains_key(&owner)
}

/// Has it that there is nothing at `ids`, so that nothing is fetched.
#[cfg(test)]
pub fn none_there(ids: impl IntoIterator<Item = i64>, cx: &mut App) {
    pictures(cx).update(cx, |pictures, _| {
        for id in ids {
            for whole in [false, true] {
                pictures.held.insert(Key { id, whole }, Held::Missing);
            }
        }
    });
}

/// The picture `id`, asked for if it is not here.
pub fn art(id: i64, whole: bool, cx: &mut App) -> CoverArt {
    let key = Key { id, whole };
    let pictures = pictures(cx);
    let held = pictures.read(cx);
    match held.held.get(&key) {
        Some(Held::Ready(image, _, drawn)) => {
            held.tick.set(held.tick.get() + 1);
            drawn.set(held.tick.get());
            return CoverArt::Image(image.clone());
        }
        Some(Held::Loading | Held::Retrying) => return CoverArt::Loading,
        Some(Held::Missing) => return CoverArt::Missing,
        Some(Held::Failed(at)) if at.elapsed() < RETRY => return CoverArt::Missing,
        Some(Held::Failed(_)) | None => {}
    }
    let asked = match held.held.get(&key) {
        Some(_) => Held::Retrying,
        None => Held::Loading,
    };
    pictures.update(cx, |pictures, cx| {
        pictures.held.insert(key, asked);
        pictures.waiting.push_back(key);
        pictures.pump(cx);
    });
    CoverArt::Loading
}

/// `owner` shows these pictures now, and no longer those it did before.
pub fn show(
    owner: EntityId,
    small: impl IntoIterator<Item = i64>,
    whole: impl IntoIterator<Item = i64>,
    cx: &mut App,
) {
    let small = small.into_iter().map(|id| Key { id, whole: false });
    let whole = whole.into_iter().map(|id| Key { id, whole: true });
    let keys: HashSet<Key> = small.chain(whole).collect();
    pictures(cx).update(cx, |pictures, cx| pictures.shows(owner, keys, cx));
}

/// `owner` shows no pictures now.
pub fn release(owner: EntityId, cx: &mut App) {
    pictures(cx).update(cx, |pictures, cx| {
        pictures.shows(owner, HashSet::new(), cx);
        pictures.shown.remove(&owner);
    });
}

/// The picture `id` as it has landed, small or whole.
pub fn landed(id: i64, cx: &mut App) -> Option<Arc<RenderImage>> {
    [false, true]
        .into_iter()
        .find_map(|whole| match art(id, whole, cx) {
            CoverArt::Image(image) => Some(image),
            _ => None,
        })
}

/// Whether the picture `id` landed so lately, small or whole, that a page first
/// drawn now is to show it coming up.
pub fn just_landed(id: i64, cx: &mut App) -> bool {
    let now = cx.background_executor().now();
    let held = &pictures(cx).read(cx).held;
    let landed = [false, true]
        .into_iter()
        .filter_map(|whole| match held.get(&Key { id, whole }) {
            Some(Held::Ready(_, at, _)) => Some(*at),
            _ => None,
        });
    landed
        .min()
        .is_some_and(|at| now.duration_since(at) < Motion::EMERGE)
}

/// What is known of a picture that may go across a page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Seen {
    /// On its way for the first time.
    Coming,
    /// Here, and this light (`Masthead::lightness`).
    Here(f64),
    /// There is none, or it failed: waited for no longer, though it is asked
    /// for again.
    Gone,
}

/// What is known of the picture `id`, asked for if it is not here: small, and
/// whole only where there is no small one.
pub fn seen(id: i64, cx: &mut App) -> Seen {
    for whole in [false, true] {
        if let CoverArt::Image(image) = art(id, whole, cx) {
            return Seen::Here(Masthead::lightness(&image));
        }
        let held = &pictures(cx).read(cx).held;
        if matches!(held.get(&Key { id, whole }), Some(Held::Loading)) {
            return Seen::Coming;
        }
    }
    Seen::Gone
}

/// The width and height of a picture that has landed, as decoded.
pub fn pixels(art: &CoverArt) -> Option<(f32, f32)> {
    let CoverArt::Image(image) = art else {
        return None;
    };
    let size = image.size(0);
    Some((size.width.0 as f32, size.height.0.max(1) as f32))
}

impl Pictures {
    fn pump(&mut self, cx: &mut Context<Self>) {
        while self.running < IN_FLIGHT
            && let Some(key) = self.waiting.pop_front()
        {
            self.running += 1;
            let fetch = engine(cx).picture(key.id, key.whole);
            let background = cx.background_executor().clone();
            cx.spawn(async move |this, cx| {
                let image = background
                    .spawn(async move {
                        let longest = if key.whole { WHOLE } else { SMALL };
                        let found = fetch.await?;
                        Ok::<_, koan_runtime::KoanError>(
                            found.and_then(|p| decode(&p.data, longest)),
                        )
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.running -= 1;
                    match image {
                        Ok(Some(image)) => this.land(key, image, cx),
                        Ok(None) => {
                            this.held.insert(key, Held::Missing);
                        }
                        Err(e) => {
                            log::info!("picture {}: {e}", key.id);
                            // Drawn again once the wait is up, to ask again.
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(RETRY).await;
                                this.update(cx, |_, cx| cx.notify()).ok();
                            })
                            .detach();
                            this.held.insert(key, Held::Failed(Instant::now()));
                        }
                    }
                    this.pump(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    /// `owner` shows `keys` now. What it showed and nobody does any more is
    /// not fetched, if it was still waiting its turn.
    fn shows(&mut self, owner: EntityId, keys: HashSet<Key>, cx: &mut Context<Self>) {
        if self.shown.get(&owner) == Some(&keys) {
            return;
        }
        let before = self.shown.insert(owner, keys).unwrap_or_default();
        let gone: HashSet<Key> = before
            .into_iter()
            .filter(|key| !self.is_shown(key))
            .collect();
        self.waiting.retain(|key| {
            !gone.contains(key) || {
                self.held.remove(key);
                false
            }
        });
        self.trim_later(cx);
    }

    /// Keeps a picture that has been decoded.
    fn land(&mut self, key: Key, image: RenderImage, cx: &mut Context<Self>) {
        self.tick.set(self.tick.get() + 1);
        let tick = Cell::new(self.tick.get());
        let now = cx.background_executor().now();
        self.held
            .insert(key, Held::Ready(Arc::new(image), now, tick));
        self.evict(KEPT_BYTES, cx);
        // One already coming is not put off by each that lands.
        if self.trimming.is_none() {
            self.trim_later(cx);
        }
    }

    fn is_shown(&self, key: &Key) -> bool {
        self.shown.values().any(|keys| keys.contains(key))
    }

    /// The pictures that count against what may be kept, and can go. A whole
    /// one on show is neither: dropped, it would be fetched again at once and
    /// push out the next. Nor is one held elsewhere too, which is on screen.
    fn loose(&self) -> Vec<Loose> {
        self.held
            .iter()
            .filter_map(|(key, held)| {
                let Held::Ready(image, _, drawn) = held else {
                    return None;
                };
                let shown = self.is_shown(key);
                let loose = !(shown && key.whole) && Arc::strong_count(image) == 1;
                loose.then(|| Loose {
                    key: *key,
                    shown,
                    drawn: drawn.get(),
                    bytes: bytes(image),
                })
            })
            .collect()
    }

    /// Lets go of all but what is shown and `RETAIN` beyond it, once nothing
    /// can be drawing what goes.
    fn trim_later(&mut self, cx: &mut Context<Self>) {
        if self.loose().iter().all(|one| one.shown) {
            return;
        }
        self.trimming = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LET_GO_AFTER).await;
            this.update(cx, |this, cx| {
                this.trimming = None;
                let loose = this.loose();
                let shown = loose.iter().filter(|one| one.shown);
                let shown: usize = shown.map(|one| one.bytes).sum();
                this.evict((shown + RETAIN).min(KEPT_BYTES), cx);
            })
            .ok();
        }));
    }

    /// Drops the pictures drawn longest ago while they hold more than `most`,
    /// those shown last.
    fn evict(&mut self, most: usize, cx: &mut Context<Self>) {
        let mut loose = self.loose();
        let mut kept: usize = loose.iter().map(|one| one.bytes).sum();
        loose.sort_unstable_by_key(|one| (one.shown, one.drawn));
        for one in loose {
            // The newest shown is what was just asked for.
            if kept <= most || (one.shown && one.drawn == self.tick.get()) {
                return;
            }
            if let Some(Held::Ready(image, ..)) = self.held.remove(&one.key) {
                cx.drop_image(image, None);
            }
            kept -= one.bytes;
        }
    }
}

/// A picture that may go.
struct Loose {
    key: Key,
    shown: bool,
    drawn: u64,
    bytes: usize,
}

/// What a decoded image holds in memory, every frame of it.
pub fn bytes(image: &RenderImage) -> usize {
    (0..image.frame_count())
        .map(|frame| image.size(frame))
        .map(|size| size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4)
        .sum()
}

/// The whole picture as BGRA, upright, no longer than `longest` a side and
/// never enlarged. The first frame of one that moves.
pub fn decode(data: &[u8], longest: u32) -> Option<RenderImage> {
    let mut decoder = ::image::ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .ok()?
        .into_decoder()
        .ok()?;
    let orientation = ::image::ImageDecoder::orientation(&mut decoder)
        .unwrap_or(::image::metadata::Orientation::NoTransforms);
    let mut image = ::image::DynamicImage::from_decoder(decoder).ok()?;
    image.apply_orientation(orientation);
    if image.width() == 0 || image.height() == 0 {
        return None;
    }
    if image.width().max(image.height()) > longest {
        image = image.thumbnail(longest, longest);
    }
    let mut rgba = image.into_rgba8();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Some(RenderImage::new(smallvec![::image::Frame::new(rgba)]))
}

#[cfg(test)]
mod tests {
    use koan_kit::app::test::TestAppContext;

    use super::*;

    #[koan_kit::app::test::test]
    fn a_picture_has_just_landed_while_it_would_be_coming_up(cx: &mut TestAppContext) {
        let land = |whole, cx: &mut App| {
            let pixels = ::image::Frame::new(::image::RgbaImage::new(1, 1));
            let image = Arc::new(RenderImage::new(smallvec![pixels]));
            let ready = Held::Ready(image, cx.background_executor().now(), Cell::new(0));
            pictures(cx).update(cx, |held, _| held.held.insert(Key { id: 1, whole }, ready));
            just_landed(1, cx)
        };
        assert!(!cx.update(|cx| just_landed(1, cx)));
        assert!(cx.update(|cx| land(false, cx)));
        // The original landing over the small one is not another arrival.
        cx.advance_clock(Motion::EMERGE);
        assert!(!cx.update(|cx| land(true, cx)));
    }

    /// A small picture is 3 MB here, and a whole one 24.
    fn land(ids: std::ops::Range<i64>, whole: bool, cx: &mut App) {
        let (width, height) = if whole { (3072, 2048) } else { (1024, 768) };
        pictures(cx).update(cx, |held, cx| {
            for id in ids {
                let pixels = ::image::Frame::new(::image::RgbaImage::new(width, height));
                let image = RenderImage::new(smallvec![pixels]);
                held.land(Key { id, whole }, image, cx);
            }
        });
    }

    fn held(whole: bool, cx: &mut TestAppContext) -> usize {
        cx.advance_clock(LET_GO_AFTER);
        cx.run_until_parked();
        cx.update(|cx| {
            let held = pictures(cx).read(cx).held.keys();
            held.filter(|key| key.whole == whole).count()
        })
    }

    #[koan_kit::app::test::test]
    fn a_page_gone_leaves_only_its_last_few_pictures(cx: &mut TestAppContext) {
        let page = cx.update(|cx| cx.new(|_| ()).entity_id());
        cx.update(|cx| {
            show(page, 0..20, [], cx);
            land(0..20, false, cx);
        });
        assert_eq!(held(false, cx), 20, "all of a page's while it shows");
        cx.update(|cx| release(page, cx));
        assert_eq!(held(false, cx), RETAIN / (1024 * 768 * 4));
    }

    #[koan_kit::app::test::test]
    fn the_viewer_lets_go_of_what_it_turned_from(cx: &mut TestAppContext) {
        let (page, viewer) =
            cx.update(|cx| (cx.new(|_| ()).entity_id(), cx.new(|_| ()).entity_id()));
        cx.update(|cx| {
            show(page, 0..8, [], cx);
            land(0..8, false, cx);
            show(viewer, 0..3, 0..3, cx);
            land(0..3, true, cx);
        });
        assert_eq!(held(true, cx), 3, "the one shown and either side of it");
        cx.update(|cx| {
            show(viewer, 3..6, 3..6, cx);
            land(3..6, true, cx);
        });
        assert_eq!(held(true, cx), 4, "and one it turned from");
        cx.update(|cx| release(viewer, cx));
        assert_eq!(held(true, cx), 1);
        assert_eq!(held(false, cx), 8, "the page's stay");
    }

    /// Dropped, one would be fetched again, and landing push out the next.
    #[koan_kit::app::test::test]
    fn whole_pictures_on_show_stay_however_many(cx: &mut TestAppContext) {
        let page = cx.update(|cx| cx.new(|_| ()).entity_id());
        let most = (KEPT_BYTES / (3072 * 2048 * 4)) as i64;
        cx.update(|cx| {
            show(page, 0..4, 0..most + 2, cx);
            land(0..most + 2, true, cx);
            land(0..4, false, cx);
        });
        assert_eq!(held(true, cx), most as usize + 2);
        assert_eq!(held(false, cx), 4);
    }

    #[koan_kit::app::test::test]
    fn what_is_no_longer_shown_is_not_fetched(cx: &mut TestAppContext) {
        let (page, viewer) =
            cx.update(|cx| (cx.new(|_| ()).entity_id(), cx.new(|_| ()).entity_id()));
        let waiting = |cx: &mut App| {
            let waiting = pictures(cx).read(cx).waiting.iter();
            waiting.map(|key| (key.id, key.whole)).collect::<Vec<_>>()
        };
        cx.update(|cx| {
            // Every lane is taken, so what is asked for waits.
            pictures(cx).update(cx, |held, _| held.running = IN_FLIGHT);
            show(page, [1, 2], [], cx);
            show(viewer, [1], [1], cx);
            for (id, whole) in [(1, false), (2, false), (1, true)] {
                assert!(matches!(art(id, whole, cx), CoverArt::Loading));
            }
            show(viewer, [2], [2], cx);
            art(2, true, cx);
            assert_eq!(waiting(cx), [(1, false), (2, false), (2, true)]);
            release(viewer, cx);
            assert_eq!(waiting(cx), [(1, false), (2, false)]);
            // Shown again, it is asked for again.
            show(viewer, [2], [2], cx);
            art(2, true, cx);
            assert_eq!(waiting(cx), [(1, false), (2, false), (2, true)]);
        });
    }

    #[test]
    fn every_frame_of_an_image_counts() {
        let frame = || ::image::Frame::new(::image::RgbaImage::new(8, 4));
        assert_eq!(bytes(&RenderImage::new(smallvec![frame()])), 128);
        let moving = RenderImage::new(smallvec![frame(), frame(), frame()]);
        assert_eq!(bytes(&moving), 384);
    }

    #[test]
    fn a_picture_keeps_its_shape_and_is_never_enlarged() {
        let mut png = Vec::new();
        ::image::DynamicImage::new_rgb8(400, 100)
            .write_to(&mut Cursor::new(&mut png), ::image::ImageFormat::Png)
            .unwrap();
        let shape = |longest| {
            let size = decode(&png, longest).unwrap().size(0);
            (size.width.0, size.height.0)
        };
        assert_eq!(shape(200), (200, 50));
        assert_eq!(shape(4096), (400, 100));
        assert!(decode(b"not a picture", 200).is_none());
    }
}
