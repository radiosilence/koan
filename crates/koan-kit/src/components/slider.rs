use std::sync::Arc;
use std::time::{Duration, Instant};

use super::KoanTouchDrag as _;
use gpui::prelude::FluentBuilder;
use gpui::{
    App, Bounds, DispatchPhase, ElementId, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, RenderOnce,
    SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, font, px,
};

use super::{Animated, Ease, Repeat, SHADED, ShaderProgram};

use super::{Handler, accessible, child, focus, pointer, ring, track};
use crate::theme::{DISABLED_OPACITY, HAIRLINE, HIT, KoanStyled, Look, Space, TypeRole, label};

/// A 1-point `rule` track with a 3-point accent fill up to the value, and a
/// square 8 × 8 `ink` thumb shown only on hover, focus or drag, and always
/// under touch, where nothing hovers. The values at either end sit in
/// `fine`, `muted`.
#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    value: f32,
    low: Option<SharedString>,
    high: Option<SharedString>,
    /// The ends' slots, in characters of their face, so sliders one above
    /// another share one rail.
    ends_width: Option<usize>,
    step: f32,
    disabled: bool,
    /// A change sent and not yet answered: the thumb stays shown, muted,
    /// where it was let go.
    pending: bool,
    /// The desktop's density: a 20-point rail, as the Mac's seek bar has.
    compact: bool,
    /// How far above and below the rail a finger still takes it.
    touch_room: (Pixels, Pixels),
    on_change: Option<Handler<f32>>,
    on_commit: Option<Handler<()>>,
    glide: Option<Glide>,
    reach: Option<Glide>,
    /// What it sets, for a screen reader: "seek", "volume".
    name: Option<SharedString>,
    /// A gliding fill drawn as the rainbow appearance's trail, in brat's
    /// palette when `Some(true)`.
    prism: Option<bool>,
}

/// A value that moves on its own between renders, as a seek bar's playhead
/// does: the share of the track at a moment and how fast it moves from it,
/// written as keyframes (#1859). Where the renderer draws shaders, the fill
/// and the thumb are a shader quad drawing the value's track at present time,
/// so the slider glides at the display's rate with no frame drawn and no
/// timer; elsewhere, and while dragged, the slider draws `value` as given.
/// The owner writes it from any thread when the anchor changes, and keeps it
/// across renders.
///
/// Tracks: 0 the value, 1 a small correction easing out, 2 the turn shown
/// while the size is unknown; plain value 0 is 1 while it is unknown, and 1
/// the value a second past the anchor, past which a ring does not reckon.
#[derive(Clone)]
pub struct Glide(
    pub(crate) Animated,
    Arc<parking_lot::Mutex<Option<(f32, f32, Instant)>>>,
    /// How far past its anchor it reckons, `None` to the end: see
    /// `reckon_for`.
    Arc<parking_lot::Mutex<Option<Duration>>>,
);

/// How often a glide is presented while it moves: fifteen times a second.
/// A seek bar's fill moves a few pixels a second, a download's ring less,
/// and each present here is the whole window's; a seek or a new report is a
/// write, shown at once.
const GLIDE_PACE: Duration = Duration::from_millis(66);

impl Default for Glide {
    fn default() -> Self {
        let animated = Animated::default();
        animated.pace(GLIDE_PACE);
        Self(animated, Arc::default(), Arc::default())
    }
}

/// How long a small correction takes to ease out, and the largest one eased
/// rather than jumped, in seconds of play: a little over what a late report
/// leaves between the reckoning and the report. A skip or a seek is longer
/// than this however long the track.
const SETTLE: Duration = Duration::from_millis(250);
const DRIFT: f32 = 0.3;

impl Glide {
    /// A glide standing at nothing.
    pub fn new() -> Self {
        Self::default()
    }

    /// `value` at `since`, moving `rate` of the track a second, until the
    /// end. A new anchor that disagrees a little with where the slider had
    /// reckoned it, while playing on at the same rate, is eased into over
    /// `SETTLE` rather than jumped to: the fill moves continuously and
    /// corrects without a step. A seek, a pause or any larger difference
    /// moves at once.
    pub fn set(&self, value: f32, rate: f32, since: Instant) {
        let now = Animated::now();
        let at = |(value, rate, since): (f32, f32, Instant)| {
            let t = if now >= since {
                now.duration_since(since).as_secs_f32()
            } else {
                -since.duration_since(now).as_secs_f32()
            };
            (value + rate * t).clamp(0.0, 1.0)
        };
        let next = (value, rate, since);
        let previous = self.1.lock().replace(next);
        if previous == Some(next) {
            return;
        }
        // A reckoned value never goes back: where the new reckoning is short
        // of what is drawn (a stall's reckoning overtaken by the bytes), it
        // stands where it is until the new one passes it.
        let reckoned = self.2.lock().is_some();
        let drawn = self.0.at(0, now) + self.0.at(1, now);
        if reckoned && previous.is_some() && at(next) < drawn {
            self.0.set_all(0, &[0.0, (value + rate).min(1.0)]);
            self.run_from(next, Some(drawn));
            self.0.hold(1, 0.0);
            self.0.hold(2, 0.0);
            return;
        }
        let offset = match previous {
            Some(previous) if previous.1 == rate && rate > 0.0 => {
                // Where the fill stands: the old anchor's reckoning and what
                // is left of a correction still easing out.
                let offset = at(previous) + self.0.at(1, now) - at(next);
                if offset.abs() <= rate * DRIFT {
                    offset
                } else {
                    0.0
                }
            }
            _ => 0.0,
        };
        self.0.set_all(0, &[0.0, (value + rate).min(1.0)]);
        self.run(next);
        if offset != 0.0 {
            self.0
                .segment(1, offset, 0.0, now, SETTLE, Ease::InOut, Repeat::Once);
        } else {
            self.0.hold(1, 0.0);
        }
        self.0.hold(2, 0.0);
    }

