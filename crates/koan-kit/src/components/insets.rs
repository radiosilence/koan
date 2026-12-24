//! What is drawn over a window's pages: the system's status bar, notch,
//! home indicator and software keyboard on a phone (zero on the desktop),
//! and the bars a shell draws over its pages, frosted while content runs
//! under them.
//!
//! Grounds and the wash run under all of it; content is held clear. An
//! inset change redraws the window, so an element reading these in its
//! render follows rotation and the keyboard.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Element, ElementId, Global, GlobalElementId, InspectorElementId,
    InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels, RenderOnce, Styled, Window,
    WindowId, canvas, div, linear_color_stop, linear_gradient, px,
};

use super::{Animated, AnimatedQuad, CursorSpot, Ease, SHADED, ScrollSource, ShaderProgram};
use crate::theme::tokens::Motion;
use crate::theme::{Look, drawing_on, drawn_on};

/// Which of the system's insets content keeps clear of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clear {
    /// The status bar, the notch and the home indicator.
    System,
    /// Those and the keyboard while it is up: for what a field sits in.
    Keyboard,
}

/// The insets `clear` names, per edge.
pub fn system_insets(clear: Clear, window: &Window) -> gpui::Edges<Pixels> {
    let insets = window.insets();
    match clear {
        Clear::System => insets.safe_area,
        Clear::Keyboard => insets.effective(),
    }
}

/// Padding that keeps an element's content clear of what the system draws
/// over the window, for any element.
pub trait KoanInsets: Styled + Sized {
    /// Padding that holds the element's children clear of what the system
    /// draws over the window, while the element's own ground fills it.
    fn clear_of_system(self, clear: Clear, window: &Window) -> Self {
        let edges = system_insets(clear, window);
        self.pt(edges.top)
            .pr(edges.right)
            .pb(edges.bottom)
            .pl(edges.left)
    }
}

impl<E: Styled> KoanInsets for E {}

/// What a shell draws over its pages, which run the full height of the
/// stage under it: on a phone the status bar, the bar and any notices under
/// it at the top, and the mini player, the tabs and the home indicator at
/// the foot; on the desktop the page column's toolbar and the transport.
/// Each window keeps its own, measured by its shell (`bar_probe`,
/// `foot_probe`); a window whose shell draws nothing over its pages
/// (Settings, the EQ) has none, and so zero.
#[derive(Clone, Copy, Default, PartialEq)]
struct PageInsets {
    top: Pixels,
    bottom: Pixels,
}

/// A page's picture, as the window's bar stands on it: each of two for its
/// leading end and its trailing one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct UnderBar {
    /// Whether the picture is dark there, which the bar's shade suits.
    pub(super) behind: [bool; 2],
    /// Whether the buttons are drawn as on a dark one: not yet as `behind`
    /// has it while the picture is less than half way up.
    pub(super) buttons: [bool; 2],
    /// The picture is coming up, and the shade with it.
    pub(super) rising: bool,
}

/// A window's insets and its scroll edges: whether the page's content runs
/// under the bar and under the foot, and the tracks its frost fades by.
struct Edges {
    insets: PageInsets,
    /// The page shown, hashed (`page_shown`).
    page: Option<u64>,
    under: (bool, bool),
    /// The picture the bar stands on (`picture_under_bar`).
    picture: Option<UnderBar>,
    /// How wide the bar is.
    bar_width: Pixels,
    /// A picture under the bar of the page being laid out, for that page's
    /// scroll to report.
    found: Option<UnderBar>,
    /// The last report this frame, applied once it is drawn: of two pages
    /// on screen (one swiped away over the other) the one in front, drawn
    /// last, is what the frost follows.
    reported: Option<(bool, bool, Option<UnderBar>)>,
    /// The bar's shade over a picture (`BAR_SHADE`).
    shade: Animated,
    bar: Animated,
    foot: Animated,
}

impl Default for Edges {
    fn default() -> Self {
        let edges = Self {
            insets: PageInsets::default(),
            page: None,
            under: (false, false),
            picture: None,
            bar_width: Pixels::ZERO,
            found: None,
            reported: None,
            shade: Animated::new(),
            bar: Animated::new(),
            foot: Animated::new(),
        };
        edges.shade.hold(0, 0.0);
        edges.shade.hold(1, 0.0);
        edges.bar.hold(0, 0.0);
        edges.foot.hold(0, 0.0);
        edges
    }
}

