//! A record's cover, or an artist's pictures one at a time, as large as the window allows, over everything: what a
//! click on the sleeve of a record's page or the transport opens, or on a
//! picture on an artist's page. It belongs
//! to what was being looked at, so it is a layer over the window rather than
//! a window, and a click anywhere or Escape closes it.
//!
//! Among an artist's pictures the arrow keys, the controls at the window's
//! edges and a swipe move to the one before or after, and a swipe down closes.
//! Under a finger the picture goes where the finger does, the next one after it.
//!
//! A cover is decoded at the size it is drawn at, rounded up to a step of
//! 256 points, off the main thread,
//! by the sleeve cache every view shares; until it lands the record's
//! placeholder holds its place.

use std::rc::Rc;
use std::time::{Duration, Instant};

use koan_kit::app::platform::TouchPhase;
use koan_kit::app::*;
use koan_runtime::Picture;

use crate::components::{BarControl, Button, ButtonKind, CoverArt, Speed, Turning, Viewer};
use crate::covers::{self, CoversHandle};
use crate::pictures;
use crate::theme::{Icon, Look};

enum What {
    Cover {
        album: i64,
        detail: Option<SharedString>,
    },
    Pictures {
        all: Rc<[Picture]>,
        at: usize,
    },
}

/// How far a swipe goes before it turns to the next picture, or closes.
const TURN: f32 = 48.0;
const CLOSE: f32 = 90.0;
/// How much of the window's width a finger pulls a picture across for letting
/// go there to turn it.
const ACROSS: f32 = 0.3;
/// How fast one that lets go sooner turns it all the same, in points a second.
const FLICK: f32 = 300.0;

struct Showing {
    what: What,
    title: SharedString,
    /// Where the sleeve was tapped: the picture opens out of it.
    from: Option<Point<Pixels>>,
}

/// What the viewer shows, while it shows.
#[derive(Default)]
pub struct Artwork {
    showing: Option<Showing>,
    focus: Option<FocusHandle>,
    /// What held the keyboard before the viewer took it, given it back on
    /// closing.
    before: Option<FocusHandle>,
    swipe: Option<Swipe>,
    finger: Option<Finger>,
    turning: Turning,
    /// A picture let go: how many places on it is going, and what ends it.
    landing: Option<(isize, Task<()>)>,
}

/// A finger on the picture.
#[derive(Default)]
struct Finger {
    gone: Point<Pixels>,
    along: Speed,
    down: Speed,
}

/// The swipe of a trackpad under way.
struct Swipe {
    gone: Point<Pixels>,
    /// When it last moved. Linux says neither when a swipe starts nor when it
    /// ends, so one is over after `PAUSE` without a step.
    moved: Instant,
    /// It has done its one thing, however far it carries on.
    spent: bool,
}

const PAUSE: Duration = Duration::from_millis(200);

struct ArtworkHandle(Entity<Artwork>);

impl Global for ArtworkHandle {}

/// The viewer's state, made the first time it is wanted. Observed by the
/// shell, which draws the viewer over the window.
pub fn artwork(cx: &mut App) -> Entity<Artwork> {
    if let Some(handle) = cx.try_global::<ArtworkHandle>() {
        return handle.0.clone();
    }
    let entity = cx.new(|_| Artwork::default());
    cx.set_global(ArtworkHandle(entity.clone()));
    entity
}

/// Opens the viewer on `album`'s cover, taking the keyboard so Escape
/// closes it.
pub fn show(
    album: i64,
    title: impl Into<SharedString>,
    detail: Option<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    open(What::Cover { album, detail }, title.into(), window, cx);
}

/// Opens the viewer on the picture at `at` among `all`, of `title`.
pub fn show_pictures(
    all: Rc<[Picture]>,
    at: usize,
    title: impl Into<SharedString>,
    window: &mut Window,
    cx: &mut App,
) {
    if at < all.len() {
        open(What::Pictures { all, at }, title.into(), window, cx);
    }
}

fn open(what: What, title: SharedString, window: &mut Window, cx: &mut App) {
    let before = window.focused(cx);
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    let from = Look::of(window, cx).touch.then(|| window.mouse_position());
    let_go(cx);
    artwork(cx).update(cx, |a, cx| {
        a.showing = Some(Showing { what, title, from });
        a.focus = Some(focus);
        a.swipe = None;
        a.still();
        // Opened again over itself, it keeps what it first took over.
        if a.before.is_none() {
            a.before = before;
        }
        cx.notify();
    });
}