    /// Reckons at most `horizon` past each anchor, then rests where that
    /// leaves it until the next: for a value whose rate is only a guess, as a
    /// download's, which can stall with no report saying so. A stalled one
    /// is then never drawn as further on than it can be, and stops
    /// presenting. A playhead, whose rate holds, reckons to the end.
    pub fn reckon_for(&self, horizon: Duration) {
        *self.2.lock() = Some(horizon);
    }

    /// Track 0 running from `anchor` at its rate to the end, or as far as
    /// the horizon reaches, or held there.
    fn run(&self, anchor: (f32, f32, Instant)) {
        self.run_from(anchor, None);
    }

    /// `run`, standing at `floor` until the reckoning passes it.
    fn run_from(&self, (value, rate, since): (f32, f32, Instant), floor: Option<f32>) {
        let floor = floor.unwrap_or(value).max(value);
        if !(rate > 0.0 && value < 1.0) {
            self.0.hold(0, floor);
            return;
        }
        let to_end = (1.0 - value) / rate;
        let seconds = match *self.2.lock() {
            Some(horizon) => to_end.min(horizon.as_secs_f32()),
            None => to_end,
        };
        let to = (value + rate * seconds).min(1.0);
        if to <= floor {
            self.0.hold(0, floor);
            return;
        }
        // From where the reckoning reaches the floor: before then the
        // segment stands at its start.
        let passes = (floor - value) / rate;
        self.0.segment(
            0,
            floor,
            to,
            since + Duration::from_secs_f32(passes),
            Duration::from_secs_f32(seconds - passes),
            Ease::Linear,
            Repeat::Once,
        );
    }

    /// Not moving, the value comes to rest where it stands: nothing presents
    /// for it. Moving again, it runs on from the anchor it was last set to,
    /// so a window hidden and shown again, which sets the same anchor, does
    /// not leave it standing.
    pub fn set_moving(&self, moving: bool) {
        if moving {
            let anchor = *self.1.lock();
            if let Some(anchor) = anchor {
                // A reckoned value moves on from where it rests, never back.
                let rests = self
                    .2
                    .lock()
                    .is_some()
                    .then(|| self.0.at(0, Animated::now()));
                self.run_from(anchor, rests);
            }
        } else {
            let now = Animated::now();
            self.0.hold(0, self.0.at(0, now));
            self.0.hold(1, 0.0);
            // An unknown size's turn stops too: nothing left presenting.
            self.0.hold(2, 0.0);
        }
    }

    /// Whether a value has been set since the last `set_unknown`.
    pub fn known(&self) -> bool {
        self.1.lock().is_some()
    }

    /// No value to show, as a download whose size is unknown: a ring turns
    /// instead, until a value is set.
    pub fn set_unknown(&self) {
        *self.1.lock() = None;
        self.0.set(0, 1.0);
        self.0.segment(
            2,
            0.0,
            1.0,
            Animated::now(),
            Duration::from_secs(1),
            Ease::Linear,
            Repeat::Loop,
        );
    }

    /// Turning while the size is unknown (`set_unknown`).
    pub(crate) fn unknown(&self) -> bool {
        self.0.get(0) > 0.5
    }

    /// Where the fill is drawn now: the reckoning and any correction still
    /// easing out, as the program draws them.
    pub fn drawn(&self) -> f32 {
        let now = Animated::now();
        self.0.at(0, now) + self.0.at(1, now)
    }

    /// The value as last set, before any motion since.
    pub fn value(&self) -> f32 {
        self.1.lock().map_or(0.0, |(value, _, _)| value)
    }

    /// The fill, thumb and their colours, in device pixels.
    fn style(&self, look: &Style) {
        self.0.set_all(2, &[look.fill, look.thumb, look.inset]);
        for (i, color) in [look.fill_color, look.thumb_color].into_iter().enumerate() {
            self.0.set_color(8 + i * 4, color);
        }
    }
}

/// A bar `height` points high filled to `glide`'s value in `color`, drawn
/// on the GPU at present time: the downloads page's bars.
pub(crate) fn glide_fill(glide: Glide, color: Hsla, height: f32) -> impl IntoElement {
    canvas(
        move |_, window, cx| {
            glide.style(&Style {
                fill: height * window.scale_factor(),
                thumb: 0.0,
                inset: 0.0,
                fill_color: color,
                thumb_color: color,
            });
            glide.0.attach(false, window, cx);
            glide
        },
        |bounds, glide, window, _| glide.0.paint(&GLIDE, None, bounds, window),
    )
    .size_full()
}

struct Style {
    fill: f32,
    /// The thumb's side, or 0 while it is hidden.
    thumb: f32,
    /// How far the quad reaches past the rail either side, for the thumb.
    inset: f32,
    fill_color: Hsla,
    thumb_color: Hsla,
}

