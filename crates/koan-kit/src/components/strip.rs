//! Pictures in one row that scrolls sideways, under a heading whose arrows
//! turn it a page at a time: more of them than a page has room for, none of
//! them needed to read it. The row runs out to the page's edges, so a tile
//! leaves by them. Up and down stay the page's.
//!
//! Its owner may have it move along by itself (`StripState::drift`), one
//! tile at a time with a rest between, so nothing is drawn while it stands.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::*;
use gpui::*;

use super::{Button, ButtonKind, RowMetrics, SectionHeading};
use crate::theme::{Icon, KoanTheme, Look, Motion};

/// How long the move takes when the row moves itself: slow enough to be
/// watched rather than noticed.
const DRIFT: Duration = Duration::from_millis(900);

/// Where a strip stands, kept by the page that draws it.
#[derive(Clone, Default)]
pub struct StripState(Rc<Kept>);

#[derive(Default)]
struct Kept {
    scroll: ScrollHandle,
    view: Cell<Option<EntityId>>,
    /// From one tile's edge to the next one's, and how far the row scrolls.
    pitch: Cell<f32>,
    end: Cell<f32>,
    /// The pointer is over it.
    held: Cell<bool>,
    /// Where it last left itself. Anywhere else, a hand has moved it, and it
    /// is left alone from then on.
    left_at: Cell<f32>,
    back: Cell<bool>,
    /// Counts the moves begun, so that a new one ends the last.
    moves: Cell<u64>,
}

impl StripState {
    /// How long the row rests between moves of its own.
    pub const RESTS: Duration = Duration::from_secs(5);

    fn at(&self) -> f32 {
        -f32::from(self.0.scroll.offset().x)
    }

    fn put(&self, at: f32) {
        let y = self.0.scroll.offset().y;
        self.0.scroll.set_offset(point(px(-at), y));
    }

    /// Moves one tile along, turning round at the ends. Does nothing while
    /// the pointer is over the row, once it has been moved by hand, or under
    /// Reduce Motion. Called every `RESTS` while the row is on screen.
    pub fn drift(&self, window: &mut Window, cx: &mut App) {
        let kept = &self.0;
        let (at, end) = (self.at(), kept.end.get());
        if kept.held.get()
            || end <= 0.0
            || (at - kept.left_at.get()).abs() > 1.0
            || !KoanTheme::motion_allowed(cx)
        {
            return;
        }
        if at >= end - 1.0 {
            kept.back.set(true);
        } else if at <= 1.0 {
            kept.back.set(false);
        }
        let to = turned(at, kept.pitch.get(), 1, end, !kept.back.get());
        kept.left_at.set(to);
        self.glide(to, DRIFT, window, cx);
    }

    /// Eases the row from where it stands to `to`, unless it is moved
    /// otherwise on the way.
    fn glide(&self, to: f32, over: Duration, window: &mut Window, cx: &mut App) {
        let from = self.at();
        self.0.moves.set(self.0.moves.get() + 1);
        if !KoanTheme::motion_allowed(cx) {
            self.put(to);
            self.redraw(cx);
            return;
        }
        let glide = Glide {
            state: self.clone(),
            ends: (from, to),
            over,
            began: Instant::now(),
            of: self.0.moves.get(),
        };
        glide.step(from, window);
        self.redraw(cx);
    }

    fn redraw(&self, cx: &mut App) {
        if let Some(view) = self.0.view.get() {
            cx.notify(view);
        }
    }
}

struct Glide {
    state: StripState,
    ends: (f32, f32),
    over: Duration,
    began: Instant,
    of: u64,
}

impl Glide {
    fn step(self, was: f32, window: &mut Window) {
        window.on_next_frame(move |window, cx| {
            let state = &self.state;
            if state.0.moves.get() != self.of || (state.at() - was).abs() > 1.0 {
                return;
            }
            let t = (self.began.elapsed().as_secs_f32() / self.over.as_secs_f32()).min(1.0);
            let (from, to) = self.ends;
            let at = from + (to - from) * Motion::quick_out(t);
            state.put(at);
            state.redraw(cx);
            if t < 1.0 {
                self.step(at, window);
            }
        });
    }
}