fn hide(window: &mut Window, cx: &mut App) {
    if let Some(before) = close(cx) {
        window.focus(&before, cx);
    }
}

/// Closes the viewer, and lets go of what it showed. Returns what held the
/// keyboard before it.
pub fn close(cx: &mut App) -> Option<FocusHandle> {
    let before = artwork(cx).update(cx, |a, cx| {
        a.showing.take()?;
        a.swipe = None;
        a.still();
        a.focus = None;
        cx.notify();
        a.before.take()
    });
    let_go(cx);
    before
}

/// What the viewer showed is no longer kept for it.
fn let_go(cx: &mut App) {
    covers::viewer_closed(cx);
    let viewer = artwork(cx).entity_id();
    pictures::release(viewer, cx);
}

impl Artwork {
    /// Nothing holds or moves the picture. The tracks are new ones: the old
    /// stand where the last picture went until the next frame.
    fn still(&mut self) {
        self.finger = None;
        self.turning = Turning::default();
        self.landing = None;
    }

    fn count(&self) -> usize {
        match &self.showing {
            Some(Showing {
                what: What::Pictures { all, .. },
                ..
            }) => all.len(),
            _ => 0,
        }
    }

    /// Whether the pictures to either side are to be drawn.
    fn moves(&self) -> bool {
        self.landing.is_some()
            || self
                .finger
                .as_ref()
                .is_some_and(|f| f.gone.x != Pixels::ZERO)
    }
}

/// To the picture `by` places on, round from the last to the first, and past
/// any that one let go is still going to.
fn turn(by: isize, cx: &mut App) {
    artwork(cx).update(cx, |a, cx| {
        let by = by + a.landing.take().map_or(0, |(by, _)| by);
        a.still();
        let Some(Showing {
            what: What::Pictures { all, at },
            ..
        }) = &mut a.showing
        else {
            return;
        };
        *at = beside(*at, by, all.len());
        cx.notify();
    });
}

fn beside(at: usize, by: isize, len: usize) -> usize {
    (at as isize + by).rem_euclid(len.max(1) as isize) as usize
}

/// How many places on a finger that let go turns the pictures: it went `across`
/// widths of the window and `speed` points a second, to the right.
fn turned(across: f32, speed: f32) -> isize {
    if across.abs() < ACROSS && (speed.abs() < FLICK || speed * across <= 0.0) {
        0
    } else if across < 0.0 {
        1
    } else {
        -1
    }
}

/// The picture follows the finger, and goes on to the next or back into place
/// as it lets go.
fn fingered(e: &ScrollEvent, window: &mut Window, cx: &mut App) {
    if e.touch_phase == TouchPhase::Started {
        // A finger landing on one still moving puts it where it was going.
        turn(0, cx);
    }
    let width = f32::from(window.viewport_size().width).max(1.0);
    let step = e
        .delta
        .pixel_delta(window.line_height(), window.viewport_size());
    let closes = artwork(cx).update(cx, |a, cx| {
        if e.touch_phase == TouchPhase::Started {
            a.finger = Some(Finger::default());
        }
        let moved = a.moves();
        let turns = a.count() > 1;
        let finger = a.finger.as_mut()?;
        finger.gone.y += step.y;
        finger.down.step(step.y.into());
        if turns {
            finger.gone.x += step.x;
            finger.along.step(step.x.into());
        }
        let across = f32::from(finger.gone.x) / width;
        let down = f32::from(finger.gone.y);
        let (speed, falling) = (finger.along.get(), finger.down.get());
        let by = match e.touch_phase {
            TouchPhase::Started | TouchPhase::Moved => {
                a.turning.follow(across);
                if !moved && a.moves() {
                    cx.notify();
                }
                return None;
            }
            TouchPhase::Ended => turned(across, speed),
            TouchPhase::Cancelled => 0,
        };
        a.finger = None;
        if across != 0.0 {
            let length = a.turning.release(-by as f32, speed / width, cx);
            let lands = cx.spawn(async move |_, cx| {
                cx.background_executor().timer(length).await;
                cx.update(|cx| turn(0, cx));
            });
            a.landing = Some((by, lands));
            cx.notify();
        }
        let flicked = down > 0.0 && falling > FLICK;
        (e.touch_phase == TouchPhase::Ended && (down > CLOSE || flicked)).then_some(())
    });
    if matches!(e.touch_phase, TouchPhase::Ended | TouchPhase::Cancelled) {
        // No fling: the picture lands by itself.
        window.end_touch_scroll();
    }
    if closes.is_some() {
        hide(window, cx);
    }
}

