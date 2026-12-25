//! A picture across the top of a page, out to its edges and up under the
//! bar, which is clear over it: whose page it is, before anything on it is
//! read. The page's header stands at its foot, drawn light on a dark picture
//! and dark on a light one.
//!
//! A picture that lands after the page is drawn comes up slowly, over the
//! ground or over the one it takes the place of, and what stands on it turns
//! light or dark once it is half way there. One that is here when the
//! masthead is first drawn stands at once, so nothing fades in again as the
//! page scrolls back to it, unless its page says it has only just landed
//! (`arriving`). A page that finds only later that it has a picture has the
//! room for it open (`found`).

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use super::insets::{
    SHADE, SHADE_PAST, UnderBar, bar_on_picture, bar_past_page, masthead_under_bar,
};
use super::page::head;
use super::{
    Clear, CoverArt, FadeIn, OnPicture, PageHeader, ToolbarMetrics, Tooltip, accessible, bar_inset,
    child, system_insets,
};
use crate::theme::accent::oklch::luminance;
use crate::theme::tokens::Motion;
use crate::theme::{KoanTheme, Look, drawn_on};

type Click = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// A page's picture, at least `Masthead::room` large. Pressing it is the
/// page's to answer.
#[derive(IntoElement)]
pub struct Masthead {
    id: ElementId,
    room: Size<Pixels>,
    layers: Vec<CoverArt>,
    header: Option<PageHeader>,
    label: SharedString,
    tip: SharedString,
    arriving: bool,
    found: Option<(Instant, Pixels)>,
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
            header: None,
            label: label.into(),
            tip: tip.into(),
            arriving: false,
            found: None,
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

    /// The page's header, at the picture's foot over a shade that has it read
    /// on any picture; one taller than the room makes the picture taller. With
    /// less transparency or more contrast asked for it stands under the
    /// picture, on the page's ground.
    pub fn header(mut self, header: PageHeader) -> Self {
        self.header = Some(header);
        self
    }

    /// The picture has only just landed, and comes up even if it is here when
    /// the masthead is first drawn: a page drawn only once it has been read may
    /// have its picture by then.
    pub fn arriving(mut self, arriving: bool) -> Self {
        self.arriving = arriving;
        self
    }

    /// The page was drawn without a masthead until `at`, on the background
    /// executor's clock, with a header and the bar's room `height` tall
    /// together. The room opens or closes to its own height from there, and
    /// its ground and picture come up in it. With less transparency or more
    /// contrast asked for it is there at once.
    pub fn found(mut self, at: Instant, height: Pixels) -> Self {
        self.found = Some((at, height));
        self
    }

    /// How light `picture` is as a whole, for a page with several to choose
    /// from: 0 black, 1 white.
    pub fn lightness(picture: &RenderImage) -> f64 {
        let pixels = picture.size(0);
        let whole = Bounds {
            origin: Point::default(),
            size: size(px(pixels.width.0 as f32), px(pixels.height.0 as f32)),
        };
        lightness(picture, whole, whole, rgb(0)).unwrap_or_default()
    }