/// Where a turn leaves the row: `by` whole tiles on, or back, and never past
/// either end.
fn turned(at: f32, pitch: f32, by: usize, end: f32, forward: bool) -> f32 {
    let first = (at / pitch.max(1.0)).round();
    let by = by.max(1) as f32;
    let first = if forward { first + by } else { first - by };
    (first * pitch).clamp(0.0, end.max(0.0))
}

type Tile = Box<dyn Fn(usize, bool, &mut Window, &mut App) -> AnyElement>;

/// The row and its heading, inside a page's margins.
#[derive(IntoElement)]
pub struct Strip {
    id: ElementId,
    title: SharedString,
    state: StripState,
    side: Pixels,
    gap: Pixels,
    columns: usize,
    count: usize,
    tile: Tile,
}

impl Strip {
    /// `columns` tiles `side` wide and `gap` apart fill the page inside its
    /// margins, as its grid's do. `tile` draws one of `count`, told whether it
    /// is within a page of being seen: one that is not need fetch nothing.
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        state: &StripState,
        (side, gap, columns): (Pixels, Pixels, usize),
        count: usize,
        tile: impl Fn(usize, bool, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            state: state.clone(),
            side,
            gap,
            columns: columns.max(1),
            count,
            tile: Box::new(tile),
        }
    }
}

impl RenderOnce for Strip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let look = Look::of(window, cx);
        let margin = RowMetrics::page_margin(&look);
        let (gap, columns) = (f32::from(self.gap), self.columns);
        let pitch = f32::from(self.side) + gap;
        let room = pitch * columns as f32 - gap;
        let end = pitch * self.count as f32 - gap - room;
        let kept = &self.state.0;
        kept.view.set(Some(window.current_view()));
        kept.pitch.set(pitch);
        kept.end.set(end);
        let at = self.state.at();
        let near = (at - room)..(at + room * 2.0);
        let tiles: Vec<AnyElement> = (0..self.count)
            .map(|ix| {
                let tile = (self.tile)(ix, near.contains(&(pitch * ix as f32)), window, cx);
                div()
                    .flex_none()
                    .w(self.side)
                    .child(tile)
                    .into_any_element()
            })
            .collect();
        let mut row = div()
            .id("strip-row")
            .mx(-margin)
            .overflow_x_scroll()
            .track_scroll(&kept.scroll)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .w(px(room + end.max(0.0)) + margin * 2.0)
                    .px(margin)
                    .gap(self.gap)
                    .children(tiles),
            );
        row.style().restrict_scroll_to_axis = Some(true);
        let arrow = |id, icon, help, forward: bool| {
            let state = self.state.clone();
            let spent = if forward { at >= end - 1.0 } else { at <= 1.0 };
            Button::new(id, ButtonKind::Toolbar)
                .icon(icon)
                .help(help)
                .disabled(spent)
                .on_click(move |_, window, cx| {
                    let to = turned(state.at(), pitch, columns, end, forward);
                    state.glide(to, Motion::NORMAL, window, cx);
                })
        };
        let mut heading = SectionHeading::new(self.title);
        // A finger needs no arrows.
        if end > 0.0 && !look.touch {
            heading = heading
                .trailing(arrow("strip-back", Icon::Back, "back", false))
                .trailing(arrow("strip-on", Icon::Forward, "more", true));
        }
        let state = self.state.clone();
        div()
            .id(self.id)
            .w_full()
            .on_hover(move |over, _, _| state.0.held.set(*over))
            .child(heading)
            .child(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::prelude::v1::test;

    #[test]
    fn a_turn_lands_on_a_tile_and_stops_at_the_ends() {
        assert_eq!(turned(0.0, 100.0, 4, 1000.0, true), 400.0);
        assert_eq!(turned(430.0, 100.0, 4, 1000.0, true), 800.0);
        assert_eq!(turned(800.0, 100.0, 4, 1000.0, true), 1000.0);
        assert_eq!(turned(300.0, 100.0, 4, 1000.0, false), 0.0);
        assert_eq!(turned(0.0, 100.0, 1, -50.0, true), 0.0);
    }
}
