//! Motion a finger drives, on the composition layer: what it moves is drawn
//! once into a layer, each gesture event writes the layer's offset as a held
//! track, and the release hands the GPU the rest of the way as a segment. No
//! frame is drawn while the finger moves or the motion settles; the owner
//! draws again only when the layout changes, as the layer is mounted or let
//! go.
//!
//! - `Follow`: a layer offset by a finger and released to a target at the
//!   finger's speed (Now Playing pulled down, a queue row swiped).
//! - `Speed`: how fast a finger moves, read from its steps, for the release.
//! - `SwipeAction`: a row slid toward the leading edge over an action that
//!   fills the room it leaves, both moved by one `Follow`.
//! - `Elastic`: a page's ends giving under a finger's pan or a trackpad's
//!   scroll and bouncing a fling; with a `Refresh`, its top pulled past a
//!   threshold and let go asks its owner to refresh.
//! - `Push`: a navigation stack's page sliding over the one under it, which
//!   shows a third of its way behind and dimmed, by one progress track (a
//!   page pushed, swiped back, or sent back by the bar's button).
//!
//! Every release carries on at the speed the finger let go at, landing at
//! rest or leaving at its pace (`Follow::release`, `Follow::fling`,
//! `Push::release`, the rubber band's spring), never starting again from
//! rest.
//!
//! Under Reduce Motion a finger is still followed, and a release lands at
//! once: the settle returns no wait. Low Power Mode changes neither.

use std::time::Duration;

use gpui::prelude::*;
use gpui::*;

use super::layer::{AnimatedLayer, LAYER, standing};
use super::physics::{Spring, rubber_band as rubber, rubber_band_travel as unrubber};
use super::{Animated, AnimatedQuad, Ease, SHADED, ShaderProgram};
use crate::theme::Motion;

/// How long after a finger's step what it moves is still presented at every
/// refresh. A write alone is shown by the window's next present, which a
/// paced drift on the same screen (the wash) holds to its own slower rate;
/// a finger's steps come closer together than this, so a drag keeps the
/// display's rate, and one held still goes back to the drift's.
const FOLLOWED: Duration = Duration::from_millis(100);

/// Whether a settle moves, rather than landing at once. Low Power Mode does
/// not still it, unlike motion for its own sake (`KoanTheme::motion_allowed`):
/// a page let go carries on from the finger, as iOS's own does.
fn moves(cx: &App) -> bool {
    SHADED && !cx.reduce_motion()
}

/// `child` as the layer a finger's tracks move, by `program`. Whether a
/// release settles is said once, as it starts (`moves`): a layer that took
/// its motion for decoration would land it in Low Power Mode.
fn moved(
    animated: &Animated,
    child: impl IntoElement,
    program: &'static ShaderProgram,
) -> AnimatedLayer {
    AnimatedLayer::new(animated, child)
        .program(program)
        .informative()
}

/// How long a settle started now takes: `Motion::SETTLE`, or nothing where
/// it lands at once. The owner lets the layer go after it.
pub fn settle_length(cx: &App) -> Duration {
    if moves(cx) {
        Motion::SETTLE
    } else {
        Duration::ZERO
    }
}

/// A layer offset by a finger: tracks 1 and 2 of a standing `LAYER`, in
/// device pixels. Clones share it.
#[derive(Clone)]
pub struct Follow(Animated);

impl Default for Follow {
    fn default() -> Self {
        Self::new()
    }
}

impl Follow {
    /// A layer standing in place.
    pub fn new() -> Self {
        let animated = Animated::new();
        standing(&animated);
        Self(animated)
    }

    /// The offset standing at `by`, as a gesture event reports it.
    pub fn follow(&self, by: Point<Pixels>, window: &Window) {
        let scale = window.scale_factor();
        self.0.hold(1, f32::from(by.x) * scale);
        self.0.hold(2, f32::from(by.y) * scale);
        self.0.followed_for(FOLLOWED);
    }

    /// The offset easing from where it stands to `to`, on the quick-out over
    /// `Motion::SETTLE`; how long that takes.
    pub fn settle(&self, to: Point<Pixels>, window: &Window, cx: &App) -> Duration {
        let scale = window.scale_factor();
        let length = settle_length(cx);
        self.0
            .to(1, f32::from(to.x) * scale, length, Ease::QuickOut);
        self.0
            .to(2, f32::from(to.y) * scale, length, Ease::QuickOut);
        length
    }

    /// The offset carried from where it stands to `to` by a release moving
    /// at `velocity` (points a second, as `Speed` reads it), landing at
    /// rest: it starts at the finger's speed rather than from rest, and
    /// slows into place without passing it. How long it takes; nothing under
    /// Reduce Motion, which puts it at `to` at once.
    pub fn release(
        &self,
        to: Point<Pixels>,
        velocity: Point<f32>,
        window: &Window,
        cx: &App,
    ) -> Duration {
        self.carry(to, velocity, Carry::Lands, window, cx)
    }

    /// `release`, for a layer leaving: it goes as fast as it was thrown and
    /// ends at its average pace, never slowing as it goes off.
    pub fn fling(
        &self,
        to: Point<Pixels>,
        velocity: Point<f32>,
        window: &Window,
        cx: &App,
    ) -> Duration {
        self.carry(to, velocity, Carry::Leaves, window, cx)
    }

    fn carry(
        &self,
        to: Point<Pixels>,
        velocity: Point<f32>,
        carry: Carry,
        window: &Window,
        cx: &App,
    ) -> Duration {
        let scale = window.scale_factor();
        let from = self.at();
        let to = point(f32::from(to.x) * scale, f32::from(to.y) * scale);
        if !moves(cx) {
            self.0.hold(1, to.x);
            self.0.hold(2, to.y);
            return Duration::ZERO;
        }
        let far = (to.x - from.x).hypot(to.y - from.y) / scale;
        if far < 0.5 {
            self.0.hold(1, to.x);
            self.0.hold(2, to.y);
            return Duration::ZERO;
        }
        // The speed toward `to`.
        let toward = ((to.x - from.x) * velocity.x + (to.y - from.y) * velocity.y) / (far * scale);
        let (length, ease) = carry.curve(far, toward);
        self.0.to(1, to.x, length, ease);
        self.0.to(2, to.y, length, ease);
        length
    }

    /// Where the offset stands now, in device pixels.
    pub fn at(&self) -> Point<f32> {
        let now = Animated::now();
        point(self.0.at(1, now), self.0.at(2, now))
    }

    /// `child` drawn as the layer the offset moves; composed at rest too,
    /// since a finger holds it still away from its place. Mounted only while
    /// a finger or a settle moves it.
    pub fn layer(&self, child: impl IntoElement) -> AnimatedLayer {
        moved(&self.0, child, &LAYER)
    }

    /// The uniforms the layer reads, for an element that draws it.
    pub fn animated(&self) -> &Animated {
        &self.0
    }
}

/// How a release carries on from the finger: landing at rest in place, or
/// leaving at its pace.
#[derive(Clone, Copy)]
enum Carry {
    Lands,
    Leaves,
}

impl Carry {
    /// The least speed a release goes at, in points a second, so that one
    /// that has all but stopped still goes briskly.
    fn least(self) -> f32 {
        match self {
            Carry::Lands => 900.0,
            // A slow pull let go past where it closes still goes briskly:
            // most of a screen in about a third of a second, and a queue
            // row swiped away in the least time.
            Carry::Leaves => 2400.0,
        }
    }

    /// How long a release `far` points from where it goes takes, moving
    /// `toward` it at so many points a second, and its curve. The curve's x
    /// controls stand at thirds, so progress runs linear in time and its
    /// slopes are speeds over the average: it starts at the finger's speed,
    /// and ends at rest (landing, averaging half the speed, as a steady
    /// brake would) or at the average (leaving).
    fn curve(self, far: f32, toward: f32) -> (Duration, Ease) {
        let pace = match self {
            Carry::Lands => 2.0,
            Carry::Leaves => 1.0,
        };
        let length = (pace * far / toward.max(self.least())).clamp(0.12, 0.45);
        let start = (toward.max(0.0) * length / far).min(3.0);
        let end = match self {
            Carry::Lands => 1.0,
            Carry::Leaves => 2.0 / 3.0,
        };
        (
            Duration::from_secs_f32(length),
            Ease::Bezier(1.0 / 3.0, start / 3.0, 2.0 / 3.0, end),
        )
    }
}

/// How fast a finger moves along one axis, from the steps it reports: what
/// its release carries into the motion it starts. Read as iOS reads a
/// release, from the last four places the finger was: the older moves count
/// most, since a finger slows as it lifts and the platform throws at the
/// speed it had before that. A finger that stood still before lifting threw
/// nothing.
#[derive(Clone, Copy)]
pub struct Speed {
    /// When and where the finger was, oldest first; `len` of them hold.
    samples: [(std::time::Instant, f32); 4],
    len: usize,
}

impl Default for Speed {
    fn default() -> Self {
        Self::new()
    }
}

impl Speed {
    /// How long a finger may stand still before lifting and still throw.
    const STILL: Duration = Duration::from_millis(40);

    /// What each move between neighbouring samples counts for, oldest
    /// first (Flutter's fit of iOS's scroll view).
    const WEIGHTS: [f32; 3] = [0.6, 0.35, 0.05];

    /// The least speed, in points a second, at which a release is a flick:
    /// a swipe let go this fast does what it was going to, however short.
    pub const FLICK: f32 = 700.0;

    /// A finger landing: no speed yet.
    pub fn new() -> Self {
        let now = std::time::Instant::now();
        Self {
            samples: [(now, 0.0); 4],
            len: 1,
        }
    }