fn swiped(e: &ScrollEvent, window: &mut Window, cx: &mut App) {
    if e.source == ScrollSource::Touch {
        return fingered(e, window, cx);
    }
    // A wheel's notches are no swipe.
    if !e.delta.precise() {
        return;
    }
    let step = e
        .delta
        .pixel_delta(window.line_height(), window.viewport_size());
    let gone = artwork(cx).update(cx, |a, _| {
        let now = Instant::now();
        let under_way = a.swipe.take().filter(|s| {
            e.touch_phase != TouchPhase::Started && now.duration_since(s.moved) < PAUSE
        });
        let mut swipe = under_way.unwrap_or(Swipe {
            gone: Point::default(),
            moved: now,
            spent: false,
        });
        swipe.gone += step;
        swipe.moved = now;
        let (x, y) = (f32::from(swipe.gone.x), f32::from(swipe.gone.y));
        let far = (x.abs() > TURN && x.abs() > y.abs()) || (y > CLOSE && y > x.abs());
        let done = far && !swipe.spent;
        swipe.spent |= far;
        a.swipe = Some(swipe);
        done.then_some((x, y))
    });
    match gone {
        Some((x, y)) if x.abs() > y.abs() => turn(if x < 0.0 { 1 } else { -1 }, cx),
        Some(_) => hide(window, cx),
        None => {}
    }
}

/// Whether the viewer shows: the shell redraws for a sleeve landing only
/// then.
pub fn is_showing(cx: &mut App) -> bool {
    artwork(cx).read(cx).showing.is_some()
}

/// The sleeve cache the viewer's picture lands in, for the shell to observe.
pub fn sleeves(cx: &App) -> Entity<covers::Covers> {
    cx.global::<CoversHandle>().0.clone()
}

/// The viewer, for the shell to draw over the window while it shows.
pub fn overlay(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let entity = artwork(cx);
    let (what, title, from, focus, turning) = {
        let a = entity.read(cx);
        let s = a.showing.as_ref()?;
        let what = match &s.what {
            What::Cover { album, detail } => What::Cover {
                album: *album,
                detail: detail.clone(),
            },
            What::Pictures { all, at } => What::Pictures {
                all: all.clone(),
                at: *at,
            },
        };
        let turning = a.moves().then(|| a.turning.clone());
        (what, s.title.clone(), s.from, a.focus.clone(), turning)
    };
    let look = Look::of(window, cx);
    let viewer = match what {
        What::Cover { album, detail } => {
            // Decoded in steps of 256 points, so a window being resized asks
            // for a new size, and a new decode, only now and then; the viewer
            // scales it.
            let side = Viewer::side(window.viewport_size(), &look);
            let decoded = Pixels::from((f32::from(side) / 256.0).ceil() * 256.0);
            let art = covers::viewed(album, decoded, window.scale_factor(), cx);
            let viewer = Viewer::new("artwork-viewer", art, title);
            match detail {
                Some(detail) => viewer.detail(detail),
                None => viewer,
            }
        }
        What::Pictures { all, at } => pictured(&all, at, title, turning, &look, cx)?,
    };
    let viewer = viewer
        .from_point(from)
        .on_scroll(swiped)
        .on_click(|_, window, cx| hide(window, cx));
    Some(
        div()
            .absolute()
            .inset_0()
            .when_some(focus, |d, focus| d.track_focus(&focus))
            .on_key_down(|e: &KeyDownEvent, window, cx| {
                match e.keystroke.key.as_str() {
                    "escape" => hide(window, cx),
                    "left" => turn(-1, cx),
                    "right" | "space" => turn(1, cx),
                    _ => return,
                }
                cx.stop_propagation();
            })
            .child(viewer)
            .into_any_element(),
    )
}

