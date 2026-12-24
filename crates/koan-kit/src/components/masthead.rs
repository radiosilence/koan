//! A picture across the top of a page, out to its edges and up under the
//! bar, which is clear over it: whose page it is, before anything on it is
//! read. The page's header stands at its foot, drawn light on a dark picture
//! and dark on a light one.
//!
//! A picture that lands after the page is drawn comes up slowly, over the
//! ground or over the one it takes the place of, and what stands on it turns
//! light or dark once it is half way there. One that is here when the
//! masthead is first drawn stands at once, so nothing fades in again as the
//! page scrolls back to it.

use std::sync::Arc;

use gpui::prelude::*;
use gpui::*;

use super::insets::{SHADE, SHADE_PAST, bar_on_picture, bar_width, picture_under_bar};
use super::page::head;
use super::{
    Clear, CoverArt, FadeIn, OnPicture, PageHeader, ToolbarMetrics, Tooltip, accessible, bar_inset,
    child, system_insets,
};
use crate::theme::accent::oklch::luminance;
use crate::theme::tokens::Motion;
use crate::theme::{KoanTheme, Look};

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

/// Tells the bar of `image` for as long as it lies under all of it.
fn tells_bar(image: Arc<RenderImage>, ground: Rgba) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let room = bounds.size;
            // The page is clipped to where it scrolls, whose top is the bar's.
            let above = window.content_mask().bounds.top() - bounds.top();
            let bar = bar_inset(window, cx);
            if bar <= Pixels::ZERO || above + bar > room.height {
                return;
            }
            // A panel beside the page has some of the bar over it.
            if bar_width(window, cx) > room.width + px(1.0) {
                return;
            }
            let buttons = above + system_insets(Clear::System, window).top;
            let row = Bounds {
                origin: point(Pixels::ZERO, buttons.max(Pixels::ZERO)),
                size: size(room.width, ToolbarMetrics::HEIGHT),
            };
            if let Some([leading, trailing]) =
                behind_ends(&image, placed(&image, room), row, ground)
            {
                let was = bar_on_picture(window, cx);
                let dark = [
                    reads_dark(leading, was.map(|[leading, _]| leading)),
                    reads_dark(trailing, was.map(|[_, trailing]| trailing)),
                ];
                picture_under_bar(dark, window, cx);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// `image` covering whatever it is laid out in.
fn laid(image: Arc<RenderImage>) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let mut place = placed(&image, bounds.size);
            place.origin += bounds.origin;
            if let Err(e) = window.paint_image(bounds, place, Corners::default(), image, 0, false) {
                log::warn!("a page's picture: {e}");
            }
        },
    )
    .size_full()
}

/// What has a header read on the picture behind it, filling the header and a
/// little above: a shade of the ground, whole from the title down.
#[derive(IntoElement)]
struct HeaderShade;

impl RenderOnce for HeaderShade {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let ground = Look::of(window, cx).palette.bg.hsla();
        div().size_full().bg(linear_gradient(
            180.,
            linear_color_stop(ground.opacity(0.), 0.),
            linear_color_stop(ground.opacity(SHADE), 0.5),
        ))
    }
}

/// What a masthead has drawn, by which what lands later arrives.
struct Drawn {
    /// The pictures that were here as it was first drawn, until another takes
    /// their place.
    stood: Vec<ImageId>,
    /// None was, so the header's shade comes up with the first.
    bare: bool,
    now: Vec<Arc<RenderImage>>,
    /// What the picture coming up takes the place of, under it until it is
    /// whole.
    before: Option<Arc<RenderImage>>,
    /// Whether what stands on the picture is drawn for a dark one.
    dark: Option<bool>,
    /// A picture is less than half way up.
    faint: bool,
    _arriving: Option<Task<()>>,
}

impl Drawn {
    fn new(images: &[Arc<RenderImage>], dark: Option<bool>) -> Self {
        Self {
            stood: images.iter().map(|image| image.id).collect(),
            bare: dark.is_none(),
            now: images.to_vec(),
            before: None,
            dark,
            faint: false,
            _arriving: None,
        }
    }