    /// A step of `delta` (points, or any unit the speed is read in) now.
    /// A step that moves nothing, as a lift usually is, changes nothing.
    pub fn step(&mut self, delta: f32) {
        self.step_at(delta, std::time::Instant::now());
    }

    fn step_at(&mut self, delta: f32, now: std::time::Instant) {
        if delta == 0.0 {
            return;
        }
        let (last, at) = self.samples[self.len - 1];
        // Steps delivered together are one place.
        if now.saturating_duration_since(last) < Duration::from_millis(1) {
            self.samples[self.len - 1].1 = at + delta;
            return;
        }
        // A step long after the last starts afresh: the finger stood still
        // in between, and a move across the pause would read a flick after
        // it as slow. The step is taken as a frame's move.
        if now.saturating_duration_since(last) > Self::STILL {
            self.samples[0] = (now - Duration::from_millis(8), at);
            self.samples[1] = (now, at + delta);
            self.len = 2;
            return;
        }
        if self.len == self.samples.len() {
            self.samples.rotate_left(1);
        } else {
            self.len += 1;
        }
        self.samples[self.len - 1] = (now, at + delta);
    }

    /// The speed, in its unit a second; none once the finger has stood
    /// still for a moment.
    pub fn get(&self) -> f32 {
        self.get_at(std::time::Instant::now())
    }

    fn get_at(&self, now: std::time::Instant) -> f32 {
        let samples = &self.samples[..self.len];
        let (newest, _) = samples[samples.len() - 1];
        if samples.len() < 2 || now.saturating_duration_since(newest) > Self::STILL {
            return 0.0;
        }
        // The weights of the newest moves, renormalised while there are
        // fewer than three, so that a short flick is not read as slow.
        let pairs = samples.windows(2);
        let weights = &Self::WEIGHTS[Self::WEIGHTS.len() - pairs.len()..];
        let total: f32 = weights.iter().sum();
        pairs
            .zip(weights)
            .map(|(pair, weight)| {
                let ((t0, x0), (t1, x1)) = (pair[0], pair[1]);
                let dt = t1.duration_since(t0).as_secs_f32();
                weight * (x1 - x0) / dt
            })
            .sum::<f32>()
            / total
    }
}

/// A bounce off a list's end: how hard it is drawn back, critically damped.
const BOUNCE_STIFFNESS: f32 = 140.0;
/// A pan let go past a list's end: firmer than a bounce, it has less to do.
const RETURN_STIFFNESS: f32 = 190.0;

fn damped(stiffness: f32) -> f32 {
    2.0 * stiffness.sqrt()
}

/// How far a page shows pulled from its top, in points, before letting go
/// refreshes it.
const PULL: f32 = 72.0;
/// Where a page refreshing stands while its owner is busy, in points: the
/// room the spinner takes.
const HELD: f32 = 52.0;
/// The ring and the spinner in the gap, in points.
const MARK: f32 = 22.0;
/// How long a page asked to refresh waits for its owner to say it is busy
/// before it closes.
const ASKED: Duration = Duration::from_secs(1);

/// What a page's top, pulled past a threshold and let go, asks of its
/// owner, given to `Elastic::refresh` each time the owner draws.
#[derive(Clone)]
pub struct Refresh {
    /// Where the gap the page leaves begins, from the page's top: the room
    /// a bar drawn over the page takes.
    pub top: Pixels,
    /// The owner is refreshing: the gap shows a spinner, and a page let go
    /// past the threshold stays open until this ends.
    pub busy: bool,
    /// The ring's and the spinner's colour.
    pub color: Hsla,
    /// Starts the refresh. Not called while `busy`.
    pub start: RefreshStart,
}

/// What starts a `Refresh`.
pub type RefreshStart = std::rc::Rc<dyn Fn(&mut Window, &mut App)>;

/// A page let go past the threshold, held open.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// Asked, the ask counted so that only its own timer expires it: closes
    /// if its owner has not said it is busy within `ASKED`.
    Asked(u32),
    /// Asked `ASKED` ago, and the owner has not said it is busy.
    Expired,
    Busy,
}

thread_local! {
    /// How the lists under the pointer stood as the scroll being dispatched
    /// arrived, as the `Scrollbar`s over them read it: a trackpad's scroll
    /// reaches the page however much of it the lists took.
    static ENDS: std::cell::Cell<Option<Ends>> = const { std::cell::Cell::new(None) };
}

#[derive(Clone, Copy)]
struct Ends {
    /// Every list stood at its top.
    top: bool,
    /// Every list stood at its foot.
    foot: bool,
    /// Some list has more than it shows. One that fits has nothing past its
    /// foot, and pulled up would pass under a bar that is clear, as nothing
    /// was scrolled under it.
    scrolls: bool,
}

/// A list under the pointer stood `offset` down, of up to `max`, as the
/// scroll being dispatched arrived. A `Scrollbar` says so as the scroll is
/// captured, before any list takes it.
pub(crate) fn scroll_ends(offset: Pixels, max: Pixels) {
    const SLACK: Pixels = px(0.5);
    ENDS.with(|ends| {
        let others = ends.get();
        ends.set(Some(Ends {
            top: others.is_none_or(|ends| ends.top) && offset <= SLACK,
            foot: others.is_none_or(|ends| ends.foot) && offset >= max - SLACK,
            scrolls: others.is_some_and(|ends| ends.scrolls) || max > SLACK,
        }));
    });
}

