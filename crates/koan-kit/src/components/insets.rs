//! What is drawn over a window's pages: the system's status bar, notch,
//! home indicator and software keyboard on a phone (zero on the desktop),
//! and the bars a shell draws over its pages, frosted while content runs
//! under them.
//!
//! Grounds and the wash run under all of it; content is held clear. An
//! inset change redraws the window, so an element reading these in its
//! render follows rotation and the keyboard.

use std::any::Any;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::rc::{Rc, Weak};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, Corners, Element, ElementId, Global, GlobalElementId,
    InspectorElementId, InteractiveElement, IntoElement, LayoutId, ParentElement, Pixels,
    RenderOnce, Styled, Window, WindowId, canvas, div, fill, linear_color_stop, linear_gradient,
    px,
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
    /// has it while the picture is less than half way up, and as the window
    /// is once the bar has mostly covered it.
    pub(super) buttons: [bool; 2],
    /// The picture is coming up, and the shade with it.
    pub(super) rising: bool,
}

/// A page's masthead, as the bar stands over it: the picture on it, once there
/// is one and until the page is scrolled past it.
type Head = Option<UnderBar>;

/// How a page lies under the bar and the foot of the shell it is in: whether
/// its content runs under each, and what its bar is drawn by.
struct PageEdges {
    under: (bool, bool),
    /// The masthead of a page that has one (`masthead_under_bar`).
    head: Option<Head>,
    /// How far the bar has covered that masthead: from 0, clear over it, to 1
    /// as its foot reaches the bar's. Read as the bar paints, so it is where
    /// the page is in the same frame.
    covered: f32,
    /// How each of the page's scrolls lies, for as long as it is there.
    scrolls: Vec<(Weak<dyn Any>, Reach)>,
    /// The masthead under the bar of the page as it is laid out, and how far
    /// that is covered, for the page's scroll to report.
    found: Option<(Head, f32)>,
    /// The last report this frame, applied once it is drawn.
    reported: Option<(bool, bool, Option<Head>)>,
    /// The bar's shade over a picture (`BAR_SHADE`).
    shade: Animated,
    bar: Animated,
}

impl Default for PageEdges {
    fn default() -> Self {
        let edges = Self {
            under: (false, false),
            head: None,
            covered: 0.0,
            scrolls: Vec::new(),
            found: None,
            reported: None,
            shade: Animated::new(),
            bar: Animated::new(),
        };
        edges.shade.hold(0, 0.0);
        edges.shade.hold(1, 0.0);
        edges.bar.hold(0, 0.0);
        edges
    }
}

impl PageEdges {
    /// The scrolls still there.
    fn scrolls(&self) -> impl Iterator<Item = Reach> {
        let there = self
            .scrolls
            .iter()
            .filter(|(held, _)| held.strong_count() > 0);
        there.map(|(_, reach)| *reach)
    }

    /// How much of its ground the bar has over a page with no masthead, from
    /// 0, clear, to 1: what the scroll furthest under it asks for.
    fn ground(&self) -> f32 {
        self.scrolls().map(Reach::ground).fold(0.0, f32::max)
    }
}

/// A window's insets, and the edges of the pages it is drawing: the one in
/// front, and the one under it that a swipe back uncovers.
struct Edges {
    insets: PageInsets,
    /// How wide the bar is.
    bar_width: Pixels,
    /// The page in front, hashed (`page_shown`).
    front: u64,
    /// It has just come to the front.
    arriving: bool,
    /// The page being drawn where that is the one under (`PageBehind`).
    behind: Option<u64>,
    pages: HashMap<u64, PageEdges>,
    /// The foot stands over every page: whether the one in front runs under
    /// it, and the track its frost fades by.
    under_foot: bool,
    foot: Animated,
}

impl Default for Edges {
    fn default() -> Self {
        let foot = Animated::new();
        foot.hold(0, 0.0);
        Self {
            insets: PageInsets::default(),
            bar_width: Pixels::ZERO,
            front: 0,
            arriving: false,
            behind: None,
            pages: HashMap::new(),
            under_foot: false,
            foot,
        }
    }
}