fn pictured(
    all: &[Picture],
    at: usize,
    title: SharedString,
    turning: Option<Turning>,
    look: &Look,
    cx: &mut App,
) -> Option<Viewer> {
    if at >= all.len() {
        return None;
    }
    // Either side is fetched ahead, so turning shows it at once. Before the
    // one shown, which the cache then lets go last.
    let turns: &[isize] = if all.len() > 1 { &[-1, 1] } else { &[] };
    let near = turns.iter().map(|by| beside(at, *by, all.len()));
    let near: Vec<i64> = near.chain([at]).map(|at| all[at].id).collect();
    let viewer = artwork(cx).entity_id();
    pictures::show(viewer, near.iter().copied(), near.iter().copied(), cx);
    for by in turns {
        if let Some(next) = all.get(beside(at, *by, all.len())) {
            pictures::art(next.id, true, cx);
        }
    }
    let viewer = one(all, at, title.clone(), cx);
    let viewer = match turning {
        Some(turning) => {
            let mut beside = |by| one(all, beside(at, by, all.len()), title.clone(), cx);
            let (before, after) = (beside(-1), beside(1));
            viewer.turning(&turning, before, after)
        }
        None => viewer,
    };
    // A phone turns with a swipe, and has no room beside the picture.
    if all.len() < 2 || look.compact {
        return Some(viewer);
    }
    let control = |id: &'static str, icon, word: &'static str, by| {
        BarControl::new(id, icon, word, format!("{word} picture")).on_click(move |_, _, cx| {
            cx.stop_propagation();
            turn(by, cx);
        })
    };
    Some(viewer.sides(
        control("picture-previous", Icon::Back, "previous", -1),
        control("picture-next", Icon::Forward, "next", 1),
    ))
}

/// The picture at `at`, with what is said and can be done under it.
fn one(all: &[Picture], at: usize, title: SharedString, cx: &mut App) -> Viewer {
    let picture = &all[at];
    let small = |id, cx: &mut App| pictures::art(id, false, cx);
    // The small one, already here from the page, stands in for the whole.
    let whole = pictures::art(picture.id, true, cx);
    // Without a width from the source, the picture itself says.
    let widest = picture
        .width
        .map(|w| w as f32)
        .or(pictures::pixels(&whole).map(|(w, _)| w));
    let art = match whole {
        whole @ CoverArt::Image(_) => whole,
        CoverArt::Missing => small(picture.id, cx),
        waiting => match small(picture.id, cx) {
            here @ CoverArt::Image(_) => here,
            _ => waiting,
        },
    };
    let aspect = pictures::pixels(&art)
        .map(|(w, h)| w / h)
        .or(picture.aspect)
        .unwrap_or(1.0);
    let url = picture.url.clone();
    let mut detail = picture.credit.clone();
    if all.len() > 1 {
        detail = format!("{} of {} · {detail}", at + 1, all.len());
    }
    Viewer::new("picture-viewer", art, title)
        .aspect(aspect)
        // A point to a pixel at most: small old photographs stay small.
        .when_some(widest, |d, widest| d.widest(Pixels::from(widest)))
        .detail(detail)
        .foot(
            Button::new("picture-source", ButtonKind::Compact)
                .icon(Icon::OpenExternal)
                .label("original")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    cx.open_url(&url);
                }),
        )
}

#[cfg(test)]
mod tests {
    use koan_kit::app::test::{TestAppContext, VisualTestContext};
    // A finger and a trackpad to try it with, which no component makes.
    use koan_kit::raw::{ScrollDelta, TouchEvent, TouchId, point};

    use super::*;

    struct Over;