/// The fill and thumb as a fragment program. Uniforms: 2 the fill's height,
/// 3 the thumb's side (0 hidden), 4 the inset, in device pixels; 8..12 the
/// fill's colour, 12..16 the thumb's; tracks 0 the value and 1 a correction
/// easing out (`Glide`).
pub(super) static GLIDE: ShaderProgram = ShaderProgram {
    name: "koan-slider-glide",
    msl: r#"
float4 shade(float2 position, float2 size, float time, constant float *u, texture2d<float> image, float4 tile) {
    float width = size.x - 2.0 * u[4];
    float x = position.x - u[4];
    float end = clamp(koan_track(u, 0, time) + koan_track(u, 1, time), 0.0, 1.0) * width;
    float dy = abs(position.y - size.y * 0.5);
    if (u[3] > 0.0 && abs(x - end) <= u[3] * 0.5 && dy <= u[3] * 0.5) {
        return float4(u[12], u[13], u[14], u[15]);
    }
    if (x < 0.0 || dy > u[2] * 0.5) {
        return float4(0.0);
    }
    float cover = clamp(end - x + 0.5, 0.0, 1.0);
    return float4(u[8], u[9], u[10], u[11] * cover);
}
"#,
    wgsl: r#"
fn shade(position: vec2<f32>, size: vec2<f32>, time: f32, u: array<vec4<f32>, 20>, tile: vec4<f32>) -> vec4<f32> {
    let width = size.x - 2.0 * u[1].x;
    let x = position.x - u[1].x;
    let end = clamp(koan_track(u, 0u, time) + koan_track(u, 1u, time), 0.0, 1.0) * width;
    let dy = abs(position.y - size.y * 0.5);
    if (u[0].w > 0.0 && abs(x - end) <= u[0].w * 0.5 && dy <= u[0].w * 0.5) {
        return u[3];
    }
    if (x < 0.0 || dy > u[0].z * 0.5) {
        return vec4<f32>(0.0);
    }
    let cover = clamp(end - x + 0.5, 0.0, 1.0);
    return vec4<f32>(u[2].xyz, u[2].w * cover);
}
"#,
    prepare: None,
};

impl Slider {
    /// `value` is a fraction of the track, 0 to 1.
    pub fn new(id: impl Into<ElementId>, value: f32) -> Self {
        Self {
            id: id.into(),
            value: value.clamp(0.0, 1.0),
            low: None,
            high: None,
            ends_width: None,
            name: None,
            step: 0.05,
            disabled: false,
            pending: false,
            compact: false,
            touch_room: (px(0.0), px(0.0)),
            on_change: None,
            on_commit: None,
            glide: None,
            reach: None,
            prism: None,
        }
    }

    /// With a `glide`, the fill as a rainbow trail running back from the
    /// playhead: the hidden rainbow appearance's seek bar.
    pub fn prism(mut self, prism: Option<bool>) -> Self {
        self.prism = prism;
        self
    }

    /// The value moves on its own from `value` as `glide` says; see `Glide`.
    pub fn glide(mut self, glide: &Glide) -> Self {
        self.glide = Some(glide.clone());
        self
    }

    /// How far the value can go, as a share moving on its own: a seek bar's
    /// track still downloading, as far as its bytes reach. The track's rule
    /// is dimmed past it, as the Mac's is, so a file all here looks like the
    /// ordinary bar; drawn by the same shader as the glide where the
    /// renderer has shaders.
    pub fn reach(mut self, reach: &Glide) -> Self {
        self.reach = Some(reach.clone());
        self
    }

    /// What it sets, as a screen reader names it ("seek").
    pub fn named(mut self, name: impl AsRef<str>) -> Self {
        self.name = Some(label(name));
        self
    }

    /// What sits at either end, such as the time played and the time left.
    pub fn ends(mut self, low: impl Into<SharedString>, high: impl Into<SharedString>) -> Self {
        self.low = Some(low.into());
        self.high = Some(high.into());
        self
    }

    /// Both ends in slots `chars` characters wide, the low one's word at
    /// the slot's start and the high one's at its end: the sliders of a
    /// form, given the same width, start and stop their rails level with
    /// each other however long their words.
    pub fn ends_width(mut self, chars: usize) -> Self {
        self.ends_width = Some(chars);
        self
    }

    /// How far an arrow key moves it.
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// A change sent and not yet answered (a seek on its way to another
    /// device): the thumb stays shown where it was let go, in the muted ink,
    /// which says the slider heard and is waiting.
    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }

    /// Dimmed and taking no drag.
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// At the desktop's density, 20 points tall rather than the touch
    /// target's 44: a transport's seek bar under its controls.
    pub fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Under touch, how far above and below itself the slider takes a
    /// finger, its layout unchanged: a compact one's way to a full touch
    /// target where the space around it is free.
    pub fn touch_room(mut self, above: Pixels, below: Pixels) -> Self {
        self.touch_room = (above, below);
        self
    }

    /// What each step of a drag or a key does, given the value from 0 to 1.
    pub fn on_change(mut self, handler: impl Fn(&f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Arc::new(handler));
        self
    }

    /// Called once a change is finished: a drag let go, or an arrow key's
    /// step. For a value too costly to apply at every step of a drag.
    pub fn on_commit(mut self, handler: impl Fn(&(), &mut Window, &mut App) + 'static) -> Self {
        self.on_commit = Some(Arc::new(handler));
        self
    }
}