    /// Whether a picture this light sits well in the `dark` appearance, or in
    /// the light one.
    pub fn suits(lightness: f64, dark: bool) -> bool {
        reads_dark(lightness, None) == dark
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

/// The most of the picture's foot a header is taken to stand on, at 100 %
/// text size: what is told light or dark for it.
const HEADER: Size<f32> = Size {
    width: 420.0,
    height: 150.0,
};

/// How light `image`, laid at `place` over `ground`, is behind `area`: 0
/// black, 1 white. The mean is of lightness as it is seen, so that a few
/// bright lamps do not have a dark stage taken for a light one.
fn lightness(
    image: &RenderImage,
    place: Bounds<Pixels>,
    area: Bounds<Pixels>,
    ground: Rgba,
) -> Option<f64> {
    const ACROSS: usize = 24;
    const DOWN: usize = 12;
    const SEEN: f64 = 1.0 / 2.2;
    let (pixels, bytes) = (image.size(0), image.as_bytes(0)?);
    let ground = [ground.r, ground.g, ground.b];
    let sample = |x: Pixels, y: Pixels| {
        let column = ((x - place.origin.x) / place.size.width * pixels.width.0 as f32) as i32;
        let line = ((y - place.origin.y) / place.size.height * pixels.height.0 as f32) as i32;
        let column = column.clamp(0, pixels.width.0 - 1) as usize;
        let line = line.clamp(0, pixels.height.0 - 1) as usize;
        // GPUI holds a picture blue first.
        let at = (line * pixels.width.0 as usize + column) * 4;
        let &[b, g, r, a] = bytes.get(at..at + 4)? else {
            return None;
        };
        let seen = |own: u8, under: f32| {
            let alpha = f32::from(a) / 255.0;
            f64::from(f32::from(own) / 255.0 * alpha + under * (1.0 - alpha))
        };
        Some(luminance([
            seen(r, ground[0]),
            seen(g, ground[1]),
            seen(b, ground[2]),
        ]))
    };
    let mut sum = 0.0;
    for ix in 0..ACROSS * DOWN {
        let x = area.origin.x + area.size.width * (((ix % ACROSS) as f32 + 0.5) / ACROSS as f32);
        let y = area.origin.y + area.size.height * (((ix / ACROSS) as f32 + 0.5) / DOWN as f32);
        sum += sample(x, y)?.powf(SEEN);
    }
    Some((sum / (ACROSS * DOWN) as f64).powf(1.0 / SEEN))
}

/// `lightness` behind each end of a row of buttons at `row`.
fn behind_ends(
    image: &RenderImage,
    place: Bounds<Pixels>,
    row: Bounds<Pixels>,
    ground: Rgba,
) -> Option<[f64; 2]> {
    let end = size(ENDS.min(row.size.width / 2.0), row.size.height);
    let trailing = point(row.right() - end.width, row.origin.y);
    Some([
        lightness(image, place, Bounds::new(row.origin, end), ground)?,
        lightness(image, place, Bounds::new(trailing, end), ground)?,
    ])
}

/// `lightness` behind a header at the foot of `art`, where it has landed.
fn behind_header(art: &CoverArt, room: Size<Pixels>, ground: Rgba, look: &Look) -> Option<f64> {
    match art {
        CoverArt::Image(image) => {
            let header = size(
                look.sized(HEADER.width).min(room.width),
                look.sized(HEADER.height).min(room.height),
            );
            let at = point(Pixels::ZERO, room.height - header.height);
            lightness(image, placed(image, room), Bounds::new(at, header), ground)
        }
        CoverArt::Colour(colour) => {
            let colour = Rgba::from(*colour);
            Some(luminance([colour.r, colour.g, colour.b].map(f64::from)))
        }
        CoverArt::Loading | CoverArt::Missing => None,
    }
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

/// The picture on top of a masthead, for the bar to be told of.
struct Top {
    image: Arc<RenderImage>,
    /// It is coming up, and so far less than half way.
    rising: bool,
    faint: bool,
}

/// Tells the bar of the picture on `top`, once there is one, and how far the
/// bar has covered it: from where half of what showed below the bar has gone
/// under it, or the header, standing at `header`, first does if that is later,
/// to where the picture's foot does. Until the picture is half
/// way up the bar's buttons stay as they are: as on the picture before it, or
/// without one as the window is, `dark` or light. They are as the window is
/// again once the bar is mostly its own ground.
fn tells_bar(top: Option<Top>, header: HeaderBounds, dark: bool, ground: Rgba) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let room = bounds.size;
            let bar = bar_inset(window, cx);
            if bar <= Pixels::ZERO || bar_past_page(room.width, window, cx) {
                return;
            }
            // The page is clipped to where it scrolls, whose top is the bar's.
            let above = window.content_mask().bounds.top() - bounds.top();
            let half = (room.height - bar) / 2.0;
            let ramp = header.get().map_or(half, |at| at.size.height.min(half));
            let covered = bar_covers(room.height - above - bar, ramp);
            let was = bar_on_picture(window, cx);
            let picture = top.as_ref().and_then(|top| {
                let read = |above: Pixels, was: Option<UnderBar>| {
                    let buttons = above + system_insets(Clear::System, window).top;
                    let row = Bounds {
                        origin: point(Pixels::ZERO, buttons.max(Pixels::ZERO)),
                        size: size(room.width, ToolbarMetrics::HEIGHT),
                    };
                    let place = placed(&top.image, room);
                    let [leading, trailing] = behind_ends(&top.image, place, row, ground)?;
                    Some([
                        reads_dark(leading, was.map(|was| was.behind[0])),
                        reads_dark(trailing, was.map(|was| was.behind[1])),
                    ])
                };
                // Read alike where the bar rests, one shade over both ends
                // keeps the buttons legible on whatever part of the picture
                // scrolls under them. Unlike, each is read where it is.
                let rest = read(Pixels::ZERO, None)?;
                let behind = if rest[0] == rest[1] {
                    rest
                } else {
                    read(above, was)?
                };
                let buttons = if covered > turns_at(dark) {
                    [dark; 2]
                } else if top.faint {
                    was.map_or([dark; 2], |was| was.buttons)
                } else {
                    behind
                };
                Some(UnderBar {
                    behind,
                    buttons,
                    rising: top.rising,
                })
            });
            masthead_under_bar(picture, covered, window, cx);
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// How far a bar has covered a picture whose foot is `left` below the bar's,
/// having begun at `ramp`: soonest at first, since what stands on the picture
/// is then already behind the bar's buttons.
fn bar_covers(left: Pixels, ramp: Pixels) -> f32 {
    let left = (left / ramp.max(px(1.0))).clamp(0.0, 1.0);
    1.0 - left * left
}

/// How far a bar has covered a picture unlike the window when its buttons read
/// better as the window has them: its ground is lighter than middle grey, or
/// darker, from there. That is later for a dark ground over a bright picture.
fn turns_at(dark: bool) -> f32 {
    if dark { 0.8 } else { 0.6 }
}

/// Where the header stands, once laid out: every layer is painted after.
type HeaderBounds = Rc<Cell<Option<Bounds<Pixels>>>>;

/// What has a header read on the picture behind it: the ground it is shaded
/// with, and where the header stands.
type Shade = (Hsla, HeaderBounds);

/// `art` covering whatever it is laid out in, and the header's shade on it: a
/// part of the picture, so that the two arrive as one. The shade fills the
/// header and a little above, whole from the title down.
fn laid(art: CoverArt, shade: Option<Shade>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            match art {
                CoverArt::Image(image) => {
                    let mut place = placed(&image, bounds.size);
                    place.origin += bounds.origin;
                    let corners = Corners::default();
                    if let Err(e) = window.paint_image(bounds, place, corners, image, 0, false) {
                        log::warn!("a page's picture: {e}");
                    }
                }
                CoverArt::Colour(colour) => window.paint_quad(fill(bounds, colour)),
                CoverArt::Loading | CoverArt::Missing => {}
            }
            let Some((ground, header)) = shade else {
                return;
            };
            if let Some(header) = header.get() {
                let top = header.top() - SHADE_PAST;
                let shaded = Bounds::from_corners(point(bounds.left(), top), bounds.bottom_right());
                let gradient = linear_gradient(
                    180.,
                    linear_color_stop(ground.opacity(0.), 0.),
                    linear_color_stop(ground.opacity(SHADE), 0.5),
                );
                window.paint_quad(fill(shaded, gradient));
            }
        },
    )
    .size_full()
}

/// A picture as it lies in the masthead.
#[derive(Clone)]
struct Layer {
    image: Arc<RenderImage>,
    /// The how manieth to land, which names its arrival.
    nth: usize,
    /// Drawn as it is, and not coming up.
    stands: bool,
    /// Of a picture that another is taking the place of.
    under: bool,
    /// Whether what stands on it is drawn as on a dark one.
    dark: Option<bool>,
}

/// The pictures a masthead has drawn, from the lowest up. Each stays until
/// those over it cover it, so a change part-way through another goes on from
/// what is on screen.
struct Drawn {
    layers: Vec<Layer>,
    landed: usize,
    /// As the header is drawn, for a dark picture or a light one.
    dark: Option<bool>,
    /// The picture is less than half way up.
    faint: bool,
    _half: Option<Task<()>>,
    _whole: Option<Task<()>>,
}

impl Drawn {
    /// With `images` there from the first, which stand.
    fn new(images: &[Arc<RenderImage>], dark: Option<bool>) -> Self {
        let mut drawn = Self {
            layers: Vec::new(),
            landed: 0,
            dark,
            faint: false,
            _half: None,
            _whole: None,
        };
        drawn.land(images, dark, true);
        drawn
    }