#[cfg(test)]
thread_local! {
    /// The time a test's gesture arrives at.
    static ARRIVES: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// When a scroll step arrived. A step says nothing of its own time, and the
/// speed is read from these, so a test's gesture carries its own rather than
/// be thrown harder by a busy machine.
fn arrived() -> std::time::Instant {
    #[cfg(test)]
    if let Some(at) = ARRIVES.with(|at| at.get()) {
        return at;
    }
    std::time::Instant::now()
}

#[derive(Default)]
struct ElasticState {
    /// Finger travel past the end, in points; zero while none.
    pulled: f32,
    finger: bool,
    /// The layer is mounted: pulled, or settling back.
    layered: bool,
    /// When the settle under way lands; a fling's remaining steps are not
    /// bounced off the end again before it has.
    settling: Option<std::time::Instant>,
    /// The last scroll step's time, and the speed it moved at in points per
    /// second: a fling's, as it reaches the end.
    last: Option<std::time::Instant>,
    speed: f32,
    /// The step before this one came long enough ago that the finger had
    /// stood still: a release then throws nothing.
    still: bool,
    /// What the finger has moved the page by since it last stood at its top.
    travelled: f32,
    /// This gesture has had its give: what is left of its fling only runs
    /// out against the end. Until the fling's last step or the next touch.
    spent: bool,
    /// A trackpad's fingers have lifted: what follows is its momentum,
    /// which may bounce. Until they land again.
    lifted: bool,
    refresh: Option<Refresh>,
    held: Option<Held>,
    asks: u32,
    /// Held open and still: the page is laid out `HELD` down rather than
    /// moved there by its layer, so it takes the pointer where it shows.
    placed: bool,
    /// The owner's page the refresh was last given for.
    page: u64,
    #[cfg(test)]
    bounces: u32,
}

/// A page whose ends give, as a UIKit scroll view's: a vertical pan the page
/// has no more of to show pulls the page off its place, less the further it
/// goes, and a fling that reaches an end bounces. The whole page is the
/// layer the GPU moves, so a list of any kind has it without knowing, and
/// nothing is drawn while it moves. One per stage; the page goes in through
/// `wrap`.
///
/// A finger on a touchscreen and a trackpad's scroll (AppKit's phases, with
/// precise deltas) give it; a mouse wheel does not. A list's scroll reaches
/// the page whether or not the list took it, so on a trackpad the
/// `Scrollbar` over the list says whether the list stood at an end. A page
/// that fits, or has no `Scrollbar`, gives at its top alone there.
///
/// Given a `Refresh`, the top pulled past `PULL` and let go starts it, and
/// the page stays open by `HELD` with a spinner until the owner says it is
/// no longer busy. The gap shows a ring filling as the pull nears the
/// threshold, drawn on the GPU from the page's offset.
#[derive(Clone)]
pub struct Elastic {
    follow: Follow,
    state: std::rc::Rc<std::cell::RefCell<ElasticState>>,
}

impl Default for Elastic {
    fn default() -> Self {
        Self::new()
    }
}

impl Elastic {
    /// A page's edges at rest, with no refresh.
    pub fn new() -> Self {
        Self {
            follow: Follow::new(),
            state: Default::default(),
        }
    }

    /// `page`, its ends giving.
    pub fn wrap(&self, page: impl IntoElement, window: &mut Window, _: &mut App) -> AnyElement {
        let (layered, placed, held, refresh) = {
            let state = self.state.borrow();
            (
                state.layered,
                state.placed,
                state.held.is_some(),
                state.refresh.clone(),
            )
        };
        let view = window.current_view();
        let gap = refresh
            .filter(|_| layered || placed)
            .map(|refresh| self.gap(refresh, held, window));
        let page = page.into_any_element();
        let page = if layered {
            self.follow.layer(page).into_any_element()
        } else if placed {
            div()
                .size_full()
                .pt(px(HELD))
                .child(page)
                .into_any_element()
        } else {
            page
        };
        let this = self.clone();
        // Before the page: of the listeners under a finger this one hears a
        // step first as it is captured, and last as it bubbles, so only what
        // no list under it could use reaches its give.
        div()
            .relative()
            .size_full()
            .child(
                canvas(
                    |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
                    move |bounds, hitbox, window, _| {
                        let this = this.clone();
                        let dimension = f32::from(bounds.size.height);
                        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                            let gives = match event.source {
                                ScrollSource::Touch => true,
                                ScrollSource::Pointer => event.delta.precise(),
                            };
                            if gives && hitbox.should_handle_scroll(window) {
                                this.heard(event, phase, dimension, view, window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .top_0()
                .left_0()
                .size_full(),
            )
            .children(gap)
            .child(page)
            .into_any_element()
    }

    /// What the gap over a page pulled from its top shows: the spinner while
    /// it is held open and the owner is busy, else the ring filling toward
    /// the threshold, drawn only where the page has uncovered it.
    fn gap(&self, refresh: Refresh, held: bool, window: &Window) -> AnyElement {
        let room = div()
            .absolute()
            .top(refresh.top)
            .left_0()
            .w_full()
            .h(px(HELD));
        if refresh.busy && held {
            return room
                .flex()
                .items_center()
                .justify_center()
                .child(super::Spinner::new(px(MARK)).color(refresh.color))
                .into_any_element();
        }
        if !SHADED {
            return room.into_any_element();
        }
        let scale = window.scale_factor();
        let animated = self.follow.animated();
        animated.set(0, PULL * scale);
        animated.set(1, MARK * scale);
        animated.set_color(8, refresh.color);
        room.child(AnimatedQuad::new(&PULL_RING, animated).size_full())
            .into_any_element()
    }

    /// What the top of `page` (the owner's key for the page showing)
    /// refreshes, or nothing: given each time the owner draws, with whether
    /// it is busy. A page held open closes once its owner has been busy and
    /// is no longer, or was never busy within `ASKED` of being asked, or no
    /// longer refreshes; another page showing drops it at once.
    pub fn refresh(&self, page: u64, refresh: Option<Refresh>, window: &Window, cx: &mut App) {
        let mut state = self.state.borrow_mut();
        let busy = refresh.as_ref().is_some_and(|r| r.busy);
        let open = refresh.is_some();
        state.refresh = refresh;
        if std::mem::replace(&mut state.page, page) != page && state.held.is_some() {
            state.held = None;
            state.placed = false;
            if !state.finger {
                state.pulled = 0.0;
                state.settling = None;
                state.layered = false;
                self.follow.animated().hold(2, 0.0);
            }
            return;
        }
        let Some(held) = state.held else { return };
        let done = match held {
            _ if !open => true,
            Held::Asked(_) | Held::Expired if busy => {
                state.held = Some(Held::Busy);
                false
            }
            Held::Asked(_) => false,
            Held::Expired => true,
            Held::Busy => !busy,
        };
        if !done {
            return;
        }
        state.held = None;
        if state.finger || state.pulled == 0.0 {
            return;
        }
        state.pulled = 0.0;
        if std::mem::take(&mut state.placed) {
            self.follow.follow(point(Pixels::ZERO, px(HELD)), window);
        }
        drop(state);
        let length = self.back(0.0, 0.0, window, cx);
        self.land(length, window.current_view(), cx);
    }

    /// The page springing back to stand `to` points down, from a release
    /// moving at `thrown` points a second; how long that takes.
    fn back(&self, to: f32, thrown: f32, window: &Window, cx: &App) -> Duration {
        if moves(cx) {
            self.follow.animated().throw(
                2,
                to * window.scale_factor(),
                thrown * window.scale_factor(),
                RETURN_STIFFNESS,
                damped(RETURN_STIFFNESS),
            )
        } else {
            self.follow.follow(point(Pixels::ZERO, px(to)), window);
            Duration::ZERO
        }
    }

    /// Swaps what the finger has moved the page by for `travelled`: the
    /// page showing has changed, and this was the last one's.
    pub fn swap_travelled(&self, travelled: f32) -> f32 {
        std::mem::replace(&mut self.state.borrow_mut().travelled, travelled)
    }

    /// Whether the page has been scrolled since it last stood at its top: a
    /// rewind has somewhere to come from.
    pub fn scrolled(&self) -> bool {
        self.state.borrow().travelled.abs() > 1.0
    }

    /// Back at its top by a jump: the page comes the last part of the way as
    /// a scroll arriving there would, on the GPU. `over` is how far, in
    /// points. Nothing happens if it had not been scrolled.
    pub fn rewound(&self, over: Pixels, view: EntityId, window: &Window, cx: &mut App) {
        let scrolled = {
            let mut state = self.state.borrow_mut();
            std::mem::take(&mut state.travelled).abs() > 1.0
        };
        if !scrolled || !moves(cx) {
            return;
        }
        self.follow.follow(point(Pixels::ZERO, -over), window);
        let length = self.follow.settle(Point::default(), window, cx);
        self.land(length, view, cx);
    }

    fn land(&self, after: Duration, view: EntityId, cx: &mut App) {
        let at = std::time::Instant::now() + after;
        {
            let mut state = self.state.borrow_mut();
            state.settling = Some(at);
            state.layered = true;
        }
        cx.notify(view);
        let state = self.state.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(after).await;
            let landed = {
                let mut state = state.borrow_mut();
                let landed = state.settling == Some(at) && !state.finger;
                if landed && state.pulled == 0.0 {
                    state.settling = None;
                    state.layered = false;
                    true
                } else if landed && state.held.is_some() {
                    // Held open: laid out there instead, to take the
                    // pointer where it shows. The layer's offset stays, as
                    // the platform may present the layer once more before
                    // that frame is drawn.
                    state.settling = None;
                    state.layered = false;
                    state.placed = true;
                    true
                } else {
                    false
                }
            };
            if landed {
                cx.update(|cx| cx.notify(view));
            }
        })
        .detach();
    }

    fn heard(
        &self,
        event: &ScrollEvent,
        phase: DispatchPhase,
        dimension: f32,
        view: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) {
        let dy = f32::from(event.delta.pixel_delta(px(16.), window.viewport_size()).y);
        let pointer = event.source == ScrollSource::Pointer;
        if phase == DispatchPhase::Capture {
            ENDS.with(|ends| ends.set(None));
            let now = arrived();
            let mut state = self.state.borrow_mut();
            if let Some(last) = state.last.replace(now) {
                let dt = now.duration_since(last).as_secs_f32();
                state.still = dt > 0.08;
                if dt > 0.001 && dy != 0.0 {
                    state.speed = dy / dt;
                }
            }
            match event.touch_phase {
                TouchPhase::Started => {
                    state.travelled += dy;
                    state.finger = true;
                    state.spent = false;
                    state.lifted = false;
                    // A finger landing on a page held open takes it from
                    // where it is laid out.
                    if std::mem::take(&mut state.placed) {
                        state.pulled = unrubber(HELD, dimension);
                        state.layered = true;
                        self.follow.follow(point(Pixels::ZERO, px(HELD)), window);
                        drop(state);
                        cx.notify(view);
                        return;
                    }
                    // A finger landing on a bounce holds it where it stands.
                    if state.settling.take().is_some() {
                        let shown = self.follow.at().y / window.scale_factor();
                        state.pulled = unrubber(shown, dimension);
                        self.follow.follow(point(Pixels::ZERO, px(shown)), window);
                    }
                    return;
                }
                TouchPhase::Moved if state.finger && state.pulled != 0.0 => {
                    let was = rubber(state.pulled, dimension);
                    let next = state.pulled + dy;
                    // Past the place it stands at rest, the page has its
                    // ordinary pan back.
                    state.pulled = if next * state.pulled <= 0.0 {
                        0.0
                    } else {
                        next
                    };
                    let shown = rubber(state.pulled, dimension);
                    if arms(&state, was, shown) {
                        cx.perform_haptic(HapticFeedback::Light);
                    }
                    self.follow.follow(point(Pixels::ZERO, px(shown)), window);
                    cx.stop_propagation();
                    return;
                }
                TouchPhase::Ended | TouchPhase::Cancelled if state.finger => {
                    state.finger = false;
                    state.lifted = pointer;
                    if state.layered && state.settling.is_none() {
                        // Pushed back to its place, the page let the finger
                        // go on to the list, whose speed and lift it then is.
                        let home = state.pulled == 0.0;
                        if home {
                            state.travelled += dy;
                        }
                        state.spent = !home;
                        let shown = rubber(state.pulled, dimension);
                        // The finger's speed as the page moved under it,
                        // through the rubber band's give where it stands.
                        let thrown = if state.still || home {
                            0.0
                        } else {
                            let give = (rubber(state.pulled + 1.0, dimension)
                                - rubber(state.pulled - 1.0, dimension))
                                / 2.0;
                            state.speed * give
                        };
                        // Past the spring's own pace a flick back up would
                        // carry the page over its place, under a bar that is
                        // clear.
                        let thrown = if pointer && shown >= 0.0 {
                            thrown.max(-RETURN_STIFFNESS.sqrt() * shown)
                        } else {
                            thrown
                        };
                        let refresh = state.refresh.clone().filter(|_| {
                            event.touch_phase == TouchPhase::Ended
                                && (shown >= PULL || state.held.is_some() && shown > 0.0)
                        });
                        let to = if refresh.is_some() { HELD } else { 0.0 };
                        state.pulled = if to > 0.0 {
                            unrubber(to, dimension)
                        } else {
                            0.0
                        };
                        let asked = refresh.clone().filter(|r| state.held.is_none() && !r.busy);
                        let ask = state.asks.wrapping_add(1);
                        if refresh.is_some() && state.held.is_none() {
                            state.asks = ask;
                            state.held = Some(Held::Asked(ask));
                        }
                        drop(state);
                        let length = self.back(to, thrown, window, cx);
                        self.land(length, view, cx);
                        if let Some(refresh) = asked {
                            (refresh.start)(window, cx);
                            // The owner draws again then, to close the page
                            // if it never said it was busy.
                            let state = self.state.clone();
                            cx.spawn(async move |cx| {
                                cx.background_executor().timer(ASKED).await;
                                let mut state = state.borrow_mut();
                                if state.held == Some(Held::Asked(ask)) {
                                    state.held = Some(Held::Expired);
                                    drop(state);
                                    cx.update(|cx| cx.notify(view));
                                }
                            })
                            .detach();
                        }
                        if !home {
                            cx.stop_propagation();
                        }
                    } else {
                        state.travelled += dy;
                    }
                    return;
                }
                _ => {
                    state.travelled += dy;
                    if matches!(event.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
                        state.spent = false;
                    }
                    return;
                }
            }
        }
        // Bubbling: nothing under the finger could take this step. A
        // trackpad's scroll bubbles whether or not a list took it, so it
        // gives only where the list under it stood at the end it goes past.
        let stood = ENDS.with(|ends| ends.get());
        // At its top before this step, and still there: anything counted is
        // of a step that it had room for only part of.
        let topped = dy >= 0.0 && stood.is_some_and(|ends| ends.top);
        if topped {
            self.state.borrow_mut().travelled = 0.0;
        }
        let ends = stood.filter(|_| pointer);
        if ends.is_some_and(|ends| !(dy > 0.0 && ends.top || dy < 0.0 && ends.foot)) {
            return;
        }
        let mut state = self.state.borrow_mut();
        if !topped {
            state.travelled -= dy;
        }
        if pointer && dy < 0.0 && !ends.is_some_and(|ends| ends.scrolls) {
            return;
        }
        match event.touch_phase {
            TouchPhase::Moved if state.finger && dy != 0.0 => {
                let was = rubber(state.pulled, dimension);
                state.pulled += dy;
                let shown = rubber(state.pulled, dimension);
                if arms(&state, was, shown) {
                    cx.perform_haptic(HapticFeedback::Light);
                }
                let layered = std::mem::replace(&mut state.layered, true);
                self.follow.follow(point(Pixels::ZERO, px(shown)), window);
                if !layered {
                    drop(state);
                    cx.notify(view);
                }
            }
            TouchPhase::Moved
                if !state.finger
                    && (!pointer || state.lifted)
                    && dy != 0.0
                    && !state.layered
                    && !state.spent =>
            {
                if !moves(cx) {
                    return;
                }
                state.spent = true;
                #[cfg(test)]
                {
                    state.bounces += 1;
                }
                let velocity = state.speed * window.scale_factor();
                drop(state);
                let length = self.follow.animated().throw(
                    2,
                    0.0,
                    velocity,
                    BOUNCE_STIFFNESS,
                    damped(BOUNCE_STIFFNESS),
                );
                self.land(length, view, cx);
            }
            _ => {}
        }
    }
}

/// A list whose ends give within its own place, what stands around it staying
/// put: a sheet's body under its head, a picker under its filter. `child` is
/// what scrolls and `source` its scroll. One that fits does not give, as a
/// UIKit scroll view's does not.
///
/// For a list no `Elastic` page holds: inside one, both would give at once.
#[derive(IntoElement)]
pub struct Giving<S: super::ScrollSource> {
    id: ElementId,
    source: S,
    child: AnyElement,
}

impl<S: super::ScrollSource> Giving<S> {
    /// `child`, scrolled through `source`, its ends giving. It is laid out
    /// as it would be unwrapped.
    pub fn new(id: impl Into<ElementId>, source: &S, child: impl IntoElement) -> Self {
        Self {
            id: id.into(),
            source: source.clone(),
            child: child.into_any_element(),
        }
    }
}

impl<S: super::ScrollSource> RenderOnce for Giving<S> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let elastic = window
            .use_keyed_state(self.id, cx, |_, _| Elastic::new())
            .read(cx)
            .clone();
        let layered = elastic.state.borrow().layered;
        let child = if layered {
            elastic.follow.layer(self.child).into_any_element()
        } else {
            self.child
        };
        GivingList {
            elastic,
            source: self.source,
            child,
        }
    }
}

/// `Giving`'s element: its child's layout, and the listener before it, so
/// that the list under a finger hears a step first as it bubbles.
struct GivingList<S> {
    elastic: Elastic,
    source: S,
    child: AnyElement,
}

impl<S: super::ScrollSource> Element for GivingList<S> {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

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
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        self.child.prepaint(window, cx);
        hitbox
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let (elastic, source, hitbox) = (self.elastic.clone(), self.source.clone(), hitbox.clone());
        let view = window.current_view();
        let dimension = f32::from(bounds.size.height);
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            let gives = match event.source {
                ScrollSource::Touch => true,
                ScrollSource::Pointer => event.delta.precise(),
            };
            if !gives {
                return;
            }
            // A gesture begun here is followed to its end wherever the list
            // has gone since: a scroll is hit-tested where the finger landed,
            // and a list that moved or shrank from under there would never
            // hear the lift. Only as it is captured, so that what stands
            // there now keeps the steps the list has no use for.
            let held = elastic.state.borrow().finger && event.touch_phase != TouchPhase::Started;
            if !hitbox.should_handle_scroll(window) {
                if held && phase == DispatchPhase::Capture {
                    elastic.heard(event, phase, dimension, view, window, cx);
                }
                return;
            }
            let max = source.max_offset();
            if max <= px(0.5) && !held && !elastic.state.borrow().layered {
                return;
            }
            elastic.heard(event, phase, dimension, view, window, cx);
            if phase == DispatchPhase::Capture {
                scroll_ends(-source.offset().y, max);
            }
        });
        self.child.paint(window, cx);
    }
}