const THUMB: f32 = 8.0;
/// A compact slider's rail.
const COMPACT: Pixels = px(20.0);
const FILL: f32 = 3.0;
/// The track's rule past what has downloaded, as the Mac dims it.
const REACH_DIM: f32 = 0.4;
/// How far a finger on the rail moves sideways before it drags the value.
const TOUCH_SLOP: Pixels = px(10.0);

/// A drag under way on a slider: where it was pressed, the value before it,
/// and the value it last sent, none while a touch has not yet moved far
/// enough to drag.
#[derive(Clone, Copy)]
struct Drag {
    from: Point<Pixels>,
    before: f32,
    sent: Option<f32>,
}

/// Whether a finger that has gone `moved` from where it landed is dragging
/// the value: sideways further than a finger wobbles, and not a mostly
/// vertical swipe that drifted. A steep diagonal still drags.
fn drags(moved: Point<Pixels>) -> bool {
    moved.x.abs() >= TOUCH_SLOP && moved.x.abs() * 2.0 > moved.y.abs()
}

/// Whether a finger that has gone `moved` is still where it landed, so that
/// lifting it is a tap.
fn taps(moved: Point<Pixels>) -> bool {
    moved.x.abs() < TOUCH_SLOP && moved.y.abs() < TOUCH_SLOP
}