#[derive(Default)]
struct WindowEdges {
    by_window: HashMap<WindowId, Edges>,
    /// Windows closing are heard, once for the app.
    observing: bool,
}

impl Global for WindowEdges {}

fn page_insets(window: &Window, cx: &App) -> PageInsets {
    cx.try_global::<WindowEdges>()
        .and_then(|edges| edges.by_window.get(&window.window_handle().window_id()))
        .map(|edges| edges.insets)
        .unwrap_or_default()
}

fn edges_mut<'a>(window: &Window, cx: &'a mut App) -> &'a mut Edges {
    if !cx.default_global::<WindowEdges>().observing {
        cx.default_global::<WindowEdges>().observing = true;
        cx.on_window_closed(|cx, closed| {
            cx.default_global::<WindowEdges>().by_window.remove(&closed);
        })
        .detach();
    }
    cx.default_global::<WindowEdges>()
        .by_window
        .entry(window.window_handle().window_id())
        .or_default()
}

/// The room a page leaves at its top for the bar drawn over it (zero where
/// nothing is): the first row of a page that scrolls under the bar starts
/// this far down inside its scroll, and a page that does not scroll is held
/// this far down.
pub fn bar_inset(window: &Window, cx: &App) -> Pixels {
    page_insets(window, cx).top
}

/// The room a page leaves at its end for the foot drawn over it (zero where
/// nothing is): the last row of a page that scrolls under the foot ends
/// this far up from the end of its scroll, and what sits at a page's foot
/// in flow is held this far up.
pub fn foot_inset(window: &Window, cx: &App) -> Pixels {
    page_insets(window, cx).bottom
}

/// Sets `bar_inset`. A change draws every view again, cached ones included,
/// since each page reads the inset in its own render.
pub fn set_bar_inset(inset: Pixels, window: &mut Window, cx: &mut App) {
    let insets = page_insets(window, cx);
    set_page_insets(
        PageInsets {
            top: inset,
            ..insets
        },
        window,
        cx,
    );
}

/// Sets `foot_inset`, as `set_bar_inset` does.
pub fn set_foot_inset(inset: Pixels, window: &mut Window, cx: &mut App) {
    let insets = page_insets(window, cx);
    set_page_insets(
        PageInsets {
            bottom: inset,
            ..insets
        },
        window,
        cx,
    );
}

fn set_page_insets(insets: PageInsets, window: &mut Window, cx: &mut App) {
    if page_insets(window, cx) == insets {
        return;
    }
    edges_mut(window, cx).insets = insets;
    // Usually called while the window draws, when a refresh is not taken.
    window.on_next_frame(|window, _| window.refresh());
}

/// `bar`, something a shell draws over its pages, taking the pointer from
/// the page under it. Not while something is dragged: a drag held at the end
/// of a page's list is over the bar or the foot, and lands in the page when
/// it is let go there.
pub fn over_pages<E: InteractiveElement>(bar: E, cx: &App) -> E {
    if cx.has_active_drag() {
        bar
    } else {
        bar.occlude()
    }
}