impl Edges {
    fn drawing(&self) -> u64 {
        self.behind.unwrap_or(self.front)
    }

    /// Has the foot suit the page in front: whether that changed it.
    fn suit_foot(&mut self) -> bool {
        let front = self.pages.get(&self.front);
        let under = front.is_some_and(|page| page.under.1);
        let changed = std::mem::replace(&mut self.under_foot, under) != under;
        if changed {
            fade_frost(&self.foot, under);
        }
        changed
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

/// The edges of the page being drawn.
fn page_mut<'a>(window: &Window, cx: &'a mut App) -> &'a mut PageEdges {
    let edges = edges_mut(window, cx);
    let page = edges.drawing();
    edges.pages.entry(page).or_default()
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

/// Says that a masthead lies under the bar, `covered` so far by it: what it
/// finds as it is laid out, before the page's scroll reports its edges. The bar
/// is clear over its picture but for a shade, gaining its ground as it covers
/// it, and what is on the bar is drawn to be read on it (`OnPicture`).
pub(super) fn masthead_under_bar(head: Head, covered: f32, window: &Window, cx: &mut App) {
    page_mut(window, cx).found = Some((head, covered));
}

/// Whether the bar is wider than a page this `wide`: a panel beside the page
/// has some of the bar over it, which is then frosted as over any other.
pub(super) fn bar_past_page(wide: Pixels, window: &Window, cx: &mut App) -> bool {
    edges_mut(window, cx).bar_width > wide + px(1.0)
}

/// The picture under the bar, where there is one.
pub(super) fn bar_on_picture(window: &Window, cx: &App) -> Option<UnderBar> {
    let edges = cx.try_global::<WindowEdges>()?;
    let edges = edges.by_window.get(&window.window_handle().window_id())?;
    edges.pages.get(&edges.drawing())?.head?
}

/// Whether the page being drawn is the one under a swipe back (`PageBehind`).
pub(super) fn drawing_behind(window: &Window, cx: &mut App) -> bool {
    edges_mut(window, cx).behind.is_some()
}

/// How much of its ground the bar has.
#[cfg(test)]
pub(super) fn bar_ground(window: &Window, cx: &mut App) -> f32 {
    let page = page_mut(window, cx);
    page.head.map_or(page.ground(), |_| page.covered)
}

/// How far the bar has covered the page's masthead, where it has one.
#[cfg(test)]
pub(super) fn bar_covered(window: &Window, cx: &mut App) -> Option<f32> {
    let page = page_mut(window, cx);
    page.head.map(|_| page.covered)
}

/// How one scroll of a page lies under the bar and the foot.
#[derive(Clone, Copy)]
pub(super) struct Reach {
    /// How far its content is scrolled under the bar.
    pub(super) scrolled: Pixels,
    pub(super) under_foot: bool,
    pub(super) headed: Headed,
}

/// Whether a scroll's content is headed by a masthead.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Headed {
    No,
    /// By one with the whole bar over it. It says where it lies for as long as
    /// it is laid out, and a list lays out only what is near: scrolled past,
    /// the bar keeps the ground it covered it with.
    Alone,
    /// By one with a panel beside it that has part of the bar: the picture is
    /// under the bar from the first, which is frosted as over any other page.
    Beside,
}

impl Reach {
    /// Whether anything is under the bar.
    fn is_under(self) -> bool {
        self.headed == Headed::Beside || self.scrolled > px(0.5)
    }

    /// How much of its ground it asks of the bar.
    fn ground(self) -> f32 {
        match self.headed {
            Headed::Beside => 1.0,
            Headed::No | Headed::Alone => (self.scrolled / FROST_BLUR).clamp(0.0, 1.0),
        }
    }
}