    fn land(&mut self, images: &[Arc<RenderImage>], dark: Option<bool>, stands: bool) {
        for image in images {
            self.landed += 1;
            self.layers.push(Layer {
                image: image.clone(),
                nth: self.landed,
                stands,
                under: false,
                dark,
            });
        }
    }

    /// Everything that was coming up is there, and covers what was under it.
    fn settle(&mut self) {
        self.layers.retain(|layer| !layer.under);
        for layer in &mut self.layers {
            layer.stands = true;
        }
    }

    /// Takes what there is to draw now: `images` of one picture, each better
    /// than the one before, on which things are read as on a `dark` one, in a
    /// window that is `window_dark`.
    fn draw(
        &mut self,
        images: &[Arc<RenderImage>],
        dark: Option<bool>,
        window_dark: bool,
        cx: &mut Context<Self>,
    ) {
        let moves = KoanTheme::motion_allowed(cx);
        // One that lands after a better one is not wanted.
        let known = images.iter().rposition(|image| {
            let mut now = self.layers.iter().filter(|layer| !layer.under);
            now.any(|layer| layer.image.id == image.id)
        });
        let landed = &images[known.map_or(0, |at| at + 1)..];
        if images.is_empty() {
            self.layers.clear();
            self.faint = false;
        } else if known.is_none() {
            for layer in &mut self.layers {
                layer.under = true;
            }
            self.faint = moves;
            self._half = moves.then(|| {
                Self::after(Motion::EMERGE / 2, cx, |this| {
                    this.faint = false;
                })
            });
        }
        if !landed.is_empty() {
            self.land(landed, dark, !moves);
            if moves {
                self._whole = Some(Self::after(Motion::EMERGE, cx, Self::settle));
            } else {
                self.settle();
            }
        }
        let turns = dark.is_some_and(|dark| dark != self.dark.unwrap_or(window_dark));
        if !(turns && self.faint) {
            self.dark = dark;
        }
    }