/// Whether a pull from `was` to `shown` (as drawn) crosses the threshold
/// where letting go refreshes: felt then, as UIKit's refresh control
/// answers.
fn arms(state: &ElasticState, was: f32, shown: f32) -> bool {
    state.refresh.as_ref().is_some_and(|r| !r.busy)
        && state.held.is_none()
        && was < PULL
        && shown >= PULL
}

/// The ring in the gap over a page pulled from its top: it rides in the
/// middle of the gap and fills from twelve o'clock as the pull nears the
/// threshold. Track 2 is the page's offset in device pixels, `u[0]` the
/// threshold and `u[1]` the ring's side, both in device pixels, `u[8..12]`
/// the colour. What the page covers is not drawn.
pub static PULL_RING: ShaderProgram = ShaderProgram {
    name: "koan-pull-ring",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float offset = koan_track(u, 2, time);
    if (position.y > offset) {
        return float4(0.0);
    }
    float share = clamp(offset / max(u[0], 1.0), 0.0, 1.0);
    float side = u[1];
    float stroke = side * 0.125;
    float2 d = position - float2(size.x * 0.5, min(offset, size.y) * 0.5);
    float radius = (side - stroke) * 0.5;
    float edge = clamp(stroke * 0.5 - abs(length(d) - radius) + 0.5, 0.0, 1.0);
    if (edge <= 0.0) {
        return float4(0.0);
    }
    float a = atan2(d.x, -d.y) / 6.28318530718;
    if (a < 0.0) {
        a += 1.0;
    }
    float shown = clamp((share - a) * side * 3.14159265, 0.0, 1.0);
    float strength = share >= 1.0 ? 1.0 : 0.3 + 0.4 * share;
    return float4(u[8], u[9], u[10], u[11] * edge * shown * strength);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let offset = koan_track(u, 2u, time);
    if (position.y > offset) {
        return vec4<f32>(0.0);
    }
    let share = clamp(offset / max(u[0].x, 1.0), 0.0, 1.0);
    let side = u[0].y;
    let stroke = side * 0.125;
    let d = position - vec2<f32>(size.x * 0.5, min(offset, size.y) * 0.5);
    let radius = (side - stroke) * 0.5;
    let edge = clamp(stroke * 0.5 - abs(length(d) - radius) + 0.5, 0.0, 1.0);
    if (edge <= 0.0) {
        return vec4<f32>(0.0);
    }
    var a = atan2(d.x, -d.y) / 6.28318530718;
    if (a < 0.0) {
        a += 1.0;
    }
    let shown = clamp((share - a) * side * 3.14159265, 0.0, 1.0);
    var strength = 0.3 + 0.4 * share;
    if (share >= 1.0) {
        strength = 1.0;
    }
    return vec4<f32>(u[2].xyz, u[2].w * edge * shown * strength);
}
"#,
    prepare: None,
};

/// What fills the room a row slid toward the leading edge leaves: drawn
/// whole under the row and shown only on the strip the row uncovers, moved
/// so that its middle stays in the middle of that strip. Track 1 is the
/// row's offset in device pixels, zero or less.
pub static SWIPE_ACTION: ShaderProgram = ShaderProgram {
    name: "koan-swipe-action",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float dx = koan_track(u, 1, time);
    float edge = size.x + dx;
    if (position.x < edge) {
        return float4(0.0);
    }
    float2 uv = (position - float2(edge * 0.5, 0.0)) / size;
    if (any(uv < 0.0) || any(uv > 1.0)) {
        return float4(0.0);
    }
    float4 c = koan_sample(image, tile, uv);
    float3 rgb = c.a > 0.0 ? c.rgb / c.a : float3(0.0);
    return float4(rgb, c.a);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let dx = koan_track(u, 1u, time);
    let edge = size.x + dx;
    if (position.x < edge) {
        return vec4<f32>(0.0);
    }
    let uv = (position - vec2<f32>(edge * 0.5, 0.0)) / size;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0);
    }
    let c = koan_sample(tile, uv);
    var rgb = vec3<f32>(0.0);
    if (c.a > 0.0) {
        rgb = c.rgb / c.a;
    }
    return vec4<f32>(rgb, c.a);
}
"#,
    prepare: None,
};

