//! Further pictures of an artist, whole and at whatever shape they are, for
//! the row on their page and the gallery it opens (`artwork`). Kept for the
//! session and never on disk: they are listed afresh each time a page opens.
//!
//! A view that draws one observes `Pictures` and is redrawn as they land.

use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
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
/// What decoded pictures may hold. Past it the one drawn longest ago goes.
const KEPT_BYTES: usize = 160 << 20;
/// The longest side a picture is decoded at, whole and in a page's row. One
/// size each, whatever the window's, so resizing it fetches nothing again;
/// three whole ones, the most the viewer wants at once, fit `KEPT_BYTES`.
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
    bytes: usize,
    tick: Cell<u64>,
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
                    let held = match image {
                        Ok(Some(image)) => {
                            this.bytes += bytes(&image);
                            this.tick.set(this.tick.get() + 1);
                            let tick = Cell::new(this.tick.get());
                            Held::Ready(Arc::new(image), cx.background_executor().now(), tick)
                        }
                        Ok(None) => Held::Missing,
                        Err(e) => {
                            log::info!("picture {}: {e}", key.id);
                            // Drawn again once the wait is up, to ask again.
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(RETRY).await;
                                this.update(cx, |_, cx| cx.notify()).ok();
                            })
                            .detach();
                            Held::Failed(Instant::now())
                        }
                    };
                    this.held.insert(key, held);
                    this.evict(cx);
                    this.pump(cx);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }

    fn evict(&mut self, cx: &mut Context<Self>) {
        while self.bytes > KEPT_BYTES {
            let oldest = self
                .held
                .iter()
                .filter_map(|(key, held)| match held {
                    // Held elsewhere too is on screen.
                    Held::Ready(image, _, drawn) if Arc::strong_count(image) == 1 => {
                        Some((drawn.get(), *key))
                    }
                    _ => None,
                })
                .min_by_key(|(drawn, _)| *drawn);
            // The newest is what was just asked for.
            let Some((drawn, key)) = oldest else { return };
            if drawn == self.tick.get() {
                return;
            }
            if let Some(Held::Ready(image, ..)) = self.held.remove(&key) {
                self.bytes -= bytes(&image);
                cx.drop_image(image, None);
            }
        }
    }
}

fn bytes(image: &RenderImage) -> usize {
    let size = image.size(0);
    size.width.0.max(0) as usize * size.height.0.max(0) as usize * 4
}

/// The whole picture as BGRA, upright, no longer than `longest` a side and
/// never enlarged.
fn decode(data: &[u8], longest: u32) -> Option<RenderImage> {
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
        cx.executor().advance_clock(Motion::EMERGE);
        assert!(!cx.update(|cx| land(true, cx)));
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