/// An element filling its parent that keeps `bar_inset` at the parent's
/// height: in what a shell draws over the top of its pages.
pub fn bar_probe() -> impl IntoElement {
    canvas(
        |bounds, window, cx| {
            edges_mut(window, cx).bar_width = bounds.size.width;
            set_bar_inset(bounds.size.height, window, cx)
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// An element filling its parent that tells `told` its bounds as it is laid
/// out: where something stands, for what moves to it.
pub fn bounds_probe(
    told: impl FnOnce(gpui::Bounds<gpui::Pixels>, &mut gpui::App) + 'static,
) -> impl IntoElement {
    canvas(move |bounds, _, cx| told(bounds, cx), |_, _, _, _| {})
        .absolute()
        .size_full()
}

/// An element filling its parent that keeps `foot_inset` at the parent's
/// height: in what a shell draws over the foot of its pages.
pub fn foot_probe() -> impl IntoElement {
    canvas(
        |bounds, window, cx| set_foot_inset(bounds.size.height, window, cx),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// An element filling its parent, the part of a page a list scrolls in, that
/// holds the list's keyboard cursor clear of the bar and the foot drawn over
/// the page each time the keys move it: the list brings the row on screen
/// by its own lights, then this nudges it out from under them. After the
/// list among the parent's children, so the row has been laid out.
pub fn keep_clear<S: ScrollSource>(spot: &CursorSpot, source: &S) -> impl IntoElement {
    let (spot, source) = (spot.clone(), source.clone());
    canvas(
        move |area, window, cx| {
            let Some(at) = spot.bounds() else {
                return;
            };
            if !spot.clearing() {
                return;
            }
            let top = area.top() + bar_inset(window, cx);
            let bottom = area.bottom() - foot_inset(window, cx);
            let by = if at.top() < top {
                top - at.top()
            } else if at.bottom() > bottom {
                bottom - at.bottom()
            } else {
                return;
            };
            let offset = source.offset();
            let y = (offset.y + by).clamp(-source.max_offset(), Pixels::ZERO);
            source.set_offset(gpui::point(offset.x, y));
            window.refresh();
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// Says that a picture lies under the whole of the bar: what a page's picture
/// finds as it is laid out, before the page's scroll reports its edges. The
/// bar is clear over it but for a shade, and what is on the bar is drawn to be
/// read on it (`OnPicture`).
pub(super) fn picture_under_bar(picture: UnderBar, window: &Window, cx: &mut App) {
    edges_mut(window, cx).found = Some(picture);
}

/// How wide the window's bar is: more than its page, with a panel beside it.
pub(super) fn bar_width(window: &Window, cx: &mut App) -> Pixels {
    edges_mut(window, cx).bar_width
}

/// The picture under the bar, where there is one.
pub(super) fn bar_on_picture(window: &Window, cx: &App) -> Option<UnderBar> {
    cx.try_global::<WindowEdges>()?
        .by_window
        .get(&window.window_handle().window_id())?
        .picture
}

/// Tells the window's frost whether the page's content now runs under its
/// bar and under its foot: what a scroll passing under them reports as it
/// is laid out. A change fades the frost in or out on the GPU, with no
/// frame drawn.
pub fn report_scroll_edges(under_bar: bool, under_foot: bool, window: &mut Window, cx: &mut App) {
    let edges = edges_mut(window, cx);
    let picture = edges.found.take();
    let under_bar = under_bar && picture.is_none();
    let report = (under_bar, under_foot, picture);
    if edges.reported.replace(report).is_some() {
        return;
    }
    let id = window.window_handle().window_id();
    cx.defer(move |cx| {
        let Some(edges) = cx.default_global::<WindowEdges>().by_window.get_mut(&id) else {
            return;
        };
        let Some((bar, foot, picture)) = edges.reported.take() else {
            return;
        };
        let under = (bar, foot);
        let stood = std::mem::replace(&mut edges.picture, picture);
        let repaint = stood != picture;
        if edges.under == under && !repaint {
            return;
        }
        suit_shade(&edges.shade, stood, picture);
        let was = std::mem::replace(&mut edges.under, under);
        if was.0 != under.0 {
            fade_frost(&edges.bar, under.0);
        }
        if was.1 != under.1 {
            fade_frost(&edges.foot, under.1);
        }
        if !SHADED || repaint {
            cx.refresh_windows();
        }
    });
}

/// Has the bar's shade suit `picture`, where it suited `stood`: along with the
/// picture as that comes up, and at once where it is there. Where the ends are
/// unlike there is none, which would be against one of them; each is then far
/// enough from its buttons without it.
fn suit_shade(shade: &Animated, stood: Option<UnderBar>, picture: Option<UnderBar>) {
    let suits = |picture: Option<UnderBar>| {
        let [leading, trailing] = picture?.behind;
        (leading == trailing).then_some(leading)
    };
    let ground = suits(picture);
    if ground == suits(stood) {
        return;
    }
    for (track, dark) in [false, true].into_iter().enumerate() {
        let part = if ground == Some(dark) { 1.0 } else { 0.0 };
        if picture.is_some_and(|picture| picture.rising) {
            shade.to(track, part, Motion::EMERGE, Ease::InOut);
        } else {
            shade.hold(track, part);
        }
    }
}

/// Brings a frost's tint in as content comes under it, and takes it away.
pub(super) fn fade_frost(animated: &Animated, on: bool) {
    animated.to(0, if on { 1.0 } else { 0.0 }, Motion::NORMAL, Ease::InOut);
}

/// Names the page the window shows, as its shell draws: when it is another
/// page than last time, the scroll edges are cleared, so its own scroll
/// reports them again as it is laid out and a page with none leaves the
/// frost clear.
pub fn page_shown(page: impl Hash, window: &mut Window, cx: &mut App) {
    let mut hasher = DefaultHasher::new();
    page.hash(&mut hasher);
    let page = hasher.finish();
    let edges = edges_mut(window, cx);
    if edges.page == Some(page) {
        return;
    }
    edges.page = Some(page);
    report_scroll_edges(false, false, window, cx);
    // A page drawn from a cached view would otherwise keep its last
    // prepaint, and its scroll would never report its edges again.
    window.refresh();
}

/// How much a frosted ground blurs what lies under it.
pub(super) const FROST_BLUR: Pixels = px(14.);
/// How much of the ground's colour a frosted ground lays over the blur.
const FROST_TINT: f32 = 0.45;
/// A frost's tint: track 0 how much of it shows; `u[0..4]` its colour.
pub(super) static FROST: ShaderProgram = ShaderProgram {
    name: "koan-frost",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    return float4(u[0], u[1], u[2], u[3] * koan_track(u, 0, time));
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    return vec4<f32>(u[0].xyz, u[0].w * koan_track(u, 0u, time));
}
"#,
    prepare: None,
};

/// The shade of a bar over a picture, whole over its buttons and fading out
/// at its foot. Uniforms: the light appearance's ground from 0 and the dark
/// one's from 4, each as strong as the shade is. Tracks: 0 how much of the
/// first shows and 1 how much of the second.
pub(super) static BAR_SHADE: ShaderProgram = ShaderProgram {
    name: "koan-bar-shade",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float light = u[3] * koan_track(u, 0, time);
    float dark = u[7] * koan_track(u, 1, time);
    float whole = light + dark;
    float3 ground = mix(float3(u[0], u[1], u[2]), float3(u[4], u[5], u[6]), whole > 0.0 ? dark / whole : 0.0);
    return float4(ground, whole * clamp((1.0 - position.y / size.y) / 0.7, 0.0, 1.0));
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let light = u[0].w * koan_track(u, 0u, time);
    let dark = u[1].w * koan_track(u, 1u, time);
    let whole = light + dark;
    var part = 0.0;
    if (whole > 0.0) {
        part = dark / whole;
    }
    let ground = mix(u[0].xyz, u[1].xyz, part);
    return vec4<f32>(ground, whole * clamp((1.0 - position.y / size.y) / 0.7, 0.0, 1.0));
}
"#,
    prepare: None,
};

/// Which of a window's edges a frost grounds.
#[derive(Clone, Copy)]
enum Edge {
    Bar,
    Foot,
}

/// What is drawn over a page's picture, a shell's bar or the page's header:
/// light on a dark one and dark on a light one.
pub struct OnPicture {
    on: Option<bool>,
    child: AnyElement,
}

impl OnPicture {
    /// The bar of the page in front. A page's that is only uncovered behind
    /// it goes without.
    pub fn bar(bar: impl IntoElement, window: &Window, cx: &App) -> Self {
        Self {
            on: bar_on_picture(window, cx).map(|picture| picture.buttons[0]),
            child: bar.into_any_element(),
        }
    }

    /// The trailing buttons of a bar, which may stand on a part of the
    /// picture unlike the one its leading buttons do.
    pub(super) fn trailing(child: impl IntoElement, window: &Window, cx: &App) -> Self {
        let on = drawing_on(cx)
            .and(bar_on_picture(window, cx))
            .map(|picture| picture.buttons[1]);
        Self {
            on,
            child: child.into_any_element(),
        }
    }

    /// What stands on a page's own picture, which is `dark`, or light; with
    /// `None`, on no picture yet.
    pub(super) fn over(dark: Option<bool>, child: impl IntoElement) -> Self {
        Self {
            on: dark,
            child: child.into_any_element(),
        }
    }

    /// Something in the bar, or opened from it, drawn as the rest of the
    /// window is, since it has a ground of its own.
    pub(super) fn off(child: impl IntoElement) -> Self {
        Self {
            on: None,
            child: child.into_any_element(),
        }
    }

    /// Whether the window's status bar stands on a dark picture, where it
    /// stands on one.
    #[cfg(target_os = "ios")]
    pub(super) fn status(window: &Window, cx: &App) -> Option<bool> {
        bar_on_picture(window, cx).map(|picture| picture.buttons[0])
    }
}

/// Notices that hang under a bar's buttons: frosted where the bar over them is
/// clear, for a line of text to be read on any picture.
#[derive(IntoElement)]
pub struct BarNotices(AnyElement);

impl BarNotices {
    /// `notices`, each of which may draw nothing.
    pub fn new(notices: impl IntoElement) -> Self {
        Self(notices.into_any_element())
    }
}

impl RenderOnce for BarNotices {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .relative()
            .when(drawing_on(cx).is_some(), |d| {
                d.child(OnPicture::off(Frost::bar()))
            })
            .child(OnPicture::off(self.0))
    }
}

impl Element for OnPicture {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let layout = drawn_on(self.on, window, cx, |window, cx| {
            self.child.request_layout(window, cx)
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        drawn_on(self.on, window, cx, |window, cx| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        drawn_on(self.on, window, cx, |window, cx| {
            self.child.paint(window, cx)
        });
    }
}

/// How much of the ground the shade over a picture is at the bar's top, and
/// behind a header at the picture's foot.
pub(super) const SHADE: f32 = 0.55;
/// How far past the bar's foot, or the header's top, the shade fades out.
pub(super) const SHADE_PAST: Pixels = px(32.0);

/// The ground of what a shell draws over its pages, filling its parent,
/// which is `relative`, and drawn before the rest of it: clear while
/// nothing is under it, and frosted as the system's bars are while the
/// page's content runs under it (what lies under blurred, and under a foot
/// tinted with the page's ground; a bar is tinted only where the renderer
/// cannot blur). With less
/// transparency asked for, opaque and unblurred while content is under it.
#[derive(IntoElement)]
pub struct Frost {
    edge: Edge,
}

impl Frost {
    /// Under a bar at the top of the pages.
    pub fn bar() -> Self {
        Self { edge: Edge::Bar }
    }

    /// Under a foot at the end of the pages.
    pub fn foot() -> Self {
        Self { edge: Edge::Foot }
    }
}

impl RenderOnce for Frost {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let edges = edges_mut(window, cx);
        let (animated, under) = match self.edge {
            Edge::Bar => (edges.bar.clone(), edges.under.0),
            Edge::Foot => (edges.foot.clone(), edges.under.1),
        };
        // A bar is blurred alone where the renderer blurs: a tint of the
        // ground over it darkens a bold wash. The foot keeps the tint, which
        // sets the transport apart from the page. The ground stays for less
        // transparency, and as the whole frost where nothing blurs.
        let tinted = !SHADED || look.opaque || matches!(self.edge, Edge::Foot);
        if matches!(self.edge, Edge::Bar)
            && drawing_on(cx).is_some()
            && bar_on_picture(window, cx).is_some()
        {
            return bar_shade(window, cx).into_any_element();
        }
        frost(&animated, under, FROST_BLUR, tinted, &look).into_any_element()
    }
}

/// The ground of a bar over a picture, out past its foot.
fn bar_shade(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let grounds = [false, true].map(|dark| {
        drawn_on(Some(dark), window, cx, |window, cx| {
            Look::of(window, cx).palette.bg.hsla().opacity(SHADE)
        })
    });
    let shade = &edges_mut(window, cx).shade;
    let place = div().absolute().top_0().left_0().right_0();
    let place = place.bottom(-SHADE_PAST);
    if SHADED {
        shade.set_color(0, grounds[0]);
        shade.set_color(4, grounds[1]);
        return place.child(
            AnimatedQuad::new(&BAR_SHADE, shade)
                .decorative()
                .absolute()
                .inset_0(),
        );
    }
    let mut shown = grounds.into_iter().enumerate();
    let shown = shown.find(|(track, _)| shade.track(*track).to > 0.0);
    place.when_some(shown, |place, (_, ground)| {
        place.bg(linear_gradient(
            180.,
            linear_color_stop(ground, 0.3),
            linear_color_stop(ground.opacity(0.), 1.),
        ))
    })
}

/// A frosted ground filling its parent: what lies under it blurred by
/// `blur`, whole from the first pixel to the last, and where `tinted` the page's ground
/// laid over it as far as `animated`'s track 0 says. With less transparency
/// asked for, the ground alone, opaque.
pub(super) fn frost(
    animated: &Animated,
    under: bool,
    blur: Pixels,
    tinted: bool,
    look: &Look,
) -> impl IntoElement + use<> {
    let ground = look.palette.bg.hsla();
    let color = if look.opaque {
        ground
    } else {
        ground.opacity(FROST_TINT)
    };
    let blur =
        (!look.opaque && blur > px(0.0)).then(|| div().absolute().inset_0().backdrop_blur(blur));
    let tint = tinted.then(|| {
        if SHADED {
            animated.set_color(0, color);
            AnimatedQuad::new(&FROST, animated)
                .decorative()
                .absolute()
                .inset_0()
                .into_any_element()
        } else {
            div()
                .absolute()
                .inset_0()
                .when(under, |d| d.bg(color))
                .into_any_element()
        }
    });
    div().absolute().inset_0().children(blur).children(tint)
}

/// A frosted ground for any element: what lies under it blurred and
/// tinted, or opaque where less transparency is asked for.
pub trait KoanFrosted: Styled + Sized {
    /// A frosted ground standing as it is, whatever is under it: what lies
    /// under blurred. With less
    /// transparency asked for, the ground opaque and nothing blurred. Where
    /// the renderer cannot blur, the tint alone. A bar a page scrolls under
    /// takes `Frost`, which stays clear while nothing is.
    fn frosted(self, look: &Look) -> Self {
        let ground = look.palette.bg.hsla();
        if look.opaque {
            self.bg(ground)
        } else if SHADED {
            self.backdrop_blur(FROST_BLUR)
        } else {
            self.backdrop_blur(FROST_BLUR)
                .bg(ground.opacity(FROST_TINT))
        }
    }
}

impl<E: Styled> KoanFrosted for E {}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;
    use gpui::{Context, Render, TestAppContext};
    use std::cell::RefCell;
    use std::rc::Rc;

    type Seen = Rc<RefCell<Vec<(&'static str, bool)>>>;

    #[derive(IntoElement)]
    struct Sees(&'static str, Seen);

    impl RenderOnce for Sees {
        fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
            self.1
                .borrow_mut()
                .push((self.0, Look::of(window, cx).dark));
            div()
        }
    }

    struct Shell(Seen);

    impl Render for Shell {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let sees = |name| Sees(name, self.0.clone());
            div()
                .child(OnPicture::bar(
                    super::super::Toolbar::new()
                        .leading(sees("leading"))
                        .leading(OnPicture::off(sees("menu")))
                        .trailing(sees("trailing")),
                    window,
                    cx,
                ))
                .child(super::super::Toolbar::new().trailing(sees("behind")))
        }
    }

    fn stood(behind: [bool; 2]) -> UnderBar {
        UnderBar {
            behind,
            buttons: behind,
            rising: false,
        }
    }

    #[test]
    fn the_bars_shade_comes_up_with_a_picture_and_is_there_with_one_that_stands() {
        let shade = Animated::new();
        // Where each ground is going, and how long it takes.
        let going = || [0, 1].map(|k| (shade.track(k).to, shade.track(k).length));
        let emerge = Motion::EMERGE.as_secs_f32();
        let (dark, light) = (stood([true; 2]), stood([false; 2]));
        let rising = |at: UnderBar| Some(UnderBar { rising: true, ..at });
        suit_shade(&shade, None, rising(dark));
        assert_eq!(going(), [(0.0, emerge), (1.0, emerge)]);
        // Half way up the buttons turn, and at the end it stands.
        suit_shade(&shade, rising(dark), Some(dark));
        assert_eq!(going(), [(0.0, emerge), (1.0, emerge)]);
        suit_shade(&shade, Some(dark), rising(light));
        assert_eq!(going(), [(1.0, emerge), (0.0, emerge)]);
        // Unlike ends have none, and one scrolled back to is shaded at once.
        suit_shade(&shade, Some(light), Some(stood([true, false])));
        assert_eq!(going(), [(0.0, 0.0), (0.0, 0.0)]);
        suit_shade(&shade, None, Some(light));
        assert_eq!(going(), [(1.0, 0.0), (0.0, 0.0)]);
    }

    #[gpui::test]
    fn each_end_of_the_bar_suits_the_picture_behind_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let seen = Seen::default();
        let (_, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            edges_mut(window, cx).picture = Some(stood([true, false]));
            Shell(seen.clone())
        });
        cx.run_until_parked_with_frame();
        let told = |name| {
            let seen = seen.borrow();
            seen.iter().rev().find(|(n, _)| *n == name).unwrap().1
        };
        assert!(told("leading"));
        assert!(!told("trailing"));
        assert!(!told("menu"));
        assert!(!told("behind"));
        cx.update(|window, cx| {
            edges_mut(window, cx).picture = Some(stood([true, true]));
            window.refresh();
        });
        cx.run_until_parked_with_frame();
        assert!(told("trailing"));
        assert!(!told("behind"));
    }
}
