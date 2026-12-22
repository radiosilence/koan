//! A picture across the top of a page, out to its edges and up under the
//! bar, which is clear over it: whose page it is, before anything on it is read. It has no words of
//! its own and none are drawn over it; the page's header follows it.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;

use super::insets::{bar_on_picture, picture_under_bar};
use super::{CoverArt, FadeIn, Tooltip, accessible, bar_inset};
use crate::theme::Look;
use crate::theme::accent::oklch::luminance;

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A page's picture, `Masthead::room` large. Pressing it is the page's to
/// answer.
#[derive(IntoElement)]
pub struct Masthead {
    id: ElementId,
    room: Size<Pixels>,
    layers: Vec<CoverArt>,
    label: SharedString,
    tip: SharedString,
    on_click: Click,
}

impl Masthead {
    /// The room it takes on a page `width` wide in `window`: a share of the
    /// width, and never so much of the height that the page under it is out
    /// of sight.
    pub fn room(width: Pixels, window: &Window, cx: &App) -> Size<Pixels> {
        let share = if Look::of(window, cx).compact {
            0.7
        } else {
            0.36
        };
        let most = window.viewport_size().height * 0.45;
        size(width, (width * share).min(most).max(px(160.0)).round())
    }

    /// `label` is what a press does, and `tip` whose picture it is.
    pub fn new(
        id: impl Into<ElementId>,
        room: Size<Pixels>,
        label: impl Into<SharedString>,
        tip: impl Into<SharedString>,
        on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            room,
            layers: Vec::new(),
            label: label.into(),
            tip: tip.into(),
            on_click: Box::new(on_click),
        }
    }

    /// The picture, over any given before it: the small rendition first, so
    /// it shows while the original is on its way. Nothing is drawn for one
    /// that has not landed.
    pub fn art(mut self, art: CoverArt) -> Self {
        self.layers.push(art);
        self
    }
}

/// How a picture of `aspect` covers `room`: its size, and its place in it.
/// What is cut goes from the foot more than the head, where the faces are.
fn covering(aspect: f32, room: Size<Pixels>) -> Bounds<Pixels> {
    let width = room.width.max(room.height * aspect);
    let height = width / aspect;
    let cut = (height - room.height) * 0.1;
    Bounds {
        origin: point((room.width - width) / 2.0, -cut),
        size: size(width, height),
    }
}

fn placed(image: &RenderImage, room: Size<Pixels>) -> Bounds<Pixels> {
    let pixels = image.size(0);
    let aspect = pixels.width.0.max(1) as f32 / pixels.height.0.max(1) as f32;
    covering(aspect, room)
}

/// How far in from either end of the bar its buttons are looked for.
const ENDS: Pixels = px(200.0);

/// How light `image`, laid at `place`, is behind the ends of a bar `room`
/// large over it, where the buttons are: 0 black, 1 white.
fn lightness(image: &RenderImage, place: Bounds<Pixels>, room: Bounds<Pixels>) -> Option<f64> {
    const ACROSS: usize = 24;
    const DOWN: usize = 6;
    let (size, bytes) = (image.size(0), image.as_bytes(0)?);
    let end = ENDS.min(room.size.width / 2.0);
    let (mut sum, mut count) = (0.0, 0.0);
    for ix in 0..ACROSS * DOWN {
        let along = end * (((ix % ACROSS) as f32 + 0.5) / (ACROSS as f32 / 2.0));
        let x = if along < end {
            along
        } else {
            room.size.width - end * 2.0 + along
        };
        let y = room.origin.y + room.size.height * (((ix / ACROSS) as f32 + 0.5) / DOWN as f32);
        let column = ((x - place.origin.x) / place.size.width * size.width.0 as f32) as i32;
        let row = ((y - place.origin.y) / place.size.height * size.height.0 as f32) as i32;
        let column = column.clamp(0, size.width.0 - 1) as usize;
        let row = row.clamp(0, size.height.0 - 1) as usize;
        // GPUI holds a picture blue first.
        let at = (row * size.width.0 as usize + column) * 4;
        let &[b, g, r, _] = bytes.get(at..at + 4)? else {
            return None;
        };
        sum += luminance([r, g, b].map(|channel| f64::from(channel) / 255.0));
        count += 1.0;
    }
    Some(sum / count)
}