    fn after(length: Duration, cx: &mut Context<Self>, then: fn(&mut Self)) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(length).await;
            this.update(cx, |this, cx| {
                then(this);
                cx.notify();
            })
            .ok();
        })
    }

    fn top(&self) -> Option<Top> {
        let layer = self.layers.last()?;
        Some(Top {
            image: layer.image.clone(),
            rising: !layer.stands,
            faint: self.faint,
        })
    }
}

impl RenderOnce for Masthead {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let (room, tip) = (self.room, self.tip);
        let ground = look.palette.surface.hsla();
        let images: Vec<_> = self
            .layers
            .iter()
            .filter_map(|art| match art {
                CoverArt::Image(image) => Some(image.clone()),
                _ => None,
            })
            .collect();
        // The first to land decides, so the original landing over it changes
        // nothing.
        let dark = self
            .layers
            .iter()
            .find_map(|art| behind_header(art, room, ground.into(), &look))
            .map(|lightness| reads_dark(lightness, None));
        let found = self
            .found
            .filter(|_| KoanTheme::motion_allowed(cx))
            .map(|(at, height)| (cx.background_executor().now().duration_since(at), height));
        let new = found.is_some_and(|(since, _)| since < Motion::EMERGE);
        let drawn = window.use_keyed_state(child(&self.id, "drawn"), cx, |_, _| {
            if self.arriving || new {
                Drawn::new(&[], None)
            } else {
                Drawn::new(&images, dark)
            }
        });
        drawn.update(cx, |drawn, cx| drawn.draw(&images, dark, look.dark, cx));
        // With less transparency asked for the bar keeps its ground, and with
        // that or more contrast the header stands under the picture.
        let flat = look.opaque || look.contrast;
        let header_at = HeaderBounds::default();
        let shade = |dark, window: &mut Window, cx: &mut App| {
            let ground = |window: &mut Window, cx: &mut App| Look::of(window, cx).palette.bg;
            (self.header.is_some() && !flat).then(|| {
                let ground = drawn_on(dark, window, cx, ground);
                (ground.hsla(), header_at.clone())
            })
        };
        let layer = || div().absolute().inset_0();
        let mut layers = Vec::new();
        if new {
            let ground = div().size_full().bg(ground);
            layers.push(layer().child(FadeIn::new("masthead-ground", ground).fill().slowly()));
        }
        for art in self.layers {
            if matches!(art, CoverArt::Colour(_)) {
                layers.push(layer().child(laid(art, shade(dark, window, cx))));
            }
        }
        for at in drawn.read(cx).layers.clone() {
            let picture = laid(CoverArt::Image(at.image), shade(at.dark, window, cx));
            layers.push(if at.stands {
                layer().child(picture)
            } else {
                let id = ("masthead-picture", at.nth);
                layer().child(FadeIn::new(id, picture).fill().slowly())
            });
        }
        let drawn = drawn.read(cx);
        // With less transparency asked for the bar keeps its ground.
        let tells = (!look.opaque)
            .then(|| tells_bar(drawn.top(), header_at.clone(), look.dark, ground.into()));
        let dark = drawn.dark;
        let picture = accessible(div().id(self.id), Role::Button, Some(self.label))
            .overflow_hidden()
            .when(!new, |d| d.bg(ground))
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::view(tip.clone(), window, cx))
            .children(layers)
            .on_click(self.on_click);
        let page = div().relative().w(room.width).flex().flex_col();
        if flat {
            return page
                .child(
                    picture
                        .relative()
                        .w_full()
                        .h(room.height)
                        .flex_none()
                        .children(tells),
                )
                .children(self.header.map(|header| head(header, &look)));
        }
        // The layout moves frame by frame while the room opens, the page under
        // it with it.
        let height = match found {
            Some((since, height)) if since < Motion::SETTLE => {
                window.request_animation_frame();
                let t = since.as_secs_f32() / Motion::SETTLE.as_secs_f32();
                height + (room.height - height) * Motion::ease_in_out(t)
            }
            _ => room.height,
        };
        page.min_h(height)
            .justify_end()
            .when(self.header.is_some(), |d| d.pt(bar_inset(window, cx)))
            .child(picture.absolute().inset_0())
            .children(self.header.map(|header| {
                OnPicture::over(
                    dark,
                    div()
                        .relative()
                        .w_full()
                        .flex_none()
                        .child(
                            canvas(move |at, _, _| header_at.set(Some(at)), |_, _, _, _| {})
                                .absolute()
                                .size_full(),
                        )
                        .child(head(header.on_picture(), &look).relative()),
                )
            }))
            // After the header, whose height it reads.
            .children(tells)
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::super::insets::{Headed, Reach, bar_covered, bar_ground, report_reach};
    use super::super::{bar_probe, set_bar_inset};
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
    fn each_end_of_the_bar_is_read_against_what_is_behind_it() {
        // White at the left of the top half, clear at its right, black
        // between them and below.
        let pixels = ::image::RgbaImage::from_fn(1000, 400, |x, y| {
            ::image::Rgba(match (x, y) {
                (..300, ..200) => [255; 4],
                (700.., ..200) => [0; 4],
                _ => [0, 0, 0, 255],
            })
        });
        let image = RenderImage::new(vec![::image::Frame::new(pixels)]);
        let room = size(px(1000.0), px(400.0));
        let at = |y, ground: u32| {
            let row = Bounds::new(point(px(0.0), px(y)), size(px(1000.0), px(50.0)));
            behind_ends(&image, placed(&image, room), row, rgb(ground)).unwrap()
        };
        let [left, right] = at(0.0, 0x000000);
        assert!(left > 0.99 && right < 0.01);
        let [left, right] = at(0.0, 0xffffff);
        assert!(left > 0.99 && right > 0.99);
        let [left, right] = at(300.0, 0xffffff);
        assert!(left < 0.01 && right < 0.01);
    }

    #[test]
    fn the_buttons_change_only_well_past_the_middle() {
        assert!(reads_dark(0.1, None) && !reads_dark(0.5, None));
        assert!(reads_dark(0.2, Some(true)) && !reads_dark(0.2, Some(false)));
    }

    fn plain(shade: u8) -> Arc<RenderImage> {
        let pixels =
            ::image::RgbaImage::from_pixel(60, 40, ::image::Rgba([shade, shade, shade, 255]));
        Arc::new(RenderImage::new(vec![::image::Frame::new(pixels)]))
    }

    #[test]
    fn a_dark_picture_suits_the_dark_appearance_and_a_light_one_the_light() {
        let (night, snow) = (plain(20), plain(230));
        let (night, snow) = (Masthead::lightness(&night), Masthead::lightness(&snow));
        assert!(night < 0.02 && snow > 0.7);
        assert!(Masthead::suits(night, true) && !Masthead::suits(night, false));
        assert!(Masthead::suits(snow, false) && !Masthead::suits(snow, true));
        // A quarter of it blinding, the rest of it black.
        let stage = ::image::RgbaImage::from_fn(80, 40, |x, _| {
            ::image::Rgba(if x < 20 { [255; 4] } else { [0, 0, 0, 255] })
        });
        let stage = RenderImage::new(vec![::image::Frame::new(stage)]);
        assert!(Masthead::suits(Masthead::lightness(&stage), true));
    }

    #[derive(IntoElement)]
    struct Sees(Rc<RefCell<Option<bool>>>);

    impl RenderOnce for Sees {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            *self.0.borrow_mut() = Some(Look::of(window, cx).dark);
            div()
        }
    }

    /// Reports a scroll as the scrollbar of a page does.
    struct Reports;

    impl Reports {
        fn new(scroll: &Rc<()>, by: f32, headed: Headed) -> impl IntoElement + use<> {
            let scroll = scroll.clone();
            let reach = Reach {
                scrolled: px(by),
                under_foot: false,
                headed,
            };
            canvas(
                move |_, window, cx| report_reach(&scroll, reach, window, cx),
                |_, _, _, _| {},
            )
        }
    }

    struct Page {
        picture: CoverArt,
        scroll: Rc<()>,
        dark: Rc<RefCell<Option<bool>>>,
        pressed: Rc<RefCell<Vec<&'static str>>>,
        tall: Pixels,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (picture, verb) = (self.pressed.clone(), self.pressed.clone());
            let press =
                move |_: &ClickEvent, _: &mut Window, _: &mut App| verb.borrow_mut().push("verb");
            let header = PageHeader::data("Name")
                .detail(Sees(self.dark.clone()))
                .action(
                    div()
                        .id("verb")
                        .debug_selector(|| "verb".into())
                        .w(px(40.0))
                        .h(self.tall)
                        .on_click(press),
                );
            let masthead = Masthead::new(
                "masthead",
                size(px(700.0), px(300.0)),
                "open",
                "whose",
                move |_, _, _| picture.borrow_mut().push("picture"),
            )
            .art(self.picture.clone())
            .header(header);
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_start()
                .child(div().debug_selector(|| "page".into()).child(masthead))
                .child(Reports::new(&self.scroll, 1.0, Headed::No))
        }
    }

    #[gpui::test]
    fn a_header_stands_on_the_picture_and_suits_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (dark, pressed) = (Rc::default(), Rc::default());
        let (page, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            Page {
                picture: CoverArt::Image(plain(20)),
                scroll: Rc::default(),
                dark: Rc::clone(&dark),
                pressed: Rc::clone(&pressed),
                tall: px(20.0),
            }
        });
        cx.run_until_parked_with_frame();
        assert_eq!(*dark.borrow(), Some(true));
        let bounds = cx.debug_bounds("page").unwrap();
        assert_eq!(bounds.size, size(px(700.0), px(300.0)));

        // A press on a verb is the verb's alone, and beside it the picture's.
        let verb = cx.debug_bounds("verb").unwrap();
        assert!(verb.bottom() < bounds.bottom() && verb.top() > bounds.center().y);
        cx.simulate_click(verb.center(), Modifiers::default());
        assert_eq!(*pressed.borrow(), ["verb"]);
        let beside = point(verb.right() + px(200.0), verb.center().y);
        cx.simulate_click(beside, Modifiers::default());
        assert_eq!(*pressed.borrow(), ["verb", "picture"]);

        page.update(cx, |page, cx| {
            page.picture = CoverArt::Image(plain(230));
            page.tall = px(400.0);
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        cx.advance_clock(Motion::EMERGE);
        cx.run_until_parked_with_frame();
        assert_eq!(*dark.borrow(), Some(false));
        let (bounds, verb) = (
            cx.debug_bounds("page").unwrap(),
            cx.debug_bounds("verb").unwrap(),
        );
        assert!(verb.top() > bounds.top() && verb.bottom() < bounds.bottom());
    }

    #[gpui::test]
    fn what_stands_on_a_picture_turns_once_it_is_half_way_up(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let dark = Rc::default();
        let (page, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            set_bar_inset(px(40.0), window, cx);
            Page {
                picture: CoverArt::Loading,
                scroll: Rc::default(),
                dark: Rc::clone(&dark),
                pressed: Rc::default(),
                tall: px(20.0),
            }
        });
        cx.run_until_parked_with_frame();
        assert_eq!(*dark.borrow(), Some(false));
        let bar = |cx: &mut VisualTestContext| cx.update(|window, cx| bar_on_picture(window, cx));
        assert_eq!(bar(cx), None);
        // The first over the ground, then one over another. The bar is told of
        // each from the start, and its buttons turn with the header.
        for (shade, reads_dark) in [(20, true), (230, false)] {
            page.update(cx, |page, cx| {
                page.picture = CoverArt::Image(plain(shade));
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            assert_eq!(*dark.borrow(), Some(!reads_dark));
            let mut told = UnderBar {
                behind: [reads_dark; 2],
                buttons: [!reads_dark; 2],
                rising: true,
            };
            assert_eq!(bar(cx), Some(told));
            cx.advance_clock(Motion::EMERGE / 2);
            cx.run_until_parked_with_frame();
            assert_eq!(*dark.borrow(), Some(reads_dark));
            told.buttons = [reads_dark; 2];
            assert_eq!(bar(cx), Some(told));
            cx.advance_clock(Motion::EMERGE);
            cx.run_until_parked_with_frame();
            told.rising = false;
            assert_eq!(bar(cx), Some(told));
        }
    }

    /// A page that was drawn without its masthead until `found`, or that had a
    /// picture land just before it was first drawn.
    struct Late {
        picture: Arc<RenderImage>,
        found: Option<(Instant, Pixels)>,
        arriving: bool,
        dark: Rc<RefCell<Option<bool>>>,
    }

    impl Render for Late {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let room = size(px(700.0), px(300.0));
            let masthead = Masthead::new("masthead", room, "open", "whose", |_, _, _| {})
                .art(CoverArt::Image(self.picture.clone()))
                .arriving(self.arriving)
                .when_some(self.found, |d, (at, height)| d.found(at, height))
                .header(PageHeader::data("Name").detail(Sees(self.dark.clone())));
            div()
                .size_full()
                .flex()
                .flex_col()
                .items_start()
                .child(div().debug_selector(|| "page".into()).child(masthead))
        }
    }

    #[gpui::test]
    fn a_picture_that_has_just_landed_comes_up_on_a_page_drawn_with_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        for arriving in [false, true] {
            let dark = Rc::default();
            let (_, ref mut cx) = cx.add_window_view(|window, cx| {
                crate::theme::pin_appearance(Some(true), window, cx);
                Late {
                    picture: plain(230),
                    found: None,
                    arriving,
                    dark: Rc::clone(&dark),
                }
            });
            cx.run_until_parked_with_frame();
            // Its room is there from the first either way.
            let height = |cx: &mut VisualTestContext| cx.debug_bounds("page").unwrap().size.height;
            assert_eq!(height(cx), px(300.0));
            assert_eq!(*dark.borrow(), Some(arriving));
            cx.advance_clock(Motion::EMERGE);
            cx.run_until_parked_with_frame();
            assert_eq!(*dark.borrow(), Some(false));
        }
    }

    #[gpui::test]
    fn the_room_opens_from_what_stood_there_before_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        // A header alone, and one with a photo over it, taller than the room.
        for stood in [200.0, 400.0] {
            let dark = Rc::default();
            let (_, ref mut cx) = cx.add_window_view(|window, cx| {
                crate::theme::pin_appearance(Some(true), window, cx);
                Late {
                    picture: plain(230),
                    found: Some((cx.background_executor().now(), px(stood))),
                    arriving: false,
                    dark: Rc::clone(&dark),
                }
            });
            // It asks for each frame itself, until it is open.
            let after = |wait: Duration, cx: &mut VisualTestContext| {
                let asked = crate::components::testing::frame(wait, cx);
                assert_eq!(asked, wait < Motion::EMERGE);
                f32::from(cx.debug_bounds("page").unwrap().size.height)
            };
            assert_eq!(after(Duration::ZERO, cx), stood);
            let half = after(Motion::SETTLE / 2, cx);
            assert!((half - (stood + 300.0) / 2.0).abs() < 1.0, "{half}");
            // Its picture is here, and comes up all the same.
            assert_eq!(*dark.borrow(), Some(true));
            assert_eq!(after(Motion::SETTLE / 2, cx), 300.0);
            assert_eq!(after(Motion::EMERGE, cx), 300.0);
            assert_eq!(*dark.borrow(), Some(false));
        }
    }

    struct Scrolled {
        picture: CoverArt,
        scroll: Rc<()>,
        by: f32,
        /// The masthead is still laid out.
        laid: bool,
        /// How wide the bar is over the page, 700 wide.
        bar: f32,
    }

    impl Render for Scrolled {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let (room, by) = (size(px(700.0), px(300.0)), self.by);
            let masthead = Masthead::new("masthead", room, "open", "whose", |_, _, _| {})
                .art(self.picture.clone())
                .header(PageHeader::data("Name"));
            let bar = div().absolute().top_0().w(px(self.bar)).h(px(40.0));
            let headed = if self.bar > 700.0 {
                Headed::Beside
            } else {
                Headed::Alone
            };
            div()
                .size_full()
                .overflow_hidden()
                .child(bar.child(bar_probe()))
                .children(self.laid.then(|| div().mt(px(-by)).child(masthead)))
                .child(Reports::new(&self.scroll, by, headed))
        }
    }

    // White above and black below, as a crowd under a lit stage: read where
    // they are, the ends of the bar would turn on the way down it.
    #[gpui::test]
    fn the_bar_gains_its_ground_as_the_pictures_foot_nears_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let picture = ::image::RgbaImage::from_fn(70, 30, |_, y| {
            ::image::Rgba(if y < 15 { [255; 4] } else { [0, 0, 0, 255] })
        });
        let picture = Arc::new(RenderImage::new(vec![::image::Frame::new(picture)]));
        let (page, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(true), window, cx);
            Scrolled {
                picture: CoverArt::Image(picture),
                scroll: Rc::default(),
                by: 900.0,
                laid: false,
                bar: 700.0,
            }
        });
        // What each end is read as and drawn as, both ends alike, and how far
        // the bar has covered the masthead.
        let mut at = |by: f32, laid: bool, bar: f32| {
            page.update(cx, |page, cx| {
                (page.by, page.laid, page.bar) = (by, laid, bar);
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            cx.update(|window, cx| {
                // Beside a panel it has the whole of its ground throughout.
                assert!(bar <= 700.0 || bar_ground(window, cx) == 1.0);
                let ends = bar_on_picture(window, cx).map(|picture| {
                    assert_eq!(picture.behind[0], picture.behind[1]);
                    assert_eq!(picture.buttons[0], picture.buttons[1]);
                    (picture.behind[0], picture.buttons[0])
                });
                (ends, bar_covered(window, cx))
            })
        };
        // Opened where it was left, scrolled past a masthead not laid out yet.
        assert_eq!(at(900.0, false, 700.0), (None, Some(1.0)));
        // Back up to it and to the top of it, then down again: dark on the
        // white until the bar is mostly its own ground, and light as the
        // window is from there.
        let mut last = 1.0;
        for by in [259.0, 250.0, 235.0, 215.0] {
            let (ends, covered) = at(by, true, 700.0);
            let covered = covered.expect("a masthead");
            assert!(covered < last && covered > 0.0, "{covered} at {by}");
            assert_eq!(ends, Some((false, covered > 0.8)));
            last = covered;
        }
        assert!(last < 0.8, "{last}");
        let clear = (Some((false, false)), Some(0.0));
        assert_eq!(at(150.0, true, 700.0), clear);
        assert_eq!(at(0.0, true, 700.0), clear);
        // With a panel beside the page the bar is over the picture from the
        // top of it, and is frosted there as over any other page.
        assert_eq!(at(0.0, true, 1000.0), (None, None));
        assert_eq!(at(150.0, true, 1000.0), (None, None));
        assert_eq!(at(150.0, true, 700.0), clear);
        // Nothing changes as its foot goes under the bar, nor as the page
        // stops laying it out.
        assert_eq!(at(260.0, true, 700.0), (Some((false, true)), Some(1.0)));
        assert_eq!(at(400.0, true, 700.0), (Some((false, true)), Some(1.0)));
        assert_eq!(at(900.0, false, 700.0), (None, Some(1.0)));
    }

    #[gpui::test]
    fn a_picture_stands_if_it_is_here_and_comes_up_over_another(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let [first, small, whole] = [20, 30, 40].map(plain);
        let drawn = cx.new(|_| Drawn::new(std::slice::from_ref(&first), Some(true)));
        // Each picture from the lowest up, and whether it stands.
        let lie = |cx: &mut TestAppContext| -> Vec<_> {
            cx.run_until_parked_with_frame();
            drawn.read_with(cx, |drawn, _| {
                let layers = drawn.layers.iter();
                layers.map(|at| (at.image.id, at.stands)).collect()
            })
        };
        let draw = |images: &[&Arc<RenderImage>], cx: &mut TestAppContext| {
            let images: Vec<_> = images.iter().map(|image| Arc::clone(image)).collect();
            drawn.update(cx, |drawn, cx| drawn.draw(&images, Some(true), true, cx));
            lie(cx)
        };
        let wait = |cx: &mut TestAppContext| {
            cx.advance_clock(Motion::EMERGE);
            lie(cx)
        };
        assert_eq!(draw(&[&first], cx), [(first.id, true)]);
        // Over what was there, better as more of it lands, until it is whole.
        let two = [(first.id, true), (small.id, false)];
        assert_eq!(draw(&[&small], cx), two);
        let three = [(first.id, true), (small.id, false), (whole.id, false)];
        assert_eq!(draw(&[&small, &whole], cx), three);
        assert_eq!(wait(cx), [(small.id, true), (whole.id, true)]);
        // Changed back part-way: over the one still coming up, not instead.
        draw(&[&first], cx);
        let back = draw(&[&small], cx);
        let [.., (under, false), (over, false)] = back[..] else {
            panic!("{back:?}");
        };
        assert_eq!((under, over), (first.id, small.id));
        assert_eq!(wait(cx), [(small.id, true)]);
        // With no motion it is there at once, and does not come up later.
        cx.update(|cx| KoanTheme::set_low_power(true, cx));
        assert_eq!(draw(&[&whole], cx), [(whole.id, true)]);
        cx.update(|cx| KoanTheme::set_low_power(false, cx));
        assert_eq!(draw(&[&whole], cx), [(whole.id, true)]);
        // The small one landing last is not laid over the whole.
        assert_eq!(draw(&[&small, &whole], cx), [(whole.id, true)]);
    }
}