    impl Render for Over {
        fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div().size_full().children(overlay(window, cx))
        }
    }

    fn picture(id: i64) -> Picture {
        Picture {
            id,
            url: format!("https://pictures.invalid/{id}"),
            width: Some(800),
            aspect: Some(1.5),
            heading: false,
            credit: "A. Person".into(),
        }
    }

    fn opened(cx: &mut TestAppContext) -> VisualTestContext {
        cx.update(|cx| {
            koan_kit::theme::init(cx);
            crate::pictures::none_there([1, 2, 3], cx);
        });
        let (_, mut cx) = cx.add_window_view(|_, _| Over);
        cx.update(|window, cx| {
            show_pictures([1, 2, 3].map(picture).into(), 0, "Low", window, cx);
            window.refresh();
        });
        cx.run_until_parked_with_frame();
        cx
    }

    fn at(cx: &mut VisualTestContext) -> Option<usize> {
        cx.update(|_, cx| match &artwork(cx).read(cx).showing.as_ref()?.what {
            What::Pictures { at, .. } => Some(*at),
            What::Cover { .. } => None,
        })
    }

    /// A finger from the middle of the window, across it and down it by those
    /// parts of its size.
    fn swipe(across: f32, down: f32, cx: &mut VisualTestContext) {
        let size = cx.update(|window, _| window.viewport_size());
        let mut position = point(size.width / 2., size.height / 2.);
        let mut touch = |phase, position| {
            cx.simulate_event(TouchEvent {
                id: TouchId(1),
                phase,
                position,
                ..Default::default()
            });
        };
        touch(TouchPhase::Started, position);
        for _ in 0..8 {
            position += point(size.width * across / 8., size.height * down / 8.);
            touch(TouchPhase::Moved, position);
        }
        touch(TouchPhase::Ended, position);
    }

    fn land(cx: &mut VisualTestContext) {
        cx.advance_clock(Duration::from_secs(2));
        cx.run_until_parked_with_frame();
    }

    #[koan_kit::app::test::test]
    fn a_finger_turns_the_pictures(cx: &mut TestAppContext) {
        let cx = &mut opened(cx);
        swipe(-0.45, 0.0, cx);
        land(cx);
        assert_eq!(at(cx), Some(1), "to the left is on");
        swipe(0.45, 0.0, cx);
        land(cx);
        assert_eq!(at(cx), Some(0), "to the right is back");
        assert!(cx.update(|_, cx| !artwork(cx).read(cx).moves()), "at rest");
    }

    #[koan_kit::app::test::test]
    fn a_viewer_closed_with_its_window_keeps_no_pictures(cx: &mut TestAppContext) {
        let cx = &mut opened(cx);
        let shows = |cx: &mut App| {
            let viewer = artwork(cx).entity_id();
            pictures::shown_by(viewer, cx)
        };
        assert!(cx.update(|_, cx| shows(cx)));
        cx.update(|_, cx| close(cx));
        assert!(!cx.update(|_, cx| shows(cx)));
        assert_eq!(at(cx), None);
    }

    /// A second swipe before the first has landed goes on from where that was
    /// going.
    #[koan_kit::app::test::test]
    fn two_quick_swipes_turn_two(cx: &mut TestAppContext) {
        let cx = &mut opened(cx);
        swipe(-0.45, 0.0, cx);
        swipe(-0.45, 0.0, cx);
        land(cx);
        assert_eq!(at(cx), Some(2));
    }

    /// A trackpad sends one swipe as many steps, and it turns one picture
    /// however far it goes.
    #[koan_kit::app::test::test]
    fn a_long_trackpad_swipe_turns_one(cx: &mut TestAppContext) {
        let cx = &mut opened(cx);
        let size = cx.update(|window, _| window.viewport_size());
        let position = point(size.width / 2., size.height / 2.);
        for step in 0..10 {
            cx.simulate_event(ScrollEvent {
                position,
                delta: ScrollDelta::Pixels(point(Pixels::from(-25.0), Pixels::ZERO)),
                touch_phase: if step == 0 {
                    TouchPhase::Started
                } else {
                    TouchPhase::Moved
                },
                source: ScrollSource::Pointer,
                ..Default::default()
            });
        }
        assert_eq!(at(cx), Some(1));
    }

    #[koan_kit::app::test::test]
    fn a_swipe_down_closes(cx: &mut TestAppContext) {
        let cx = &mut opened(cx);
        swipe(0.0, 0.4, cx);
        land(cx);
        assert_eq!(at(cx), None);
    }

    #[test]
    fn a_finger_that_let_go_turns_far_or_fast() {
        assert_eq!(turned(-0.4, 0.0), 1);
        assert_eq!(turned(0.4, 0.0), -1);
        assert_eq!(turned(-0.1, 0.0), 0, "neither");
        assert_eq!(turned(-0.1, -400.0), 1, "a flick");
        assert_eq!(turned(-0.1, 400.0), 0, "flicked back into place");
    }

    #[test]
    fn pictures_go_round() {
        assert_eq!(beside(0, -1, 3), 2);
        assert_eq!(beside(2, 1, 3), 0);
        assert_eq!(beside(0, 1, 1), 0);
    }
}
