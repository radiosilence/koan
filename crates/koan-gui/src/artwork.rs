//! A record's cover, or an artist's pictures one at a time, as large as the window allows, over everything: what a
//! click on the sleeve of a record's page or the transport opens, or on a
//! picture on an artist's page. It belongs
//! to what was being looked at, so it is a layer over the window rather than
//! a window, and a click anywhere or Escape closes it.
//!
//! Among an artist's pictures the arrow keys, the controls at the window's
//! edges and a swipe move to the one before or after, and a swipe down closes.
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

use crate::components::{BarControl, Button, ButtonKind, CoverArt, Viewer};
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
}

/// The swipe under way.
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
    artwork(cx).update(cx, |a, cx| {
        a.showing = Some(Showing { what, title, from });
        a.focus = Some(focus);
        a.swipe = None;
        // Opened again over itself, it keeps what it first took over.
        if a.before.is_none() {
            a.before = before;
        }
        cx.notify();
    });
}

fn hide(window: &mut Window, cx: &mut App) {
    let before = artwork(cx).update(cx, |a, cx| {
        a.showing.take()?;
        a.focus = None;
        cx.notify();
        a.before.take()
    });
    if let Some(before) = before {
        window.focus(&before, cx);
    }
}

/// To the picture `by` places on, round from the last to the first.
fn turn(by: isize, cx: &mut App) {
    artwork(cx).update(cx, |a, cx| {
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

fn swiped(e: &ScrollEvent, window: &mut Window, cx: &mut App) {
    // A wheel's notches are no swipe.
    if !e.delta.precise() {
        return;
    }
    let step = e.delta.pixel_delta(window.line_height());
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
    let (what, title, from, focus) = {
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
        (what, s.title.clone(), s.from, a.focus.clone())
    };
    let look = Look::of(window, cx);
    let viewer = match what {
        What::Cover { album, detail } => {
            // Decoded in steps of 256 points, so a window being resized asks
            // for a new size, and a new decode, only now and then; the viewer
            // scales it.
            let side = Viewer::side(window.viewport_size(), &look);
            let decoded = Pixels::from((f32::from(side) / 256.0).ceil() * 256.0);
            let art = covers::art(Some(album), decoded, window.scale_factor(), cx);
            let viewer = Viewer::new("artwork-viewer", art, title);
            match detail {
                Some(detail) => viewer.detail(detail),
                None => viewer,
            }
        }
        What::Pictures { all, at } => pictured(&all, at, title, &look, window, cx)?,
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
    look: &Look,
    window: &mut Window,
    cx: &mut App,
) -> Option<Viewer> {
    let picture = all.get(at)?;
    let viewport = window.viewport_size();
    let small = |id, cx: &mut App| pictures::art(id, false, cx);
    // Either side is fetched ahead, so turning shows it at once. Before the
    // one shown, which the cache then lets go last.
    let turns: &[isize] = if all.len() > 1 { &[-1, 1] } else { &[] };
    for by in turns {
        if let Some(next) = all.get(beside(at, *by, all.len())) {
            pictures::art(next.id, true, cx);
        }
    }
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
    let viewer = Viewer::new("picture-viewer", art, title)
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
        );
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

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn pictures_go_round() {
        assert_eq!(beside(0, -1, 3), 2);
        assert_eq!(beside(2, 1, 3), 0);
        assert_eq!(beside(0, 1, 1), 0);
    }
}