/// A row a finger slides toward the leading edge, over `action`, which is
/// laid out over the row's whole place (absolute, inset to it) and shows on
/// the strip the row uncovers. Both move by `follow`'s horizontal offset.
#[derive(IntoElement)]
pub struct SwipeAction {
    follow: Follow,
    row: AnyElement,
    action: AnyElement,
}

impl SwipeAction {
    /// `row` over `action`, both moved by `follow`.
    pub fn new(follow: &Follow, row: impl IntoElement, action: impl IntoElement) -> Self {
        Self {
            follow: follow.clone(),
            row: row.into_any_element(),
            action: action.into_any_element(),
        }
    }
}

impl RenderOnce for SwipeAction {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        div()
            .relative()
            .child(moved(&self.follow.0, self.action, &SWIPE_ACTION))
            .child(self.follow.layer(self.row))
    }
}

/// The page in front: drawn over the stage, moved toward the trailing edge
/// by track 0, the push's progress (0 in place, 1 gone).
pub static PUSH_FRONT: ShaderProgram = ShaderProgram {
    name: "koan-push-front",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float progress = koan_track(u, 0, time);
    float2 uv = (position - float2(size.x * progress, 0.0)) / size;
    if (any(uv < 0.0) || any(uv > 1.0)) {
        return float4(0.0);
    }
    float4 c = koan_sample(image, tile, uv);
    float3 rgb = c.a > 0.0 ? c.rgb / c.a : float3(0.0);
    return float4(rgb, c.a);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let progress = koan_track(u, 0u, time);
    let uv = (position - vec2<f32>(size.x * progress, 0.0)) / size;
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0))) {
        return vec4<f32>(0.0);
    }
    let c = koan_sample(tile, uv);
    var rgb = vec3<f32>(0.0);
    if (c.a > 0.0) {
        rgb = c.rgb / c.a;
    }
    return vec4<f32>(rgb, c.a);
}
"#,
    prepare: None,
};

/// The page under: shown on the strip the page in front uncovers alone, a
/// third of its way behind, under a veil (uniforms 0 to 3, its colour at
/// rest) that fades as the page in front goes when uniform 4 is set.
pub static PUSH_UNDER: ShaderProgram = ShaderProgram {
    name: "koan-push-under",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float progress = koan_track(u, 0, time);
    if (position.x > size.x * progress) {
        return float4(0.0);
    }
    float2 uv = (position + float2(size.x * 0.3 * (1.0 - progress), 0.0)) / size;
    float4 c = float4(0.0);
    if (all(uv >= 0.0) && all(uv <= 1.0)) {
        c = koan_sample(image, tile, uv);
    }
    float veil = u[3] * (u[4] > 0.5 ? 1.0 - progress : 1.0);
    // The veil over the page, both premultiplied.
    float3 rgb = float3(u[0], u[1], u[2]) * veil + c.rgb * (1.0 - veil);
    float a = veil + c.a * (1.0 - veil);
    return float4(a > 0.0 ? rgb / a : float3(0.0), a);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let progress = koan_track(u, 0u, time);
    if (position.x > size.x * progress) {
        return vec4<f32>(0.0);
    }
    let uv = (position + vec2<f32>(size.x * 0.3 * (1.0 - progress), 0.0)) / size;
    var c = vec4<f32>(0.0);
    if (all(uv >= vec2<f32>(0.0)) && all(uv <= vec2<f32>(1.0))) {
        c = koan_sample(tile, uv);
    }
    var veil = u[0].w;
    if (u[1].x > 0.5) {
        veil = veil * (1.0 - progress);
    }
    let rgb = u[0].xyz * veil + c.rgb * (1.0 - veil);
    let a = veil + c.a * (1.0 - veil);
    var straight = vec3<f32>(0.0);
    if (a > 0.0) {
        straight = rgb / a;
    }
    return vec4<f32>(straight, a);
}
"#,
    prepare: None,
};

/// A navigation stack's push: one progress track both pages read, 0 with
/// the page in front in place and 1 with it gone past the trailing edge.
/// Clones share it.
#[derive(Clone)]
pub struct Push(Animated);

impl Default for Push {
    fn default() -> Self {
        Self::new()
    }
}

impl Push {
    /// A push at rest, the page in front in place.
    pub fn new() -> Self {
        let animated = Animated::new();
        animated.hold(0, 0.0);
        Self(animated)
    }

    /// Whether a push moves at all: where it would land at once, its owner
    /// goes straight to where it ends.
    pub fn moves(cx: &App) -> bool {
        moves(cx)
    }

    /// The progress standing where a finger has it.
    pub fn follow(&self, progress: f32) {
        self.0.hold(0, progress);
        self.0.followed_for(FOLLOWED);
    }

    /// The progress carried from where it stands to `to` from rest; how long
    /// that takes.
    pub fn settle(&self, to: f32, cx: &App) -> Duration {
        self.release(to, 0.0, cx)
    }

    /// The progress carried from where it stands to `to` by a release moving
    /// at `velocity` (progress a second), on the navigation stack's spring
    /// (`Spring::PUSH`): it starts at the finger's speed and slows into
    /// place in about half a second, never passing it. How long it takes;
    /// nothing under Reduce Motion, which puts it at `to` at once.
    pub fn release(&self, to: f32, velocity: f32, cx: &App) -> Duration {
        self.carry(to, velocity, moves(cx))
    }

    fn carry(&self, to: f32, velocity: f32, moves: bool) -> Duration {
        let from = self.at();
        if !moves || ((to - from).abs() < 1e-3 && velocity.abs() < 1e-2) {
            self.0.hold(0, to);
            return Duration::ZERO;
        }
        let spring = Spring::PUSH;
        // Faster than the spring's own pace toward its end, a critically
        // damped spring would pass it: the page would go past its place and
        // show the stage beside it. UIKit clamps a push the same way.
        let most = spring.stiffness.sqrt() * (to - from).abs();
        let velocity = velocity.clamp(-most, most);
        self.0
            .throw(0, to, velocity, spring.stiffness, spring.damping)
    }

    /// A page coming in from the trailing edge over the one left; how long
    /// that takes.
    pub fn enter(&self, cx: &App) -> Duration {
        self.0.hold(0, 1.0);
        self.settle(0.0, cx)
    }

    /// Where the progress stands now.
    pub fn at(&self) -> f32 {
        self.0.at(0, Animated::now())
    }

    /// The page in front, laid out over the whole stage.
    pub fn front(&self, child: impl IntoElement) -> AnimatedLayer {
        moved(&self.0, child, &PUSH_FRONT)
    }

    /// The page under, laid out over the whole stage, under `veil` (its
    /// colour with the page in front in place), which fades as that page
    /// goes when `fades`.
    pub fn under(&self, child: impl IntoElement, veil: Hsla, fades: bool) -> AnimatedLayer {
        self.0.set_color(0, veil);
        self.0.set(4, if fades { 1.0 } else { 0.0 });
        moved(&self.0, child, &PUSH_UNDER)
    }
}

#[cfg(test)]
mod tests {
    use gpui::prelude::*;
    use gpui::{
        Context, Entity, InteractiveElement, Point, Render, ScrollHandle, TestAppContext,
        TouchEvent, TouchId, TouchPhase, VisualTestContext, Window, div, point, px,
    };

    use std::cell::Cell;
    use std::rc::Rc;
    use std::time::Instant;

    use gpui::{ScrollDelta, ScrollEvent, ScrollSource};

    use super::{Animated, AnimatedQuad, Duration, Elastic, HELD, PULL, Push, Refresh, rubber};

    /// A release's curve starts at the finger's speed: its first slope over
    /// its average pace, which is `far` over its length.
    fn starts_at(carry: super::Carry, far: f32, toward: f32) -> f32 {
        let (length, ease) = carry.curve(far, toward);
        let super::Ease::Bezier(_, y1, ..) = ease else {
            panic!("a release is a Bézier");
        };
        // With x controls at thirds, the start's slope is three times y1.
        3.0 * y1 * far / length.as_secs_f32()
    }

    #[test]
    fn a_release_carries_on_at_the_finger_speed() {
        for carry in [super::Carry::Lands, super::Carry::Leaves] {
            for (far, toward) in [(300.0, 1500.0), (600.0, 2400.0), (120.0, 1000.0)] {
                let started = starts_at(carry, far, toward);
                assert!(
                    (started - toward).abs() < 1.0,
                    "{far} pt at {toward} pt/s starts at {started}"
                );
            }
        }
    }

    #[test]
    fn a_release_moving_away_starts_from_rest() {
        assert_eq!(starts_at(super::Carry::Lands, 200.0, -800.0), 0.0);
    }