/// Whether something this light is dark enough to be drawn on in white. It
/// goes on being what it `was` until it is well past the middle, so a picture
/// scrolling by does not flicker the bar.
fn reads_dark(lightness: f64, was: Option<bool>) -> bool {
    lightness
        < match was {
            Some(true) => 0.24,
            Some(false) => 0.14,
            None => 0.18,
        }
}

/// Tells the bar of `image` for as long as it lies under all of it.
fn tells_bar(image: Arc<RenderImage>, room: Size<Pixels>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            // The page is clipped to where it scrolls, whose top is the bar's.
            let above = window.content_mask().bounds.top() - bounds.top();
            let bar = bar_inset(window, cx);
            if bar <= Pixels::ZERO || above + bar > room.height {
                return;
            }
            let strip = Bounds {
                origin: point(Pixels::ZERO, above.max(Pixels::ZERO)),
                size: size(room.width, bar),
            };
            if let Some(light) = lightness(&image, placed(&image, room), strip) {
                let dark = reads_dark(light, bar_on_picture(window, cx));
                picture_under_bar(dark, window, cx);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

fn laid(image: Arc<RenderImage>, room: Size<Pixels>) -> Div {
    let place = placed(&image, room);
    div().size_full().relative().child(
        img(ImageSource::Render(image))
            .absolute()
            .left(place.origin.x)
            .top(place.origin.y)
            .w(place.size.width)
            .h(place.size.height),
    )
}

impl RenderOnce for Masthead {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (room, tip) = (self.room, self.tip);
        // With less transparency asked for the bar keeps its ground.
        let under = (!Look::of(window, cx).opaque)
            .then(|| {
                self.layers.iter().rev().find_map(|art| match art {
                    CoverArt::Image(image) => Some(image.clone()),
                    _ => None,
                })
            })
            .flatten();
        let ground = Look::of(window, cx).palette.surface.hsla();
        let layers = self.layers.into_iter().enumerate().filter_map(|(ix, art)| {
            Some(match art {
                CoverArt::Image(image) => div()
                    .absolute()
                    .inset_0()
                    .child(FadeIn::new(("masthead", ix), laid(image, room)).fill()),
                CoverArt::Colour(colour) => div().absolute().inset_0().bg(colour),
                CoverArt::Loading | CoverArt::Missing => return None,
            })
        });
        accessible(div().id(self.id), Role::Button, Some(self.label))
            .relative()
            .w(room.width)
            .h(room.height)
            .overflow_hidden()
            .bg(ground)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::view(tip.clone(), window, cx))
            .children(layers)
            .children(under.map(|image| tells_bar(image, room)))
            .on_click(self.on_click)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_picture_covers_its_room_and_keeps_its_head() {
        let room = size(px(900.0), px(300.0));
        let tall = covering(1.5, room);
        assert_eq!(tall.size, size(px(900.0), px(600.0)));
        assert_eq!(tall.origin, point(px(0.0), px(-30.0)));
        let wide = covering(6.0, room);
        assert_eq!(wide.size, size(px(1800.0), px(300.0)));
        assert_eq!(wide.origin.x, px(-450.0));
    }

    #[test]
    fn the_bar_is_read_against_what_is_behind_its_ends() {
        // White across the top half but for a black middle, black below.
        let pixels = ::image::RgbaImage::from_fn(1000, 400, |x, y| {
            let white = y < 200 && !(300..700).contains(&x);
            ::image::Rgba(if white { [255; 4] } else { [0, 0, 0, 255] })
        });
        let image = RenderImage::new(vec![::image::Frame::new(pixels)]);
        let room = size(px(1000.0), px(400.0));
        let at = |y| {
            let strip = Bounds::new(point(px(0.0), px(y)), size(px(1000.0), px(50.0)));
            lightness(&image, placed(&image, room), strip).unwrap()
        };
        assert!(at(0.0) > 0.99);
        assert!(at(300.0) < 0.01);
        assert!(!reads_dark(at(0.0), None));
        assert!(reads_dark(at(300.0), None));
        assert!(reads_dark(0.2, Some(true)) && !reads_dark(0.2, Some(false)));
    }
}