/// Tells the window's frost how far a page's content reaches under its bar and
/// its foot: what a scroll passing under them reports as it is laid out. The
/// bar's ground comes in with the distance; the foot's fades in or out on the
/// GPU, with no frame drawn. `scroll` is what the scroll keeps between frames:
/// its report counts, beside those of the page's other scrolls, until that is
/// dropped, so one in a cached view that is not laid out again still does.
pub(super) fn report_reach<T: 'static>(
    scroll: &Rc<T>,
    reach: Reach,
    window: &mut Window,
    cx: &mut App,
) {
    let opaque = Look::of(window, cx).opaque;
    let page = page_mut(window, cx);
    let this = Rc::as_ptr(scroll).cast::<()>();
    page.scrolls
        .retain(|(held, _)| held.strong_count() > 0 && held.as_ptr().cast::<()>() != this);
    let held: Weak<dyn Any> = Rc::downgrade(scroll) as _;
    page.scrolls.push((held, reach));
    let past = reach.headed == Headed::Alone && reach.is_under() && !opaque;
    let found = page.found.take().or(past.then_some((None, 1.0)));
    report(found, window, cx);
}

fn report(found: Option<(Head, f32)>, window: &mut Window, cx: &mut App) {
    let page = edges_mut(window, cx).drawing();
    let edges = page_mut(window, cx);
    let head = found.map(|(head, _)| head);
    edges.covered = found.map_or(0.0, |(_, covered)| covered);
    let under_bar = edges.scrolls().any(Reach::is_under) && head.is_none();
    let under_foot = edges.scrolls().any(|reach| reach.under_foot);
    let report = (under_bar, under_foot, head);
    if edges.reported.replace(report).is_some() {
        return;
    }
    let id = window.window_handle().window_id();
    cx.defer(move |cx| {
        let edges = cx.default_global::<WindowEdges>().by_window.get_mut(&id);
        let Some(window) = edges else { return };
        let Some(edges) = window.pages.get_mut(&page) else {
            return;
        };
        let Some((bar, foot, head)) = edges.reported.take() else {
            return;
        };
        let stood = std::mem::replace(&mut edges.head, head);
        let was = std::mem::replace(&mut edges.under, (bar, foot));
        if stood != head {
            suit_shade(&edges.shade, stood.flatten(), head.flatten());
        }
        if was.0 != bar {
            fade_frost(&edges.bar, bar);
        }
        let changed = window.suit_foot() || was.0 != bar;
        if stood != head || (!SHADED && changed) {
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

/// Names the page the window shows, as its shell draws. When it is another
/// page than last time the bar stands over it as it did when that was last
/// drawn, in front or under (`PageBehind`), or else as over the page before.
/// The window is then drawn again with nothing from a cache: the page's own
/// scroll reports its edges, and a page with none leaves the frost clear.
pub fn page_shown(page: impl Hash, window: &mut Window, cx: &mut App) {
    let page = hashed(page);
    let edges = edges_mut(window, cx);
    if edges.front == page {
        if std::mem::take(&mut edges.arriving) {
            report(None, window, cx);
        }
        return;
    }
    let was = std::mem::replace(&mut edges.front, page);
    edges.arriving = true;
    edges.pages.retain(|kept, _| *kept == page || *kept == was);
    if !edges.pages.contains_key(&page) {
        // From where the last page left the bar's ground.
        let under = edges.pages.get(&was).is_some_and(|was| was.under.0);
        let new = PageEdges {
            under: (under, edges.under_foot),
            ..PageEdges::default()
        };
        new.bar.hold(0, if under { 1.0 } else { 0.0 });
        edges.pages.insert(page, new);
    }
    edges.suit_foot();
    cx.defer(|cx| cx.refresh_windows());
}

fn hashed(page: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    page.hash(&mut hasher);
    hasher.finish()
}

/// A page under the one in front, with its own bar: what a swipe back
/// uncovers. The bar lies over it as it will once the page is in front, so
/// nothing changes as it lands.
pub struct PageBehind {
    page: u64,
    child: AnyElement,
}

impl PageBehind {
    /// `child` is `page`, as `page_shown` names it, and its bar.
    pub fn new(page: impl Hash, child: impl IntoElement) -> Self {
        Self {
            page: hashed(page),
            child: child.into_any_element(),
        }
    }

    fn within<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        draw: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let was = edges_mut(window, cx).behind.replace(self.page);
        let drawn = draw(&mut self.child, window, cx);
        edges_mut(window, cx).behind = was;
        drawn
    }
}

impl Element for PageBehind {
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
        let layout = self.within(window, cx, |child, window, cx| {
            child.request_layout(window, cx)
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
        self.within(window, cx, |child, window, cx| {
            child.prepaint(window, cx);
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
        self.within(window, cx, |child, window, cx| child.paint(window, cx));
    }
}

/// How much a frosted ground blurs what lies under it, growing a point for
/// each that the page is scrolled under a bar, or a sheet's body under its
/// head.
pub(super) const FROST_BLUR: Pixels = px(14.);
/// How much of the ground's colour a frosted ground lays over the blur.
const FROST_TINT: f32 = 0.45;
/// How much of the ground a bar lays over the blur once it has covered a
/// page's picture.
const COVERED_TINT: f32 = 0.7;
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
    /// What hangs under a bar's buttons, frosted whatever the bar stands on.
    Notices,
    Foot,
}

/// What is drawn over a page's picture, a shell's bar or the page's header:
/// light on a dark one and dark on a light one.
pub struct OnPicture {
    on: On,
    child: AnyElement,
}

/// What an `OnPicture` stands on.
#[derive(Clone, Copy)]
enum On {
    /// The picture under the bar of the page being drawn, where there is one.
    Bar,
    Picture(Option<bool>),
}

impl OnPicture {
    /// The bar over a page.
    pub fn bar(bar: impl IntoElement) -> Self {
        Self {
            on: On::Bar,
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
            on: On::Picture(on),
            child: child.into_any_element(),
        }
    }

    /// What stands on a page's own picture, which is `dark`, or light; with
    /// `None`, on no picture yet.
    pub(super) fn over(dark: Option<bool>, child: impl IntoElement) -> Self {
        Self {
            on: On::Picture(dark),
            child: child.into_any_element(),
        }
    }

    /// Something in the bar, or opened from it, drawn as the rest of the
    /// window is, since it has a ground of its own.
    pub(super) fn off(child: impl IntoElement) -> Self {
        Self {
            on: On::Picture(None),
            child: child.into_any_element(),
        }
    }

    fn within<R>(
        &mut self,
        window: &mut Window,
        cx: &mut App,
        draw: impl FnOnce(&mut AnyElement, &mut Window, &mut App) -> R,
    ) -> R {
        let on = match self.on {
            On::Picture(on) => on,
            On::Bar => None,
        };
        drawn_on(on, window, cx, |window, cx| {
            draw(&mut self.child, window, cx)
        })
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
                d.child(OnPicture::off(Frost {
                    edge: Edge::Notices,
                }))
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
        if let On::Bar = self.on {
            let picture = bar_on_picture(window, cx);
            self.on = On::Picture(picture.map(|picture| picture.buttons[0]));
        }
        let layout = self.within(window, cx, |child, window, cx| {
            child.request_layout(window, cx)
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
        self.within(window, cx, |child, window, cx| {
            child.prepaint(window, cx);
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
        self.within(window, cx, |child, window, cx| child.paint(window, cx));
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
/// cannot blur). A bar's comes in with the distance scrolled. With less
/// transparency asked for, opaque and unblurred while content is under it.
/// A shell's header is a `BlurHeader`, which draws it.
#[derive(IntoElement)]
pub struct Frost {
    edge: Edge,
}

impl Frost {
    /// Under a bar at the top of the pages.
    pub(super) fn bar() -> Self {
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
        let (animated, under) = match self.edge {
            Edge::Bar | Edge::Notices => {
                let page = page_mut(window, cx);
                let bar = matches!(self.edge, Edge::Bar);
                if page.head.is_some() && bar {
                    return over_masthead(window, cx).into_any_element();
                }
                if bar && !look.opaque {
                    return over_page(&look).into_any_element();
                }
                (page.bar.clone(), page.under.0)
            }
            Edge::Foot => {
                let edges = edges_mut(window, cx);
                (edges.foot.clone(), edges.under_foot)
            }
        };
        // The foot keeps the tint, which sets the transport apart from the
        // page. The ground stays for less transparency, and as the whole
        // frost where nothing blurs.
        let tinted = !SHADED || look.opaque || matches!(self.edge, Edge::Foot);
        frost(&animated, under, FROST_BLUR, tinted, &look).into_any_element()
    }
}

/// The ground of a bar over a page with no masthead (`PageEdges::ground`): a
/// blur alone where the renderer blurs, since a tint of the ground over it
/// darkens a bold wash.
fn over_page(look: &Look) -> impl IntoElement + use<> {
    let ground = look.palette.bg.hsla();
    let ground = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let part = page_mut(window, cx).ground();
            if part <= 0.0 {
                return;
            }
            window.paint_backdrop_blur(bounds, Corners::default(), FROST_BLUR * part);
            if !SHADED {
                window.paint_quad(fill(bounds, ground.opacity(FROST_TINT * part)));
            }
        },
    );
    div()
        .absolute()
        .inset_0()
        .debug_selector(|| "bar-ground".into())
        .child(ground.absolute().size_full())
}

/// The ground of a bar over a masthead: its picture's shade, out past the
/// bar's foot, and in place of that, as the bar covers it, a blur under the
/// page's own ground.
fn over_masthead(window: &mut Window, cx: &mut App) -> impl IntoElement + use<> {
    let ground = |on, window: &mut Window, cx: &mut App| {
        drawn_on(on, window, cx, |window, cx| {
            Look::of(window, cx).palette.bg.hsla()
        })
    };
    let own = ground(None, window, cx);
    let grounds = [false, true].map(|dark| ground(Some(dark), window, cx));
    let shade = page_mut(window, cx).shade.clone();
    let quad = SHADED.then(|| {
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom(-SHADE_PAST)
            .child(
                AnimatedQuad::new(&BAR_SHADE, &shade)
                    .decorative()
                    .absolute()
                    .inset_0(),
            )
    });
    let covering = canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let covered = page_mut(window, cx).covered;
            if covered > 0.0 {
                window.paint_backdrop_blur(bounds, Corners::default(), FROST_BLUR * covered);
                window.paint_quad(fill(bounds, own.opacity(COVERED_TINT * covered)));
            }
            for (track, ground) in grounds.into_iter().enumerate() {
                let ground = ground.opacity(SHADE * (1.0 - covered));
                if SHADED {
                    shade.set_color(track * 4, ground);
                } else if shade.track(track).to > 0.0 {
                    let mut past = bounds;
                    past.size.height += SHADE_PAST;
                    let gradient = linear_gradient(
                        180.,
                        linear_color_stop(ground, 0.3),
                        linear_color_stop(ground.opacity(0.), 1.),
                    );
                    window.paint_quad(fill(past, gradient));
                }
            }
        },
    );
    div()
        .absolute()
        .inset_0()
        .child(covering.absolute().size_full())
        .children(quad)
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
    use gpui::{AppContext as _, Context, Render, TestAppContext, VisualTestContext};
    use std::cell::RefCell;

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
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let sees = |name| Sees(name, self.0.clone());
            div()
                .child(OnPicture::bar(
                    super::super::Toolbar::new()
                        .leading(sees("leading"))
                        .leading(OnPicture::off(sees("menu")))
                        .trailing(sees("trailing")),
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

    /// Pages by name, each with a scroll that runs under the foot but for
    /// "empty", and "b" with a picture under the bar.
    struct Pages {
        front: &'static str,
        under: Option<&'static str>,
        seen: Seen,
        scroll: Rc<()>,
    }

    impl Pages {
        fn page(&self, name: &'static str) -> impl IntoElement + use<> {
            let bar = OnPicture::bar(Sees(name, self.seen.clone()));
            let scroll = self.scroll.clone();
            div()
                .child(canvas(
                    move |_, window, cx| {
                        if name == "b" {
                            let picture = Some(stood([true; 2]));
                            masthead_under_bar(picture, 0.25, window, cx);
                        }
                        if name != "empty" {
                            let reach = Reach {
                                scrolled: Pixels::ZERO,
                                under_foot: true,
                                headed: Headed::No,
                            };
                            report_reach(&scroll, reach, window, cx);
                        }
                    },
                    |_, _, _, _| {},
                ))
                .child(bar)
        }
    }

    impl Render for Pages {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            page_shown(self.front, window, cx);
            let under = self
                .under
                .map(|name| PageBehind::new(name, self.page(name)));
            div().children(under).child(self.page(self.front))
        }
    }

    /// The frame a page is shown in, and the one `page_shown` asks for after
    /// it: a frame nothing asked for is not delivered.
    fn settle(cx: &mut VisualTestContext) {
        cx.run_until_parked_with_frame();
        cx.run_until_parked_with_frame();
    }

    #[gpui::test]
    fn each_page_keeps_its_own_bar_and_all_share_the_foot(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let seen = Seen::default();
        let (pages, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            Pages {
                front: "b",
                under: None,
                seen: seen.clone(),
                scroll: Rc::default(),
            }
        });
        // Whether each page's bar is drawn as on a dark picture, as it was
        // first drawn and last.
        let mut show = |front, under| {
            seen.borrow_mut().clear();
            pages.update(cx, |pages, cx| {
                (pages.front, pages.under) = (front, under);
                cx.notify();
            });
            settle(cx);
            let foot = cx.update(|window, cx| {
                let edges = edges_mut(window, cx);
                assert!(edges.behind.is_none() && edges.pages.len() <= 2);
                (edges.under_foot, edges.foot.track(0).to)
            });
            let seen = seen.borrow();
            let of = |name| {
                let mut told = seen.iter().filter(|(n, _)| *n == name).map(|(_, on)| *on);
                let first = told.next();
                first.zip(told.next_back().or(first))
            };
            (of("a"), of("b"), foot)
        };
        let foot = (true, 1.0);
        assert_eq!(show("b", None), (None, Some((true, true)), foot));
        // Another pushed over it: its own bar is as the window is, and the
        // one it leaves stays as it was. The foot stays as it is.
        let pushed = (Some((false, false)), Some((true, true)), foot);
        assert_eq!(show("a", Some("b")), pushed);
        assert_eq!(show("a", None), (Some((false, false)), None, foot));
        // A swipe back uncovers it, and nothing changes as it lands.
        assert_eq!(show("a", Some("b")), pushed);
        assert_eq!(show("b", None), (None, Some((true, true)), foot));
        // A page with no scroll has nothing under either.
        assert_eq!(show("empty", None), (None, None, (false, 0.0)));
    }

    // The window's root draws the status bar's text before the shell names the
    // page: it is told of another by a second frame.
    #[gpui::test]
    fn a_page_come_to_the_front_draws_the_window_again(cx: &mut TestAppContext) {
        struct Above(gpui::Entity<Pages>, Rc<RefCell<Vec<Option<bool>>>>);
        impl Render for Above {
            fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let on = bar_on_picture(window, cx).map(|picture| picture.buttons[0]);
                self.1.borrow_mut().push(on);
                div().child(self.0.clone())
            }
        }
        cx.update(crate::theme::init);
        let told = Rc::<RefCell<Vec<_>>>::default();
        let (above, ref mut cx) = cx.add_window_view(|_, cx| {
            let pages = cx.new(|_| Pages {
                front: "b",
                under: None,
                seen: Seen::default(),
                scroll: Rc::default(),
            });
            Above(pages, told.clone())
        });
        let mut show = |front, under| {
            above.update(cx, |above, cx| {
                above.0.update(cx, |pages, cx| {
                    (pages.front, pages.under) = (front, under);
                    cx.notify();
                });
            });
            settle(cx);
            told.borrow().last().copied().flatten()
        };
        assert_eq!(show("b", None), Some(true));
        assert_eq!(show("a", Some("b")), None);
        assert_eq!(show("b", None), Some(true));
    }

    #[gpui::test]
    fn each_end_of_the_bar_suits_the_picture_behind_it(cx: &mut TestAppContext) {
        cx.update(crate::theme::init);
        let seen = Seen::default();
        let (_, ref mut cx) = cx.add_window_view(|window, cx| {
            crate::theme::pin_appearance(Some(false), window, cx);
            page_mut(window, cx).head = Some(Some(stood([true, false])));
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
            page_mut(window, cx).head = Some(Some(stood([true, true])));
            window.refresh();
        });
        cx.run_until_parked_with_frame();
        assert!(told("trailing"));
        assert!(!told("behind"));
    }
}