fn at(bounds: Bounds<Pixels>, position: Point<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(position.x - bounds.left()) / width).clamp(0.0, 1.0)
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let height = if self.compact { COMPACT } else { HIT };
        let handle = focus(&self.id, window, cx);
        let state = pointer(&self.id, window, cx);
        let track_bounds = window.use_keyed_state(child(&self.id, "track"), cx, |_, _| {
            Bounds::<Pixels>::default()
        });
        let (hovered, pressed) = {
            let p = state.read(cx);
            (p.hovered, p.pressed)
        };
        let focused = handle.is_focused(window);
        let pending = self.pending && !self.disabled;
        let thumb = !self.disabled && (look.touch || hovered || pressed || focused || pending);
        let thumb_ink = if pending {
            look.palette.muted.hsla()
        } else {
            look.palette.ink.hsla()
        };
        let value = self.value;
        let glide = self.glide.clone().filter(|_| SHADED);
        let prism = self.prism;
        let reach = self.reach.clone();
        let rule = look.palette.rule.hsla();

        // A drag that began on this slider: where it was pressed, and the
        // value it last sent, if any. A move is compared with that, not with
        // the value drawn, which an owner that has not redrawn yet still
        // holds. Set and cleared without a notify: nothing is drawn from it.
        let dragging = window.use_keyed_state(child(&self.id, "dragging"), cx, |_, _| None::<Drag>);
        let measure = track_bounds.clone();
        let rail_id = child(&self.id, "rail");
        // Listening whether or not a drag is under way: a press can be moved
        // and let go before the next frame, which is too soon for listeners
        // registered in answer to it.
        let drag_moves = (!self.disabled)
            .then(|| self.on_change.clone())
            .flatten()
            .map(|on_change| (on_change, self.on_commit.clone(), dragging.clone()));
        let mut rail = div()
            .id(rail_id.clone())
            .relative()
            .flex_1()
            .h(height)
            .child(
                canvas(
                    move |bounds, _, cx| measure.update(cx, |b, _| *b = bounds),
                    // The drag follows the pointer past the track and the
                    // window until it is let go, through window-wide mouse
                    // listeners. Not GPUI's drag and drop: while one of
                    // those is active, every mouse move redraws the whole
                    // window past its caches.
                    move |bounds, _, window, _| {
                        let Some((on_change, on_commit, dragging)) = drag_moves else {
                            return;
                        };
                        let (moving, ending, starting) =
                            (dragging.clone(), dragging.clone(), dragging);
                        // A left press starts afresh, before the rail's own
                        // handler sees it: a release the window never heard
                        // (let go outside it, on some platforms) must not
                        // leave the next drag elsewhere moving this slider.
                        let lost = on_commit.clone();
                        window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && event.button == MouseButton::Left
                                && starting
                                    .update(cx, |d, _| d.take())
                                    .is_some_and(|drag| drag.sent.is_some())
                                && let Some(commit) = &lost
                            {
                                // The drag ended where the window did not
                                // hear it: what it reached is committed.
                                commit(&(), window, cx);
                            }
                        });
                        // In the capture phase, which runs in paint order:
                        // what is painted over the slider, such as a
                        // client-side window border, cannot stop it. A move
                        // that leaves the value where it was (past either
                        // end) is not passed on.
                        let tapped = on_change.clone();
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture
                                && event.pressed_button == Some(MouseButton::Left)
                                && let Some(drag) = *moving.read(cx)
                            {
                                // A touch moves nothing until it has gone
                                // sideways further than a finger wobbles: one
                                // landing here on its way to a swipe home
                                // must not seek. One that strays up or down
                                // first still drags once it goes sideways.
                                if drag.sent.is_none() && !drags(event.position - drag.from) {
                                    return;
                                }
                                let to = at(bounds, event.position);
                                if drag.sent != Some(to) {
                                    moving.update(cx, |d, _| {
                                        *d = Some(Drag {
                                            sent: Some(to),
                                            ..drag
                                        })
                                    });
                                    on_change(&to, window, cx);
                                }
                            }
                        });
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture || event.button != MouseButton::Left
                            {
                                return;
                            }
                            let Some(drag) = ending.update(cx, |d, _| d.take()) else {
                                return;
                            };
                            // A touch the system took away (a swipe home or
                            // to another app) changes nothing: a drag it cut
                            // short goes back to where it began.
                            if super::touch::touch_drag_cancelled(cx) {
                                if drag.sent.is_none() {
                                    return;
                                }
                                tapped(&drag.before, window, cx);
                            } else if drag.sent.is_none() {
                                // A tap, or a flick that lifted before any
                                // move was heard, sets the value where it
                                // lifted; a swipe up or down sets nothing.
                                let moved = event.position - drag.from;
                                if !taps(moved) && !drags(moved) {
                                    return;
                                }
                                tapped(&at(bounds, event.position), window, cx);
                            }
                            if let Some(on_commit) = &on_commit {
                                on_commit(&(), window, cx);
                            }
                        });
                    },
                )
                .absolute()
                .size_full(),
            )
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px((f32::from(height) - f32::from(HAIRLINE)) / 2.0))
                    .h(HAIRLINE)
                    .bg(rule)
                    .when(reach.is_some(), |d| d.opacity(REACH_DIM)),
            )
            .when_some(reach.clone().filter(|_| !SHADED), |rail, reach| {
                rail.child(
                    div()
                        .absolute()
                        .left_0()
                        .w(gpui::relative(reach.value().clamp(0.0, 1.0)))
                        .top(px((f32::from(height) - f32::from(HAIRLINE)) / 2.0))
                        .h(HAIRLINE)
                        .bg(rule),
                )
            })
            .when_some(reach.filter(|_| SHADED), |rail, reach| {
                rail.child(
                    canvas(
                        move |_, window, cx| {
                            let scale = window.scale_factor();
                            reach.style(&Style {
                                fill: f32::from(HAIRLINE) * scale,
                                thumb: 0.0,
                                inset: THUMB / 2.0 * scale,
                                fill_color: rule,
                                thumb_color: rule,
                            });
                            reach.0.attach(false, window, cx);
                            reach
                        },
                        |bounds, reach, window, _| reach.0.paint(&GLIDE, None, bounds, window),
                    )
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-THUMB / 2.0))
                    .right(px(-THUMB / 2.0)),
                )
            })
            .when(glide.is_none(), |rail| {
                rail.child(
                    div()
                        .absolute()
                        .left_0()
                        .w(gpui::relative(value))
                        .top(px((f32::from(height) - FILL) / 2.0))
                        .h(px(FILL))
                        .bg(look.accent.hsla()),
                )
            })
            .when(glide.is_none() && thumb, |rail| {
                rail.child(
                    div()
                        .absolute()
                        .left(gpui::relative(value))
                        .ml(px(-THUMB / 2.0))
                        .top(px((f32::from(height) - THUMB) / 2.0))
                        .size(px(THUMB))
                        .bg(thumb_ink),
                )
            })
            .when_some(glide, |rail, glide| {
                let (fill_color, thumb_color) = (look.accent.hsla(), thumb_ink);
                let program = if prism.is_some() {
                    &super::prism::PRISM_GLIDE
                } else {
                    &GLIDE
                };
                let brat = prism == Some(true);
                rail.child(
                    canvas(
                        move |_, window, cx| {
                            let scale = window.scale_factor();
                            glide.style(&Style {
                                fill: FILL * scale,
                                thumb: if thumb { THUMB * scale } else { 0.0 },
                                inset: THUMB / 2.0 * scale,
                                fill_color,
                                thumb_color,
                            });
                            glide.0.set(5, brat as u8 as f32);
                            glide.0.attach(false, window, cx);
                            glide
                        },
                        |bounds, glide, window, _| glide.0.paint(program, None, bounds, window),
                    )
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(px(-THUMB / 2.0))
                    .right(px(-THUMB / 2.0)),
                )
            });

        // The face is monospaced: a slot is so many of its characters.
        let slot = self.ends_width.map(|chars| {
            let text = window.text_system();
            let face = text.resolve_font(&font(crate::theme::FONT_FAMILY));
            let size = look.font_size(TypeRole::Fine);
            let advance = text
                .advance(face, size, '0')
                .map(|a| a.width)
                .unwrap_or(size * 0.6);
            advance * chars as f32
        });
        let end = |text: Option<SharedString>, high: bool| {
            text.map(|text| {
                div()
                    .flex_none()
                    .when_some(slot, |d, slot| {
                        d.w(slot).flex().when(high, |d| d.justify_end())
                    })
                    .text_role(TypeRole::Fine, &look)
                    .text_color(look.palette.muted.hsla())
                    .child(text)
            })
        };
        // A slider to a screen reader: the share as its value, said as the
        // value at the low end where there is one (the time played).
        let mut slider = accessible(
            div().id(self.id.clone()),
            gpui::Role::Slider,
            self.name.clone().or_else(|| super::spoken_id(&self.id)),
        )
        .aria_disabled(self.disabled)
        .aria_numeric_value(value as f64)
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(1.0)
        .aria_numeric_value_step(self.step as f64)
        .when_some(self.low.clone(), |d, low| d.aria_value(low))
        .relative()
        .flex()
        .items_center()
        .gap(look.space(Space::S));
        if self.disabled {
            slider = slider.opacity(DISABLED_OPACITY);
        } else if let Some(on_change) = self.on_change {
            let (down, key) = (on_change.clone(), on_change);
            let key_commit = self.on_commit;
            for (action, by) in [
                (gpui::AccessibleAction::Increment, self.step),
                (gpui::AccessibleAction::Decrement, -self.step),
            ] {
                let (set, commit) = (key.clone(), key_commit.clone());
                slider = slider.on_a11y_action(action, move |_, window, cx| {
                    set(&(value + by).clamp(0.0, 1.0), window, cx);
                    if let Some(commit) = &commit {
                        commit(&(), window, cx);
                    }
                });
            }
            let down_bounds = track_bounds.clone();
            let step = self.step;
            if look.touch {
                // In a touch window every press is taken for a finger, which
                // waits until it moves or lifts. It is taken over the room
                // around the rail too, as far as the ends' words, so the
                // thumb can be caught where it stands at either end.
                let (above, below) = self.touch_room;
                let beside = look.space(Space::S);
                rail = rail.child(
                    div()
                        .id(child(&self.id, "touch"))
                        .absolute()
                        .top(-above)
                        .bottom(-below)
                        .left(-beside)
                        .right(-beside)
                        .koan_touch_drag(&look)
                        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                            dragging.update(cx, |d, _| {
                                *d = Some(Drag {
                                    from: event.position,
                                    before: value,
                                    sent: None,
                                })
                            });
                        }),
                );
            } else {
                rail = rail.on_mouse_down(MouseButton::Left, move |event, window, cx| {
                    let to = at(*down_bounds.read(cx), event.position);
                    dragging.update(cx, |d, _| {
                        *d = Some(Drag {
                            from: event.position,
                            before: value,
                            sent: Some(to),
                        })
                    });
                    down(&to, window, cx);
                });
            }
            slider = track(slider, &state)
                .track_focus(&handle)
                .cursor_pointer()
                .on_key_down(move |event, window, cx| {
                    let to = match event.keystroke.key.as_str() {
                        "left" | "down" => value - step,
                        "right" | "up" => value + step,
                        _ => return,
                    };
                    cx.stop_propagation();
                    key(&to.clamp(0.0, 1.0), window, cx);
                    if let Some(commit) = &key_commit {
                        commit(&(), window, cx);
                    }
                });
        }
        slider
            .children(end(self.low, false))
            .child(rail)
            .children(end(self.high, true))
            .children(ring(&handle, &look, window))
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use gpui::{
        AnyWindowHandle, AppContext, Context, Entity, Modifiers, MouseDownEvent, PlatformInput,
        Render, StyleRefinement, TestAppContext, point,
    };

    use super::*;

    /// A glide brought to rest (a window hidden) and set the same anchor
    /// again as it shows runs on from it, rather than standing where it
    /// stopped.
    #[test]
    fn a_glide_at_rest_runs_on_when_moving_again() {
        let glide = Glide::new();
        let since = Animated::now();
        glide.set(0.25, 0.01, since);
        glide.set_moving(false);
        let later = Animated::now() + Duration::from_secs(10);
        let held = glide.0.at(0, later);
        glide.set(0.25, 0.01, since);
        glide.set_moving(true);
        assert!(
            glide.0.at(0, later) > held + 0.05,
            "it moves on from its anchor"
        );
        assert!(glide.known());
        glide.set_unknown();
        assert!(!glide.known());
    }

    /// A glide reckoned for a horizon rests where its rate takes it by then:
    /// a stalled download is never drawn as further on than that, and one
    /// reckoned to the end still runs there.
    /// A stalled download's glide rests past its horizon; the next report,
    /// short of that and at a new rate, never draws it further back.
    #[test]
    fn a_reckoned_glide_never_goes_back() {
        // The last report five seconds ago: rested long since.
        let since = Animated::now() - Duration::from_secs(5);
        let download = Glide::new();
        download.reckon_for(Duration::from_millis(500));
        download.set(0.4, 0.2, since);
        let rested = download.0.at(0, Animated::now());
        assert!((rested - 0.5).abs() < 0.01);
        // Bytes resume: a report a little short of the rest, slower.
        let resumed = Animated::now();
        download.set(0.45, 0.05, resumed);
        for ms in (0..2000).step_by(50) {
            let at = resumed + Duration::from_millis(ms);
            let drawn = download.0.at(0, at) + download.0.at(1, at);
            assert!(
                drawn >= rested - 1e-4,
                "{drawn} fell below {rested} at {ms} ms"
            );
        }
    }

    #[test]
    fn a_reckoned_glide_rests_at_its_horizon() {
        let since = Animated::now();
        let much_later = since + Duration::from_secs(60);
        let download = Glide::new();
        download.reckon_for(Duration::from_secs(2));
        download.set(0.4, 0.1, since);
        assert!((download.0.at(0, much_later) - 0.6).abs() < 0.01);
        let playhead = Glide::new();
        playhead.set(0.4, 0.1, since);
        assert!((playhead.0.at(0, much_later) - 1.0).abs() < 0.01);
    }

    /// An anchor arriving while an earlier correction is still easing out
    /// takes what is left of it into the new one: the fill does not step.
    #[test]
    fn a_new_anchor_keeps_a_correction_in_flight() {
        let glide = Glide::new();
        let shown = |glide: &Glide, at: Instant| glide.0.at(0, at) + glide.0.at(1, at);
        let rate = 0.05;
        let since = Animated::now();
        glide.set(0.25, rate, since);
        // A report a little behind the reckoning: eased into.
        glide.set(0.25 - 0.01, rate, since);
        assert!(glide.0.moving());
        // The same line reported again from a later moment, before the
        // correction has eased out.
        let at = Animated::now() + Duration::from_millis(50);
        let before = shown(&glide, at);
        let later = since + Duration::from_millis(20);
        glide.set(0.25 - 0.01 + rate * 0.02, rate, later);
        let after = shown(&glide, at);
        assert!(
            (after - before).abs() < 1e-4,
            "the fill stepped from {before} to {after}"
        );
    }

    struct Owner {
        value: f32,
    }

    impl Render for Owner {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let owner = cx.entity();
            div()
                .w_full()
                .h(px(60.))
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .child(
                            Slider::new("slider", self.value).on_change(move |value, _, cx| {
                                let value = *value;
                                owner.update(cx, |owner, cx| {
                                    owner.value = value;
                                    cx.notify();
                                })
                            }),
                        ),
                )
        }
    }

    struct Neighbour(Rc<Cell<usize>>);

    impl Render for Neighbour {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            self.0.set(self.0.get() + 1);
            div().size_full()
        }
    }

    struct Page {
        owner: Entity<Owner>,
        neighbour: Entity<Neighbour>,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .flex_col()
                .child(
                    self.owner
                        .clone()
                        .cached(StyleRefinement::default().w_full().h(px(60.))),
                )
                .child(
                    div().flex_1().child(
                        self.neighbour
                            .clone()
                            .cached(StyleRefinement::default().size_full()),
                    ),
                )
        }
    }

    fn down(x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseDown(MouseDownEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
            first_mouse: false,
        })
    }

    fn held(x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: point(px(x), px(y)),
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        })
    }

    fn up(x: f32, y: f32) -> PlatformInput {
        PlatformInput::MouseUp(MouseUpEvent {
            button: MouseButton::Left,
            position: point(px(x), px(y)),
            modifiers: Modifiers::default(),
            click_count: 1,
        })
    }

    /// Dispatches each event and draws after it, as the window would.
    fn send(cx: &mut TestAppContext, window: AnyWindowHandle, events: Vec<PlatformInput>) {
        cx.update_window(window, |_, window, cx| {
            for event in events {
                window.dispatch_event(event, cx);
                window.draw(cx).clear(cx);
            }
        })
        .unwrap();
    }

    /// A drag moves the slider and redraws its owner alone: the page around
    /// it replays. It ends when the button is let go, or, where the release
    /// never reached the window, at the next press.
    #[gpui::test]
    fn a_drag_redraws_only_the_slider(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::theme::init(cx);
        });
        let renders = Rc::new(Cell::new(0));
        let counted = renders.clone();
        let made = Rc::new(Cell::new(None));
        let held_owner = made.clone();
        let handle = cx.add_window(move |_, cx| {
            let slider = cx.new(|_| Owner { value: 0.1 });
            held_owner.set(Some(slider.clone()));
            Page {
                owner: slider,
                neighbour: cx.new(|_| Neighbour(counted)),
            }
        });
        let window: AnyWindowHandle = handle.into();
        let owner = made.take().unwrap();
        let value = |cx: &mut TestAppContext| cx.update(|cx| owner.read(cx).value);
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();
        send(
            cx,
            window,
            vec![
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: point(px(40.), px(30.)),
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                down(40., 30.),
            ],
        );

        renders.set(0);
        send(
            cx,
            window,
            (1..=20)
                .map(|step| held(40. + step as f32 * 30., 30.))
                .collect(),
        );
        let dragged = value(cx);
        assert!(dragged > 0.3, "the drag moved the slider, to {dragged}");
        assert_eq!(
            renders.get(),
            0,
            "the page beside the slider redrew during the drag"
        );

        // The release never reached the window; the next press is elsewhere,
        // and a drag from it leaves the slider where it was.
        send(cx, window, vec![down(300., 300.), held(100., 320.)]);
        assert_eq!(value(cx), dragged);

        // A drag on the slider, let go: a move with the button held again,
        // from a press the window did not see, leaves it where it was.
        send(
            cx,
            window,
            vec![down(100., 30.), held(200., 30.), up(200., 30.)],
        );
        let released = value(cx);
        assert!(released < dragged, "the second drag moved the slider back");
        send(cx, window, vec![held(500., 30.)]);
        assert_eq!(value(cx), released);
    }

    struct Touched {
        value: f32,
        commits: usize,
    }

    impl Render for Touched {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let (changed, committed) = (cx.entity(), cx.entity());
            div().w_full().h(px(60.)).flex().items_center().child(
                div().flex_1().child(
                    Slider::new("slider", self.value)
                        .compact()
                        .touch_room(px(12.), px(12.))
                        .on_change(move |value, _, cx| {
                            let value = *value;
                            changed.update(cx, |this, cx| {
                                this.value = value;
                                cx.notify();
                            })
                        })
                        .on_commit(move |_, _, cx| {
                            committed.update(cx, |this, cx| {
                                this.commits += 1;
                                cx.notify();
                            })
                        }),
                ),
            )
        }
    }

    fn touch(phase: gpui::TouchPhase, x: f32, y: f32) -> PlatformInput {
        PlatformInput::Touch(gpui::TouchEvent {
            id: gpui::TouchId(1),
            phase,
            position: point(px(x), px(y)),
            ..Default::default()
        })
    }

    /// A finger on the rail sets nothing as it lands. Taken away by the
    /// system (a swipe home) it sets and commits nothing; lifted in place it
    /// sets the value there; moved sideways it drags.
    #[gpui::test]
    fn a_touch_sets_the_value_only_once_it_drags_or_lifts(cx: &mut TestAppContext) {
        use gpui::TouchPhase::{Cancelled, Ended, Moved, Started};
        cx.update(|cx| {
            crate::theme::init(cx);
            crate::theme::KoanTheme::set_touch(true, cx);
        });
        let made = Rc::new(Cell::new(None));
        let held_owner = made.clone();
        let handle = cx.add_window(move |_, cx| {
            let owner = cx.new(|_| Touched {
                value: 0.1,
                commits: 0,
            });
            held_owner.set(Some(owner.clone()));
            Wrap(owner)
        });
        let window: AnyWindowHandle = handle.into();
        let owner = made.take().unwrap();
        let read = |cx: &mut TestAppContext| {
            cx.update(|cx| {
                let o = owner.read(cx);
                (o.value, o.commits)
            })
        };
        cx.update_window(window, |_, window, cx| window.draw(cx).clear(cx))
            .unwrap();

        send(
            cx,
            window,
            vec![
                touch(Started, 400., 30.),
                touch(Moved, 404., 30.),
                touch(Cancelled, 404., 30.),
            ],
        );
        assert_eq!(read(cx), (0.1, 0), "a cancelled touch set the slider");

        send(
            cx,
            window,
            vec![touch(Started, 400., 30.), touch(Ended, 400., 30.)],
        );
        let (tapped, commits) = read(cx);
        assert!(
            tapped > 0.15,
            "a tap set the value where it lifted, {tapped}"
        );
        assert_eq!(commits, 1);

        send(
            cx,
            window,
            vec![
                touch(Started, 400., 30.),
                touch(Moved, 300., 30.),
                touch(Moved, 200., 30.),
                touch(Ended, 200., 30.),
            ],
        );
        let (dragged, commits) = read(cx);
        assert!(dragged < tapped, "a sideways drag moved it back, {dragged}");
        assert_eq!(commits, 2);

        // A drag the system takes away goes back to where it began.
        send(
            cx,
            window,
            vec![
                touch(Started, 200., 30.),
                touch(Moved, 500., 30.),
                touch(Cancelled, 500., 30.),
            ],
        );
        assert_eq!(read(cx).0, dragged, "a cancelled drag stayed where it went");

        // A touch that goes up the screen first sets nothing as it lifts.
        let commits = read(cx).1;
        send(
            cx,
            window,
            vec![
                touch(Started, 600., 30.),
                touch(Moved, 602., 10.),
                touch(Moved, 603., 0.),
                touch(Ended, 603., 0.),
            ],
        );
        assert_eq!(
            read(cx),
            (dragged, commits),
            "a vertical swipe set the slider"
        );

        // One that strays up or down before it goes sideways still drags.
        send(
            cx,
            window,
            vec![
                touch(Started, 200., 30.),
                touch(Moved, 204., 42.),
                touch(Moved, 500., 42.),
                touch(Ended, 500., 42.),
            ],
        );
        let (strayed, commits) = read(cx);
        assert!(strayed > dragged, "a stray finger lost its drag");

        // So does one moving on a steep diagonal.
        send(
            cx,
            window,
            vec![
                touch(Started, 400., 30.),
                touch(Moved, 385., 50.),
                touch(Moved, 370., 65.),
                touch(Ended, 370., 65.),
            ],
        );
        let (diagonal, commits) = {
            let (value, now) = read(cx);
            assert_eq!(now, commits + 1, "a diagonal drag was not committed");
            (value, now)
        };
        assert!(diagonal < strayed, "a diagonal drag was lost");

        // Landing in the room above the rail takes it.
        send(
            cx,
            window,
            vec![touch(Started, 300., 10.), touch(Ended, 300., 10.)],
        );
        let (above, now) = read(cx);
        assert!(above < diagonal, "a tap above the rail was not taken");
        assert_eq!(now, commits + 1);

        // A tap over before any frame is drawn, and a flick likewise.
        for (to, moves) in [(600., false), (200., true)] {
            let (before, commits) = read(cx);
            let from = if moves { 400. } else { to };
            cx.update_window(window, |_, window, cx| {
                window.dispatch_event(touch(Started, from, 30.), cx);
                if moves {
                    window.dispatch_event(touch(Moved, to, 30.), cx);
                }
                window.dispatch_event(touch(Ended, to, 30.), cx);
                window.draw(cx).clear(cx);
            })
            .unwrap();
            let (after, now) = read(cx);
            assert_ne!(after, before, "a quick touch to {to} was lost");
            assert_eq!(now, commits + 1);
        }
    }

    struct Wrap(Entity<Touched>);

    impl Render for Wrap {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(self.0.clone())
        }
    }
}