    /// Takes what there is to draw now: `images`, the last over the others,
    /// on which things are read as on a `dark` one, in a window that is
    /// `window_dark`.
    fn draw(
        &mut self,
        images: Vec<Arc<RenderImage>>,
        dark: Option<bool>,
        window_dark: bool,
        cx: &mut Context<Self>,
    ) {
        let held = |image: &Arc<RenderImage>| self.now.iter().any(|now| now.id == image.id);
        if images.is_empty() {
            (self.before, self.faint, self._arriving) = (None, false, None);
        } else if !images.iter().any(held) && KoanTheme::motion_allowed(cx) {
            self.stood.clear();
            self.before = self.now.pop();
            self.faint = true;
            let clock = cx.background_executor().clone();
            self._arriving = Some(cx.spawn(async move |this, cx| {
                let half = || clock.timer(Motion::EMERGE / 2);
                half().await;
                this.update(cx, |this, cx| {
                    this.faint = false;
                    cx.notify();
                })
                .ok();
                half().await;
                this.update(cx, |this, cx| {
                    if this.before.take().is_some() {
                        cx.notify();
                    }
                })
                .ok();
            }));
        }
        self.now = images;
        let turns = dark.is_some_and(|dark| dark != self.dark.unwrap_or(window_dark));
        if !(turns && self.faint) {
            self.dark = dark;
        }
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
        let drawn = window.use_keyed_state(child(&self.id, "drawn"), cx, |_, _| {
            Drawn::new(&images, dark)
        });
        drawn.update(cx, |drawn, cx| drawn.draw(images, dark, look.dark, cx));
        let drawn = drawn.read(cx);
        let (dark, bare, stood) = (drawn.dark, drawn.bare, drawn.stood.clone());
        let before = drawn.before.clone();
        // With less transparency asked for the bar keeps its ground.
        let under = if look.opaque {
            None
        } else if drawn.faint {
            before.clone()
        } else {
            drawn.now.last().cloned()
        };
        let layer = || div().absolute().inset_0();
        let layers = self.layers.into_iter().filter_map(move |art| {
            Some(match art {
                CoverArt::Image(image) if stood.contains(&image.id) => layer().child(laid(image)),
                CoverArt::Image(image) => {
                    let id = ("masthead-picture", image.id.0);
                    layer().child(FadeIn::new(id, laid(image)).fill().slowly())
                }
                CoverArt::Colour(colour) => layer().bg(colour),
                CoverArt::Loading | CoverArt::Missing => return None,
            })
        });
        let picture = accessible(div().id(self.id), Role::Button, Some(self.label))
            .overflow_hidden()
            .bg(ground)
            .cursor_pointer()
            .tooltip(move |window, cx| Tooltip::view(tip.clone(), window, cx))
            .children(before.map(|image| layer().child(laid(image))))
            .children(layers)
            .children(under.map(|image| tells_bar(image, ground.into())))
            .on_click(self.on_click);
        let page = div().relative().w(room.width).flex().flex_col();
        if look.opaque || look.contrast {
            return page
                .child(picture.relative().w_full().h(room.height).flex_none())
                .children(self.header.map(|header| head(header, &look)));
        }
        page.min_h(room.height)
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
                        .children(dark.map(|_| {
                            let shade = div()
                                .absolute()
                                .top(-SHADE_PAST)
                                .bottom_0()
                                .left_0()
                                .right_0();
                            if bare {
                                let id = "masthead-shade";
                                shade.child(FadeIn::new(id, HeaderShade).fill().slowly())
                            } else {
                                shade.child(HeaderShade)
                            }
                        }))
                        .child(head(header.on_picture(), &look).relative()),
                )
            }))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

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

    struct Page {
        picture: CoverArt,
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
        }
    }

    #[gpui::test]
    fn a_header_stands_on_the_picture_and_suits_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let (dark, pressed) = (Rc::default(), Rc::default());
        let (page, cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            Page {
                picture: CoverArt::Image(plain(20)),
                dark: Rc::clone(&dark),
                pressed: Rc::clone(&pressed),
                tall: px(20.0),
            }
        });
        cx.run_until_parked();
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
        cx.run_until_parked();
        cx.executor().advance_clock(Motion::EMERGE);
        cx.run_until_parked();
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
        let (page, cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            Page {
                picture: CoverArt::Loading,
                dark: Rc::clone(&dark),
                pressed: Rc::default(),
                tall: px(20.0),
            }
        });
        cx.run_until_parked();
        assert_eq!(*dark.borrow(), Some(false));
        // The first over the ground, then one over another.
        for (shade, reads_dark) in [(20, true), (230, false)] {
            page.update(cx, |page, cx| {
                page.picture = CoverArt::Image(plain(shade));
                cx.notify();
            });
            cx.run_until_parked();
            assert_eq!(*dark.borrow(), Some(!reads_dark));
            cx.executor().advance_clock(Motion::EMERGE / 2);
            cx.run_until_parked();
            assert_eq!(*dark.borrow(), Some(reads_dark));
            cx.executor().advance_clock(Motion::EMERGE);
            cx.run_until_parked();
        }
    }

    #[gpui::test]
    fn a_picture_stands_if_it_is_here_and_comes_up_over_another(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let [first, small, whole] = [20, 30, 40].map(plain);
        let ids = |images: &[Arc<RenderImage>]| -> Vec<_> { images.iter().map(|i| i.id).collect() };
        let drawn = cx.new(|_| Drawn::new(std::slice::from_ref(&first), Some(true)));
        let mut draw = |images: &[Arc<RenderImage>]| {
            drawn.update(cx, |drawn, cx| {
                drawn.draw(images.to_vec(), Some(true), true, cx);
            });
            cx.run_until_parked();
            drawn.read_with(cx, |drawn, _| {
                let before = drawn.before.as_ref().map(|image| image.id);
                (drawn.stood.clone(), before, drawn.faint)
            })
        };
        let one = std::slice::from_ref(&first);
        assert_eq!(draw(one), (ids(one), None, false));
        let small_alone = [small.clone()];
        assert_eq!(draw(&small_alone), (Vec::new(), Some(first.id), true));
        // The same picture whole is no other picture.
        assert_eq!(draw(&[small, whole]), (Vec::new(), Some(first.id), true));
        cx.executor().advance_clock(Motion::EMERGE / 2);
        cx.run_until_parked();
        cx.executor().advance_clock(Motion::EMERGE / 2);
        cx.run_until_parked();
        drawn.read_with(cx, |drawn, _| {
            assert!(drawn.before.is_none() && !drawn.faint);
        });
    }
}