    #[test]
    fn a_finger_stood_still_throws_nothing() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut speed = super::Speed::new();
        speed.samples[0].0 = start;
        speed.step_at(20.0, at(5));
        assert!(speed.get_at(at(5)) > 0.0);
        assert_eq!(speed.get_at(at(50)), 0.0);
    }

    #[test]
    fn a_release_is_read_from_the_moves_before_the_lift() {
        let start = Instant::now();
        let at = |ms: u64| start + Duration::from_millis(ms);
        let mut speed = super::Speed::new();
        speed.samples[0].0 = start;
        // A steady 1000 points a second, 8 ms a step.
        for i in 1..=6 {
            speed.step_at(8.0, at(8 * i));
        }
        assert!((speed.get_at(at(48)) - 1000.0).abs() < 1.0);
        // Slowing as it lifts barely counts: the platform throws at the
        // speed it had.
        speed.step_at(1.0, at(56));
        let read = speed.get_at(at(56));
        assert!(read > 600.0, "{read}");
        // Steps delivered together are one place, not an infinite speed.
        speed.step_at(4.0, at(56));
        assert!(speed.get_at(at(56)).is_finite());
        // A flick after the finger stood still is read at its own speed.
        let mut held = super::Speed::new();
        held.samples[0].0 = start;
        held.step_at(2.0, at(8));
        for i in 0..3 {
            held.step_at(12.0, at(108 + 8 * i));
        }
        let flick = held.get_at(at(124));
        assert!(flick > 1200.0, "{flick}");
        // One step alone is read whole.
        let mut short = super::Speed::new();
        short.samples[0].0 = start;
        short.step_at(10.0, at(10));
        assert!((short.get_at(at(10)) - 1000.0).abs() < 1.0);
    }
    use crate::components::Scrollbar;

    /// One page of `tall` points over the window, its ends giving, its top
    /// refreshing while `refreshes`.
    struct Page {
        elastic: Elastic,
        list: ScrollHandle,
        tall: f32,
        /// Whether its list has a `Scrollbar`; an empty page has neither.
        barred: bool,
        /// The lifts its list heard.
        lifts: Rc<Cell<u32>>,
        refreshes: bool,
        key: u64,
        busy: bool,
        asked: Rc<Cell<u32>>,
    }

    impl Render for Page {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let asked = self.asked.clone();
            let refresh = self.refreshes.then(|| Refresh {
                top: px(0.),
                busy: self.busy,
                color: gpui::black(),
                start: Rc::new(move |_, _| asked.set(asked.get() + 1)),
            });
            self.elastic.refresh(self.key, refresh, window, cx);
            let lifts = self.lifts.clone();
            let list = div()
                .relative()
                .size_full()
                .child(
                    div()
                        .id("list")
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&self.list)
                        .on_scroll(move |event, _, _| {
                            if event.touch_phase == TouchPhase::Ended {
                                lifts.set(lifts.get() + 1);
                            }
                        })
                        .child(div().w_full().flex_none().h(px(self.tall))),
                )
                .children(self.barred.then(|| Scrollbar::vertical(&self.list)));
            div().size_full().child(self.elastic.wrap(list, window, cx))
        }
    }

    const FRAME: Duration = Duration::from_millis(8);

    fn opened(tall_over_window: f32, cx: &mut TestAppContext) -> (Entity<Page>, VisualTestContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
            crate::theme::KoanTheme::set_touch(true, cx);
        });
        let (page, cx) = cx.add_window_view(move |window, _| Page {
            elastic: Elastic::new(),
            list: ScrollHandle::new(),
            tall: f32::from(window.viewport_size().height) + tall_over_window,
            barred: true,
            lifts: Rc::default(),
            refreshes: true,
            key: 0,
            busy: false,
            asked: Rc::default(),
        });
        cx.run_until_parked_with_frame();
        (page, cx)
    }

    /// A touch sampled at `at`: its speed is read from these times, so a
    /// busy machine delivering it late changes nothing.
    fn touch(phase: TouchPhase, y: f32, at: Instant, cx: &mut VisualTestContext) {
        super::ARRIVES.with(|arrives| arrives.set(Some(at)));
        cx.simulate_event(TouchEvent {
            id: TouchId(1),
            position: point(px(100.), px(y)),
            phase,
            timestamp: Some(at),
            ..Default::default()
        });
        super::ARRIVES.with(|arrives| arrives.set(None));
    }

    /// A finger from `from` to `to` over `steps` frames from `at`, and still
    /// on the glass at the end, when this returns.
    fn drag(from: f32, to: f32, steps: u32, at: Instant, cx: &mut VisualTestContext) -> Instant {
        for step in 1..=steps {
            touch(
                TouchPhase::Moved,
                from + (to - from) * step as f32 / steps as f32,
                at + FRAME * step,
                cx,
            );
        }
        at + FRAME * steps
    }

    /// The display's frames, until nothing asks for another.
    fn frames_until_still(cx: &mut VisualTestContext) {
        for _ in 0..1000 {
            std::thread::sleep(FRAME);
            if !crate::components::testing::frame(FRAME, cx) {
                return;
            }
        }
        panic!("frames were still being asked for");
    }

    fn offset(page: &Entity<Page>, cx: &mut VisualTestContext) -> Point<gpui::Pixels> {
        page.read_with(cx, |page, _| page.list.offset())
    }

    /// (pulled, layered, bounces)
    fn give(page: &Entity<Page>, cx: &mut VisualTestContext) -> (f32, bool, u32) {
        page.read_with(cx, |page, _| {
            let state = page.elastic.state.borrow();
            (state.pulled, state.layered, state.bounces)
        })
    }

    #[gpui::test]
    fn a_pan_with_room_moves_the_list_and_not_the_page(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 500., at, cx);
        drag(500., 200., 12, at, cx);
        assert!(offset(&page, cx).y < px(-200.), "{:?}", offset(&page, cx));
        let (pulled, layered, bounces) = give(&page, cx);
        assert_eq!((pulled, layered, bounces), (0.0, false, 0));
        assert!(page.read_with(cx, |page, _| page.elastic.scrolled()));
    }

    #[gpui::test]
    fn a_pan_past_the_top_pulls_the_page_and_coming_back_scrolls(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 200., at, cx);
        let at = drag(200., 320., 10, at, cx);
        assert_eq!(offset(&page, cx).y, px(0.));
        let (pulled, layered, _) = give(&page, cx);
        assert!(
            pulled > 50. && layered,
            "pulled {pulled}, layered {layered}"
        );
        // Back up past where it started, and on: the list has it again.
        drag(320., 60., 16, at, cx);
        assert_eq!(give(&page, cx).0, 0.0);
        assert!(offset(&page, cx).y < px(-20.), "{:?}", offset(&page, cx));
    }

    /// The last step back to the top is more than the list has room for. What
    /// it did not use is not travel, or a page at its top would be taken for
    /// one scrolled away from it.
    #[gpui::test]
    fn a_page_brought_back_to_its_top_has_not_been_scrolled(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 500., at, cx);
        let at = drag(500., 200., 12, at, cx);
        let scrolled = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.elastic.scrolled());
        assert!(scrolled(cx));
        let at = drag(200., 670., 10, at, cx);
        assert_eq!(offset(&page, cx).y, px(0.));
        assert!(!scrolled(cx));
        touch(TouchPhase::Ended, 670., at + FRAME * 12, cx);

        // The same where the finger goes no further, and lifts.
        let at = at + FRAME * 24;
        touch(TouchPhase::Started, 500., at, cx);
        let at = drag(500., 200., 12, at, cx);
        let back = 200. - f32::from(offset(&page, cx).y) + 10.;
        let at = drag(200., back, 10, at, cx);
        assert_eq!(offset(&page, cx).y, px(0.));
        assert!(scrolled(cx), "the last step was counted whole");
        touch(TouchPhase::Ended, back, at + FRAME * 12, cx);
        assert!(!scrolled(cx));
    }

    /// A page pulled and pushed back to its place leaves the gesture to the
    /// list, which is told of the lift: it aims its covers by the coasting
    /// that follows.
    #[gpui::test]
    fn a_list_hears_the_lift_after_its_page_is_pushed_back(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let lifts = page.read_with(cx, |page, _| page.lifts.clone());
        let at = Instant::now();
        touch(TouchPhase::Started, 200., at, cx);
        let at = drag(200., 320., 10, at, cx);
        let at = drag(320., 60., 16, at, cx);
        assert_eq!(give(&page, cx).0, 0.0);
        touch(TouchPhase::Ended, 60., at + FRAME, cx);
        assert_eq!(lifts.get(), 1);
    }

    /// A page let go while it is pulled springs back by itself, and its list
    /// hears nothing of the lift.
    #[gpui::test]
    fn a_list_does_not_hear_the_lift_of_a_pulled_page(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let lifts = page.read_with(cx, |page, _| page.lifts.clone());
        let at = Instant::now();
        touch(TouchPhase::Started, 200., at, cx);
        let at = drag(200., 320., 10, at, cx);
        assert!(give(&page, cx).0 > 50.);
        touch(TouchPhase::Ended, 320., at + FRAME, cx);
        assert_eq!(lifts.get(), 0);
    }

    /// Low Power Mode stills decoration, not the way back of a page let go.
    #[gpui::test]
    fn a_page_let_go_in_low_power_mode_springs_back(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        cx.update(|_, cx| crate::theme::KoanTheme::set_low_power(true, cx));
        let at = Instant::now();
        touch(TouchPhase::Started, 200., at, cx);
        let at = drag(200., 260., 6, at, cx);
        let pulled = page.read_with(cx, |page, _| page.elastic.follow.at().y);
        assert!(pulled > 10., "{pulled}");
        let lifted = Animated::now();
        // The finger stands still before it lifts, so nothing is thrown.
        touch(TouchPhase::Ended, 260., at + FRAME * 12, cx);
        let stands = |after: u64, cx: &mut VisualTestContext| {
            page.read_with(cx, |page, _| {
                let at = lifted + Duration::from_millis(after);
                page.elastic.follow.animated().at(2, at)
            })
        };
        assert!(
            stands(0, cx) > pulled * 0.9,
            "{} of {pulled}",
            stands(0, cx)
        );
        let going = stands(150, cx);
        assert!(going > 1. && going < pulled * 0.9, "{going} of {pulled}");
        assert!(stands(5000, cx).abs() < 0.5, "{}", stands(5000, cx));
    }

    #[gpui::test]
    fn a_fling_with_room_coasts_and_does_not_bounce(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(200_000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 700., at, cx);
        let at = drag(700., 300., 8, at, cx);
        let released = offset(&page, cx).y;
        touch(TouchPhase::Ended, 300., at + FRAME, cx);
        frames_until_still(cx);
        assert!(
            offset(&page, cx).y < released - px(100.),
            "coasted from {released:?} to {:?}",
            offset(&page, cx)
        );
        assert_eq!(give(&page, cx), (0.0, false, 0));
    }

    #[gpui::test]
    fn a_fling_into_the_end_bounces_once(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(600., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 700., at, cx);
        let at = drag(700., 300., 8, at, cx);
        touch(TouchPhase::Ended, 300., at + FRAME, cx);
        frames_until_still(cx);
        assert_eq!(offset(&page, cx).y, px(-600.));
        assert_eq!(give(&page, cx).2, 1);
        // The next gesture has its give again.
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked_with_frame();
        assert!(!give(&page, cx).1);
        let at = Instant::now();
        touch(TouchPhase::Started, 300., at, cx);
        drag(300., 200., 8, at, cx);
        assert!(give(&page, cx).0 < -30.);
    }

    /// What the window asks its display for once the frame's writes have been
    /// shown: every refresh while a finger moves something, whatever slower
    /// pace a drift beside it keeps, and that pace once the finger is still.
    #[gpui::test]
    fn a_page_under_a_finger_is_shown_at_every_refresh(cx: &mut TestAppContext) {
        shown_at_every_refresh(false, cx);
    }

    /// Reduce Motion stills what moves by itself, not what a finger moves.
    #[gpui::test]
    fn a_page_under_a_finger_keeps_its_rate_under_reduce_motion(cx: &mut TestAppContext) {
        shown_at_every_refresh(true, cx);
    }

    fn shown_at_every_refresh(reduce_motion: bool, cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(reduce_motion));
        const DRIFT: Duration = Duration::from_millis(33);
        let drift = Animated::new();
        drift.pace(DRIFT);
        drift.run(true);
        let push = Push::new();
        let (_, ref mut cx) = cx.add_window_view(|_, _| Beside {
            drift,
            push: push.clone(),
        });
        cx.run_until_parked_with_frame();
        let cadence = |cx: &mut VisualTestContext| {
            cx.update(|window, _| {
                let (scene, now) = (window.rendered_scene(), Instant::now());
                scene.take_shader_present(now);
                scene.shader_cadence(now)
            })
        };
        assert_eq!(groups(cx), 1, "the page is on screen");
        assert_eq!(cadence(cx), Some(DRIFT));
        for step in 1..=3 {
            push.follow(step as f32 / 10.0);
            assert_eq!(cadence(cx), Some(Duration::ZERO), "step {step}");
        }
        std::thread::sleep(super::FOLLOWED + FRAME);
        // The present after it stops shows where it stands.
        cadence(cx);
        assert_eq!(cadence(cx), Some(DRIFT));
    }

    /// A page pushed over a stage with a drift behind it.
    struct Beside {
        drift: Animated,
        push: Push,
    }

    impl Render for Beside {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let over = || div().absolute().inset_0();
            div()
                .relative()
                .size_full()
                .child(over().child(AnimatedQuad::new(&super::PULL_RING, &self.drift).size_full()))
                .child(over().child(self.push.front(div().size_full().bg(gpui::black()))))
        }
    }

    /// A sheet's body of `tall` points under a head, in a panel no taller
    /// than `PANEL`.
    struct Sheet {
        tall: f32,
        head: f32,
    }

    const HEAD: f32 = 60.0;
    const PANEL: f32 = 400.0;

    impl Render for Sheet {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let look = crate::theme::Look::of(window, cx);
            let panel = div()
                .w(px(300.))
                .max_h(px(PANEL))
                .flex()
                .flex_col()
                .debug_selector(|| "panel".into())
                .child(div().flex_none().h(px(self.head)))
                .child(
                    crate::components::sheet::body("body", &look)
                        .p(px(0.))
                        .debug_selector(|| "body".into())
                        .child(
                            div()
                                .flex_none()
                                .h(px(self.tall))
                                .debug_selector(|| "rows".into()),
                        ),
                );
            // Held as a scrim holds it: at its content's height.
            div().size_full().flex().items_start().child(panel)
        }
    }

    fn sheet(tall: f32, cx: &mut TestAppContext) -> (Entity<Sheet>, VisualTestContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
            crate::theme::KoanTheme::set_touch(true, cx);
        });
        let (sheet, cx) = cx.add_window_view(move |_, _| Sheet { tall, head: HEAD });
        cx.run_until_parked_with_frame();
        (sheet, cx)
    }

    /// The layer groups in the frame drawn last: one while a list gives.
    fn groups(cx: &mut VisualTestContext) -> usize {
        cx.run_until_parked_with_frame();
        cx.update(|window, _| window.rendered_scene().layer_groups.len())
    }

    #[gpui::test]
    fn a_sheets_body_gives_within_its_place(cx: &mut TestAppContext) {
        let (_, ref mut cx) = sheet(3000., cx);
        let body = cx.debug_bounds("body").unwrap();
        assert_eq!(body.size.height, px(PANEL - HEAD));
        assert_eq!(groups(cx), 0);
        let at = Instant::now();
        touch(TouchPhase::Started, 150., at, cx);
        let at = drag(150., 300., 12, at, cx);
        assert_eq!(groups(cx), 1);
        // Only the GPU moves it: the body and its rows stand where they did.
        assert_eq!(cx.debug_bounds("body").unwrap(), body);
        assert_eq!(cx.debug_bounds("rows").unwrap().top(), body.top());
        touch(TouchPhase::Ended, 300., at + FRAME, cx);
        frames_until_still(cx);
        cx.advance_clock(Duration::from_secs(2));
        assert_eq!(groups(cx), 0);
    }

    #[gpui::test]
    fn a_body_moved_from_under_the_finger_still_springs_back(cx: &mut TestAppContext) {
        let (sheet, ref mut cx) = sheet(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 100., at, cx);
        let at = drag(100., 200., 8, at, cx);
        assert_eq!(groups(cx), 1);
        // The head grows past where the finger landed.
        sheet.update(cx, |sheet, cx| {
            sheet.head = 200.;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let at = drag(200., 260., 4, at, cx);
        touch(TouchPhase::Ended, 260., at + FRAME, cx);
        frames_until_still(cx);
        cx.advance_clock(Duration::from_secs(2));
        assert_eq!(groups(cx), 0);
    }

    #[gpui::test]
    fn a_sheets_body_with_room_scrolls(cx: &mut TestAppContext) {
        let (_, ref mut cx) = sheet(3000., cx);
        let top = cx.debug_bounds("rows").unwrap().top();
        let at = Instant::now();
        touch(TouchPhase::Started, 350., at, cx);
        drag(350., 150., 12, at, cx);
        assert_eq!(groups(cx), 0);
        assert!(cx.debug_bounds("rows").unwrap().top() < top - px(100.));
    }

    #[gpui::test]
    fn a_body_that_fits_neither_gives_nor_grows(cx: &mut TestAppContext) {
        let (_, ref mut cx) = sheet(100., cx);
        assert_eq!(
            cx.debug_bounds("panel").unwrap().size.height,
            px(HEAD + 100.)
        );
        let at = Instant::now();
        touch(TouchPhase::Started, 80., at, cx);
        drag(80., 250., 12, at, cx);
        assert_eq!(groups(cx), 0);
    }

    /// A trackpad's scroll step of `dy` points, in `phase`.
    fn trackpad(phase: TouchPhase, dy: f32, cx: &mut VisualTestContext) {
        cx.simulate_event(ScrollEvent {
            position: point(px(100.), px(300.)),
            delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
            touch_phase: phase,
            source: ScrollSource::Pointer,
            ..Default::default()
        });
    }

    fn asked(page: &Entity<Page>, cx: &mut VisualTestContext) -> u32 {
        page.read_with(cx, |page, _| page.asked.get())
    }

    fn set_busy(page: &Entity<Page>, busy: bool, cx: &mut VisualTestContext) {
        page.update(cx, |page, cx| {
            page.busy = busy;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
    }

    fn placed(page: &Entity<Page>, cx: &mut VisualTestContext) -> bool {
        page.read_with(cx, |page, _| page.elastic.state.borrow().placed)
    }

    /// How far down the page's layer stands, in points.
    fn shown(page: &Entity<Page>, cx: &mut VisualTestContext) -> f32 {
        let scale = cx.update(|window, _| window.scale_factor());
        page.read_with(cx, |page, _| page.elastic.follow.at().y) / scale
    }

    #[gpui::test]
    fn a_pull_past_the_threshold_refreshes_and_holds_until_done(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 100., at, cx);
        let at = drag(100., 500., 20, at, cx);
        touch(TouchPhase::Ended, 500., at + FRAME, cx);
        assert_eq!(asked(&page, cx), 1);
        set_busy(&page, true, cx);
        frames_until_still(cx);
        // Once still, laid out `HELD` down rather than moved there, so it
        // takes the pointer where it shows.
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked_with_frame();
        assert!(placed(&page, cx));
        assert!(!give(&page, cx).1);
        // The layer is left where it stood, for a present of it before that.
        assert!((shown(&page, cx) - HELD).abs() < 1.0);
        let tall = cx.update(|window, _| f32::from(window.viewport_size().height));
        assert!((rubber(give(&page, cx).0, tall) - HELD).abs() < 1.0);
        // Done: the page goes back to its place.
        set_busy(&page, false, cx);
        frames_until_still(cx);
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked_with_frame();
        assert_eq!(give(&page, cx).0, 0.0);
        assert!(!give(&page, cx).1);
        assert_eq!(asked(&page, cx), 1);
    }

    #[gpui::test]
    fn another_page_drops_a_page_held_open(cx: &mut TestAppContext) {
        for settled in [false, true] {
            let (page, ref mut cx) = opened(3000., cx);
            let at = Instant::now();
            touch(TouchPhase::Started, 100., at, cx);
            let at = drag(100., 500., 20, at, cx);
            touch(TouchPhase::Ended, 500., at + FRAME, cx);
            set_busy(&page, true, cx);
            if settled {
                cx.advance_clock(Duration::from_secs(2));
                cx.run_until_parked_with_frame();
                assert!(placed(&page, cx));
            }
            page.update(cx, |page, cx| {
                page.key = 1;
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            assert_eq!(give(&page, cx), (0.0, false, 0));
            assert!(!placed(&page, cx));
            assert_eq!(shown(&page, cx), 0.0);
        }
    }

    #[gpui::test]
    fn a_short_pull_does_not_refresh(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 100., at, cx);
        let at = drag(100., 160., 6, at, cx);
        assert!(rubber(give(&page, cx).0, 600.) < PULL);
        touch(TouchPhase::Ended, 160., at + FRAME, cx);
        frames_until_still(cx);
        assert_eq!(asked(&page, cx), 0);
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked_with_frame();
        assert_eq!(give(&page, cx), (0.0, false, 0));
    }

    #[gpui::test]
    fn a_pull_while_busy_holds_without_asking_again(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        set_busy(&page, true, cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 100., at, cx);
        let at = drag(100., 500., 20, at, cx);
        touch(TouchPhase::Ended, 500., at + FRAME, cx);
        assert_eq!(asked(&page, cx), 0);
        assert!(give(&page, cx).0 > 0.0);
        set_busy(&page, true, cx);
        set_busy(&page, false, cx);
        assert_eq!(give(&page, cx).0, 0.0);
    }

    #[gpui::test]
    fn an_owner_never_busy_closes_after_asking(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        let at = Instant::now();
        touch(TouchPhase::Started, 100., at, cx);
        let at = drag(100., 500., 20, at, cx);
        touch(TouchPhase::Ended, 500., at + FRAME, cx);
        assert_eq!(asked(&page, cx), 1);
        cx.advance_clock(super::ASKED * 2);
        cx.run_until_parked_with_frame();
        assert_eq!(give(&page, cx).0, 0.0);
    }

    #[gpui::test]
    fn a_trackpad_pulls_the_top_and_refreshes(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        trackpad(TouchPhase::Started, 0., cx);
        for _ in 0..20 {
            trackpad(TouchPhase::Moved, 20., cx);
        }
        assert_eq!(offset(&page, cx).y, px(0.));
        assert!(give(&page, cx).1);
        trackpad(TouchPhase::Ended, 0., cx);
        assert_eq!(asked(&page, cx), 1);
    }

    #[gpui::test]
    fn a_trackpad_scrolling_a_list_back_to_its_top_does_not_pull(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        page.update(cx, |page, _| page.list.set_offset(point(px(0.), px(-400.))));
        cx.run_until_parked_with_frame();
        trackpad(TouchPhase::Started, 0., cx);
        trackpad(TouchPhase::Moved, 100., cx);
        cx.run_until_parked_with_frame();
        assert_eq!(give(&page, cx), (0.0, false, 0));
        assert!(offset(&page, cx).y > px(-400.), "{:?}", offset(&page, cx));
    }

    /// Nothing is past the foot of a page that fits, and pulled up it would
    /// pass under a bar still clear. An empty page has no `Scrollbar` to say
    /// that it fits.
    #[gpui::test]
    fn a_trackpad_pulls_a_page_that_fits_down_and_not_up(cx: &mut TestAppContext) {
        for barred in [true, false] {
            let (page, ref mut cx) = opened(0., cx);
            page.update(cx, |page, cx| {
                page.barred = barred;
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            let pull = |dy: f32, cx: &mut VisualTestContext| {
                trackpad(TouchPhase::Started, dy, cx);
                for _ in 0..20 {
                    trackpad(TouchPhase::Moved, dy, cx);
                }
                let (pulled, ..) = give(&page, cx);
                trackpad(TouchPhase::Ended, dy, cx);
                trackpad(TouchPhase::Moved, dy, cx);
                cx.advance_clock(Duration::from_secs(2));
                cx.run_until_parked_with_frame();
                pulled
            };
            assert_eq!(pull(-20., cx), 0.0, "barred: {barred}");
            assert_eq!(give(&page, cx), (0.0, false, 0), "nor bounces");
            assert!(
                !page.read_with(cx, |page, _| page.elastic.scrolled()),
                "nor counts as scrolled"
            );
            assert!(pull(20., cx) > 0.0);
        }
    }

    /// Pulled down and flicked back up without lifting.
    #[gpui::test]
    fn a_trackpad_flicking_a_pulled_page_shut_stops_at_its_place(cx: &mut TestAppContext) {
        for (open, shut) in [(20, 30), (20, 19), (20, 10), (4, 2)] {
            let (page, ref mut cx) = opened(0., cx);
            trackpad(TouchPhase::Started, 0., cx);
            for _ in 0..open {
                trackpad(TouchPhase::Moved, 20., cx);
            }
            for _ in 0..shut {
                trackpad(TouchPhase::Moved, -20., cx);
            }
            page.read_with(cx, |page, _| {
                let mut state = page.elastic.state.borrow_mut();
                state.last = Some(Instant::now());
                state.speed = -8000.0;
            });
            trackpad(TouchPhase::Ended, 0., cx);
            page.read_with(cx, |page, _| {
                let animated = page.elastic.follow.animated();
                let now = Animated::now();
                for ms in (0..1500).step_by(5) {
                    let shown = animated.at(2, now + Duration::from_millis(ms));
                    assert!(shown > -0.5, "{open} down, {shut} up: {shown} at {ms} ms");
                }
            });
        }
    }

    /// Pulled down, pushed back and scrolled on without lifting: the lift
    /// throws the list, and not the page with it.
    #[gpui::test]
    fn a_page_pushed_back_to_its_place_is_not_thrown(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        trackpad(TouchPhase::Started, 0., cx);
        for dy in [20.; 3].into_iter().chain([-20.; 20]) {
            trackpad(TouchPhase::Moved, dy, cx);
        }
        cx.run_until_parked_with_frame();
        assert!(offset(&page, cx).y < px(-100.), "{:?}", offset(&page, cx));
        page.read_with(cx, |page, _| {
            let mut state = page.elastic.state.borrow_mut();
            state.last = Some(Instant::now());
            state.speed = 8000.0;
        });
        trackpad(TouchPhase::Ended, 0., cx);
        page.read_with(cx, |page, _| {
            let animated = page.elastic.follow.animated();
            let now = Animated::now();
            for ms in (0..1500).step_by(5) {
                let shown = animated.at(2, now + Duration::from_millis(ms));
                assert!(shown.abs() < 0.5, "{shown} at {ms} ms");
            }
            assert!(
                !page.elastic.state.borrow().spent,
                "the fling may still bounce at an end"
            );
        });
    }

    #[gpui::test]
    fn a_trackpad_pulls_the_foot_of_a_page_that_scrolls(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        page.update(cx, |page, _| {
            page.list.set_offset(point(px(0.), px(-3000.)))
        });
        cx.run_until_parked_with_frame();
        trackpad(TouchPhase::Started, 0., cx);
        trackpad(TouchPhase::Moved, -20., cx);
        assert!(give(&page, cx).0 < 0.0);
    }

    #[gpui::test]
    fn a_mouse_wheel_does_not_give(cx: &mut TestAppContext) {
        let (page, ref mut cx) = opened(3000., cx);
        for _ in 0..20 {
            cx.simulate_event(ScrollEvent {
                position: point(px(100.), px(300.)),
                delta: ScrollDelta::Lines(point(0., 3.)),
                source: ScrollSource::Pointer,
                ..Default::default()
            });
        }
        assert_eq!(give(&page, cx), (0.0, false, 0));
        assert_eq!(asked(&page, cx), 0);
    }

    #[test]
    fn a_push_follows_then_settles_where_it_was_sent() {
        let push = Push::new();
        push.follow(0.4);
        assert!((push.at() - 0.4).abs() < 1e-4);
        let length = push.carry(1.0, 0.0, true);
        // The navigation stack's half a second.
        assert!((0.45..0.55).contains(&length.as_secs_f32()), "{length:?}");
        // Settling starts from where the finger left it.
        assert!(push.at() < 0.6, "{}", push.at());
        let landed = Animated::now() + length + Duration::from_millis(1);
        assert!((push.0.at(0, landed) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn a_pushed_page_enters_from_the_trailing_edge() {
        let push = Push::new();
        push.0.hold(0, 1.0);
        let length = push.carry(0.0, 0.0, true);
        assert!(push.at() > 0.9, "{}", push.at());
        let landed = Animated::now() + length + Duration::from_millis(1);
        assert!(push.0.at(0, landed).abs() < 1e-4);
    }

    #[test]
    fn a_release_under_reduce_motion_lands_at_once() {
        let push = Push::new();
        push.follow(0.7);
        assert_eq!(push.carry(1.0, 3.0, false), Duration::ZERO);
        assert!((push.at() - 1.0).abs() < 1e-4);
    }

    #[test]
    fn a_hard_flick_never_carries_a_page_past_its_place() {
        let push = Push::new();
        push.follow(0.2);
        let length = push.carry(0.0, -50.0, true);
        let start = Animated::now();
        for i in 0..=100 {
            let t = start + length.mul_f32(i as f32 / 100.0);
            assert!(push.0.at(0, t) >= -1e-3, "{}", push.0.at(0, t));
        }
    }
}
