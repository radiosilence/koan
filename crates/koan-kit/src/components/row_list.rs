//! A long list of rows of differing heights, the queue's and a playlist's:
//! only the rows on screen are made, each measured as it is drawn, with the
//! kōan scrollbar over the list's edge. The state is the page's to keep, so
//! its place survives the page drawing again; rows not yet measured are
//! guessed at from their kind, which sizes the scrollbar from the first
//! frame.

use super::Scrollbar;
use gpui::prelude::FluentBuilder;
use gpui::*;

use super::{RowKind, RowMetrics};

/// A place in the list: the row at the top and how far into it.
pub use gpui::ListOffset as RowOffset;

/// The list's place and measurements, kept by the page across frames.
///
/// The list may lead with one item before its rows, a page's header that
/// scrolls with them (`RowList::lead`); row indices count the rows alone.
#[derive(Clone)]
pub struct RowListState(
    ListState,
    std::rc::Rc<std::cell::Cell<usize>>,
    /// A row to centre when the list next draws (`centre`).
    std::rc::Rc<std::cell::Cell<Option<usize>>>,
    /// Told the rows on screen each time the list is laid out (`on_shown`).
    std::rc::Rc<std::cell::RefCell<Option<Shown>>>,
    /// The text size the rows were measured at, in hundredths (`at_text_scale`).
    std::rc::Rc<std::cell::Cell<Option<u32>>>,
    /// The drag held over the list (`scroll_under_drag`).
    std::rc::Rc<std::cell::RefCell<Held>>,
);

/// How near the edge of what shows of a list a drag is held for the list to
/// scroll under it, and how fast it goes with the drag at the edge or past
/// it, in points a second: slower the further in, by the square.
const EDGE: Pixels = px(72.);
const FASTEST: f32 = 1000.;

/// The drag held over a list or a `ScrollArea`, and its scroll under it.
#[derive(Default)]
pub(super) struct Held {
    /// Where the drag stands, and the page it scrolls the list from.
    at: Point<Pixels>,
    page: Bounds<Pixels>,
    /// Whether the drag under way has been heard of, and the height it was
    /// lifted at, while it has not left the edge it was lifted in.
    heard: bool,
    lifted: Option<Pixels>,
    /// A step of the scroll is waiting on the next frame.
    pub(super) stepping: bool,
    /// The list has been drawn since the last step.
    pub(super) drawn: bool,
    /// What the bar and the foot cover of the list, and the view it is in,
    /// as last drawn.
    covered: (Pixels, Pixels),
    pub(super) view: Option<EntityId>,
}

/// How far a step takes the rows at `speed`, a frame after `last`. A frame
/// that took long moves them no further than a few would, so they never jump
/// past the finger.
pub(super) fn step(speed: f32, last: std::time::Instant, now: std::time::Instant) -> Pixels {
    let length = (now - last).min(std::time::Duration::from_millis(50));
    px(speed * length.as_secs_f32())
}

impl Held {
    /// Drawn in `view`, with `covered` of it under the bar and the foot.
    pub(super) fn draws(&mut self, covered: (Pixels, Pixels), view: EntityId, cx: &App) {
        (self.covered, self.view, self.drawn) = (covered, Some(view), true);
        if !cx.has_active_drag() {
            (self.heard, self.lifted) = (false, None);
        }
    }

    pub(super) fn at(&self) -> Point<Pixels> {
        self.at
    }

    /// How fast the list `area` scrolls under the drag, in points a second
    /// down the rows; zero away from its edges, and outside the page. What
    /// stands above or below the list on its page is past its edge.
    pub(super) fn speed(&self, area: Bounds<Pixels>) -> f32 {
        if !self.page.contains(&self.at) {
            return 0.0;
        }
        let y = self.at.y;
        let (top, foot) = self.shows(area);
        let edge = EDGE.min((foot - top) / 4.);
        // A row lifted within an edge scrolls the list once it is carried
        // on toward that edge, not by being picked up there.
        let above = self.lifted.map_or(top + edge, |at| at.min(top + edge));
        let below = self.lifted.map_or(foot - edge, |at| at.max(foot - edge));
        let share = |past: Pixels, room: Pixels| (past / room.max(px(16.))).clamp(0.0, 1.0);
        if y < above {
            -FASTEST * share(above - y, above - top).powi(2)
        } else if y > below {
            FASTEST * share(y - below, foot - below).powi(2)
        } else {
            0.0
        }
    }

    /// The heights between which `area` shows, clear of the bar and foot.
    fn shows(&self, area: Bounds<Pixels>) -> (Pixels, Pixels) {
        (area.top() + self.covered.0, area.bottom() - self.covered.1)
    }

    /// The drag moved to `at`, over or outside `page`.
    pub(super) fn moved(&mut self, at: Point<Pixels>, page: Bounds<Pixels>, area: Bounds<Pixels>) {
        (self.at, self.page) = (at, page);
        if !std::mem::replace(&mut self.heard, true) {
            self.lifted = page.contains(&at).then_some(at.y);
        }
        let (top, foot) = self.shows(area);
        let edge = EDGE.min((foot - top) / 4.);
        if at.y > top + edge && at.y < foot - edge {
            self.lifted = None;
        }
    }
}

/// Told the rows on screen.
type Shown = Box<dyn Fn(std::ops::Range<usize>, &mut Window, &mut App)>;

impl Default for RowListState {
    fn default() -> Self {
        Self::new()
    }
}

impl RowListState {
    /// A list at its top with no rows yet.
    pub fn new() -> Self {
        // How far past the screen rows are made ahead of a scroll.
        Self(
            ListState::new(0, ListAlignment::Top, px(400.)),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
    }

    /// How many items lead the rows: one with a header, none without.
    fn lead(&self) -> usize {
        self.1.get()
    }

    /// Whether the list leads with a header. Rows are re-measured.
    pub fn set_lead(&self, lead: bool, count: usize, kind: RowKind) {
        if self.lead() != lead as usize {
            self.1.set(lead as usize);
            self.reset(count, kind);
        }
    }

    /// `count` rows, none measured, each guessed at as `kind`. The place is
    /// kept as far as the new rows reach.
    pub fn reset(&self, count: usize, kind: RowKind) {
        self.0
            .reset_with_uniform_height(count + self.lead(), RowMetrics::estimate(kind));
    }

    /// Rows `range` to be measured again as they are next drawn, where what
    /// they hold has changed height: a listing's rows arriving where blank
    /// ones stood. The place is kept.
    pub fn remeasure(&self, range: std::ops::Range<usize>) {
        if range.is_empty() {
            return;
        }
        let lead = self.lead();
        self.0.remeasure_items(range.start + lead..range.end + lead);
    }

    /// Every row measured again as it is next drawn: the text size changed,
    /// and with it how many lines a title takes.
    pub fn remeasure_all(&self) {
        self.0.remeasure();
    }

    /// The rows are drawn at text size `scale` (the look's `scale.text`):
    /// every row is measured again where it changed since the last call, as
    /// a wrapping title takes another number of lines. Called each frame.
    pub fn at_text_scale(&self, scale: f32) {
        let size = (scale * 100.0).round() as u32;
        if self.4.replace(Some(size)).is_some_and(|was| was != size) {
            self.remeasure_all();
        }
    }

    /// The list's height on screen as of its last layout: nothing before it
    /// is first drawn.
    pub fn viewport_height(&self) -> Pixels {
        self.0.viewport_bounds().size.height
    }

    /// The rows on screen as of the list's last layout, however it got
    /// there: a wheel, the scrollbar, the keys, a restored place. Empty
    /// before the list is first laid out.
    pub fn shown(&self) -> std::ops::Range<usize> {
        let lead = self.lead();
        let bottom = self.0.viewport_bounds().bottom();
        let first = self.0.logical_scroll_top().item_ix;
        let mut end = first;
        while end < self.0.item_count() {
            match self.0.bounds_for_item(end) {
                Some(b) if b.top() < bottom => end += 1,
                _ => break,
            }
        }
        first.saturating_sub(lead)..end.saturating_sub(lead)
    }

    /// Whether any of the leading header shows below the bar drawn over the
    /// list, as of its last layout: what a toolbar repeats of a header, it
    /// repeats once this is false. A list not yet laid out shows it.
    pub fn lead_shown(&self) -> bool {
        let bar = self.0.viewport_bounds().top() + self.5.borrow().covered.0;
        self.lead() > 0
            && match self.0.bounds_for_item(0) {
                Some(header) => header.bottom() > bar,
                None => self.0.logical_scroll_top().item_ix == 0,
            }
    }

    /// The row at the top; within the leading header, the first row.
    pub fn top(&self) -> RowOffset {
        let top = self.0.logical_scroll_top();
        match top.item_ix.checked_sub(self.lead()) {
            Some(item_ix) => RowOffset { item_ix, ..top },
            None => RowOffset::default(),
        }
    }

    /// Scrolls to `at`, a row and an offset into it.
    pub fn scroll_to(&self, at: RowOffset) {
        if at == RowOffset::default() {
            return self.scroll_to_top();
        }
        self.0.scroll_to(RowOffset {
            item_ix: at.item_ix + self.lead(),
            ..at
        });
    }

    /// Scrolls to the first row.
    pub fn scroll_to_top(&self) {
        self.0.scroll_to(RowOffset::default());
    }

    /// Scrolls as little as shows row `ix` whole.
    pub fn reveal(&self, ix: usize) {
        self.0.scroll_to_reveal_item(ix + self.lead());
    }

    /// Scrolls row `ix` to the middle of what shows of the list between the
    /// bar and the foot drawn over it, as far as the list's ends allow. Done
    /// as the list next draws, which knows those insets.
    pub fn centre(&self, ix: usize) {
        self.2.set(Some(ix));
    }

    fn apply_centre(&self, bar: Pixels, foot: Pixels) {
        let Some(ix) = self.2.take() else {
            return;
        };
        let item_ix = ix + self.lead();
        self.0.scroll_to(RowOffset {
            item_ix,
            offset_in_item: Pixels::ZERO,
        });
        let row = self
            .0
            .bounds_for_item(item_ix)
            .map_or(Pixels::ZERO, |b| b.size.height);
        let shown = self.0.viewport_bounds().size.height - bar - foot;
        self.0
            .scroll_by(-(bar + (shown - row).max(Pixels::ZERO) / 2.));
    }

    /// Scrolls the neighbour of row `ix` a screen reader is heading for on
    /// screen, since only rows drawn are in the accessibility tree
    /// (`reveal_around_list`).
    pub fn reveal_around(&self, ix: usize) {
        super::lists::reveal_around_list(&self.0, ix + self.lead());
    }

    /// Where row `ix` was laid out last frame, in the window: for a row
    /// past the viewport's edge, outside it. `None` for a row the list has
    /// not laid out.
    pub fn row_bounds(&self, ix: usize) -> Option<Bounds<Pixels>> {
        self.0.bounds_for_item(ix + self.lead())
    }

    /// The gap between `rows` rows that something let go at height `y` in
    /// the window lands in: before the row there in its upper half, after it
    /// in its lower, the first above them all and the last below. A height
    /// past what shows of the list, over the bar, the foot or what stands
    /// above or below it, is the nearest that shows. `None` while no row
    /// there is laid out.
    pub fn gap_at(&self, y: Pixels, rows: usize) -> Option<usize> {
        let last = rows.checked_sub(1)?;
        let (top, foot) = self.5.borrow().shows(self.0.viewport_bounds());
        let y = y.min(foot).max(top);
        if self.row_bounds(0).is_some_and(|b| y < b.top()) {
            return Some(0);
        }
        if self.row_bounds(last).is_some_and(|b| y >= b.bottom()) {
            return Some(rows);
        }
        self.shown().find_map(|ix| {
            let b = self.row_bounds(ix)?;
            (y >= b.top() && y <= b.bottom()).then(|| ix + usize::from(y > b.center().y))
        })
    }

    /// Hears that a drag the list takes has moved to `at`, over or outside
    /// the list's `page`. While it is held near the list's top or foot, or
    /// past them on the page, the list scrolls under it, a step a frame and
    /// faster the nearer the edge, until the drag moves away or ends, or the
    /// rows run out. `scrolled` is told where the drag stands each time the
    /// rows under it have moved: a finger held still sends no moves.
    pub fn scroll_under_drag(
        &self,
        at: Point<Pixels>,
        page: Bounds<Pixels>,
        scrolled: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) {
        let area = self.0.viewport_bounds();
        let mut held = self.5.borrow_mut();
        held.moved(at, page, area);
        if held.stepping || held.speed(area) == 0.0 {
            return;
        }
        held.stepping = true;
        drop(held);
        let began = cx.background_executor().now();
        self.step_next_frame(None, began, scrolled, window);
    }

    /// The next step of a scroll under a drag. `from` is where the list
    /// stood before the last step, which it still does at its end.
    fn step_next_frame(
        &self,
        from: Option<RowOffset>,
        last: std::time::Instant,
        scrolled: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static,
        window: &Window,
    ) {
        let this = self.clone();
        window.on_next_frame(move |window, cx| {
            this.5.borrow_mut().stepping = false;
            if !cx.has_active_drag() {
                return;
            }
            let stands = this.0.logical_scroll_top();
            let (at, speed, drawn) = {
                let held = this.5.borrow();
                (held.at, held.speed(this.0.viewport_bounds()), held.drawn)
            };
            // At its end, or off screen, where no layout holds it to its end.
            if from.is_some() && (from == Some(stands) || !drawn) {
                return;
            }
            // Moved off the page, a drag has no place in it to be told.
            if from.is_some() && this.5.borrow().page.contains(&at) {
                scrolled(at, window, cx);
            }
            if speed == 0.0 {
                return;
            }
            let now = cx.background_executor().now();
            this.0.scroll_by(step(speed, last, now));
            let view = {
                let mut held = this.5.borrow_mut();
                (held.stepping, held.drawn) = (true, false);
                held.view
            };
            if let Some(view) = view {
                cx.notify(view);
            }
            this.step_next_frame(Some(stands), now, scrolled, window);
        });
    }

    /// Told the rows on screen each time the list is laid out, however
    /// they moved: a wheel, the scrollbar, the keys, a
    /// revealed row, a restored place.
    pub fn on_shown(&self, f: impl Fn(std::ops::Range<usize>, &mut Window, &mut App) + 'static) {
        *self.3.borrow_mut() = Some(Box::new(f));
    }

    /// Called as the list scrolls, with the first row on screen. The list's
    /// own state is held while it runs, so it reads the page, not the list.
    pub fn on_scroll(&self, f: impl Fn(usize, &mut Window, &mut App) + 'static) {
        let lead = self.1.clone();
        self.0
            .set_scroll_handler(move |event: &ListScrollEvent, window, cx| {
                f(
                    event.visible_range.start.saturating_sub(lead.get()),
                    window,
                    cx,
                )
            });
    }
}

/// Makes row `ix` as it comes on screen.
type MakeRow = Box<dyn FnMut(usize, &mut Window, &mut App) -> AnyElement>;

/// A long list of rows of differing heights, made only while on screen and
/// measured as drawn, under the kōan scrollbar.
#[derive(IntoElement)]
pub struct RowList {
    state: RowListState,
    row: MakeRow,
    lead: Option<MakeLead>,
    name: Option<SharedString>,
    under_bar: bool,
    under_foot: bool,
    follow: Option<super::CursorSpot>,
}

/// Makes the item leading the rows.
type MakeLead = Box<dyn FnMut(&mut Window, &mut App) -> AnyElement>;

impl RowList {
    /// `row` makes row `ix` as it comes on screen.
    pub fn new(
        state: &RowListState,
        row: impl FnMut(usize, &mut Window, &mut App) -> AnyElement + 'static,
    ) -> Self {
        Self {
            state: state.clone(),
            row: Box::new(row),
            lead: None,
            name: None,
            under_bar: false,
            under_foot: false,
            follow: None,
        }
    }

    /// An item before the rows that scrolls with them: a page's header,
    /// which then passes under the bar with the rows rather than holding
    /// them below a line. The state must have been told (`RowListState::set_lead`).
    pub fn lead(mut self, lead: impl FnMut(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        self.lead = Some(Box::new(lead));
        self
    }

    /// A page's list that scrolls under a phone's bar and its foot: its
    /// leading item starts the bar's height down (`bar_inset`), its last row
    /// ends the foot's height up (`foot_inset`), and the rows pass under both
    /// as it scrolls. The state must lead (`RowListState::set_lead`).
    pub fn under_bar(mut self) -> Self {
        self.under_bar = true;
        self.under_foot = true;
        self
    }

    /// A list under a header that holds it clear of the bar: its rows pass
    /// under the phone's foot alone (`foot_inset`).
    pub fn under_foot(mut self) -> Self {
        self.under_foot = true;
        self
    }

    /// A list with something below it on its page that takes the foot's room
    /// itself, a `SelectionBar`: nothing is drawn over its last rows, so it
    /// leaves no room for the foot at its end.
    pub fn clear_of_foot(mut self) -> Self {
        self.under_foot = false;
        self
    }

    /// Holds the keyboard cursor at `spot` clear of the bar and the foot the
    /// rows pass under as the keys move it (`keep_clear`).
    pub fn follow(mut self, spot: &super::CursorSpot) -> Self {
        self.follow = Some(spot.clone());
        self
    }

    /// What the list is of, for a screen reader: "queue", a playlist's name.
    pub fn named(mut self, name: impl Into<SharedString>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl RenderOnce for RowList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let under_bar = if self.under_bar {
            super::bar_inset(window, cx)
        } else {
            Pixels::ZERO
        };
        let under_foot = if self.under_foot {
            super::foot_inset(window, cx)
        } else {
            Pixels::ZERO
        };
        self.state.apply_centre(under_bar, under_foot);
        self.state
            .5
            .borrow_mut()
            .draws((under_bar, under_foot), window.current_view(), cx);
        super::accessible(div().id("row-list"), gpui::Role::List, self.name)
            .relative()
            .size_full()
            .child({
                let (mut row, mut lead) = (self.row, self.lead);
                let leads = self.state.lead();
                list(self.state.0.clone(), move |ix, window, cx| {
                    match (ix.checked_sub(leads), lead.as_mut()) {
                        (None, Some(lead)) => div()
                            .pt(under_bar)
                            .child(lead(window, cx))
                            .into_any_element(),
                        (None, None) => div().pt(under_bar).into_any_element(),
                        (Some(ix), _) => row(ix, window, cx),
                    }
                })
                .size_full()
                // A list lays its rows out over its bottom padding as it
                // scrolls, and ends its last row above it.
                .pb(under_foot)
            })
            .child({
                // Laid out after the list: the rows it now shows.
                let state = self.state.clone();
                canvas(
                    move |_, window, cx| {
                        if let Some(f) = state.3.borrow().as_ref() {
                            f(state.shown(), window, cx);
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_0()
            })
            .when_some(self.follow, |d, spot| {
                d.child(super::keep_clear(&spot, &self.state.0))
            })
            .child(
                Scrollbar::vertical(&self.state.0)
                    .when(self.under_bar, Scrollbar::under_bar)
                    .when(self.under_foot, Scrollbar::under_foot),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use gpui::{TestAppContext, VisualTestContext};

    use super::*;
    // `gpui::*` brings GPUI's `test` attribute, which would expand its own
    // `#[test]` into itself.
    use core::prelude::v1::test;

    struct Page {
        list: RowListState,
    }

    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(
                RowList::new(&self.list, |ix, _, _| {
                    div()
                        .h(px(20.))
                        .child(format!("row {ix}"))
                        .into_any_element()
                })
                .lead(|_, _| div().h(px(40.)).child("header").into_any_element()),
            )
        }
    }

    /// Every range a list told, in order.
    type Told = Rc<RefCell<Vec<std::ops::Range<usize>>>>;

    /// A list of a hundred rows with a header, and every range it told.
    fn page(cx: &mut TestAppContext) -> (Entity<Page>, Told, VisualTestContext) {
        cx.update(crate::theme::init);
        let told = Rc::new(RefCell::new(Vec::new()));
        let list = RowListState::new();
        list.set_lead(true, 100, RowKind::Line);
        let heard = told.clone();
        list.on_shown(move |shown, _, _| heard.borrow_mut().push(shown));
        assert!(list.shown().is_empty(), "nothing shown before a layout");
        let (page, cx) = cx.add_window_view(|_, _| Page { list });
        cx.run_until_parked_with_frame();
        (page, told, cx)
    }

    /// The first layout tells the rows it shows: a page needs no wheel to
    /// learn which rows' artwork to ask for.
    #[gpui::test]
    fn the_first_layout_tells_the_rows_shown(cx: &mut TestAppContext) {
        let (page, told, ref mut cx) = page(cx);
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 0);
        assert!(last.len() > 1, "a screenful, not one row: {last:?}");
        page.read_with(cx, |p, _| assert_eq!(p.list.shown(), last));
    }

    /// The header shows until it has scrolled away, and again at the top.
    #[gpui::test]
    fn the_header_shows_until_it_scrolls_away(cx: &mut TestAppContext) {
        let (page, _, ref mut cx) = page(cx);
        page.read_with(cx, |p, _| assert!(p.list.lead_shown(), "at the top"));
        let to = |item_ix, offset_in_item, cx: &mut VisualTestContext| {
            page.update(cx, |p, cx| {
                p.list.scroll_to(RowOffset {
                    item_ix,
                    offset_in_item,
                });
                cx.notify();
            });
            cx.run_until_parked_with_frame();
            page.read_with(cx, |p, _| p.list.lead_shown())
        };
        assert!(!to(30, px(0.), cx), "scrolled away");
        assert!(to(0, px(0.), cx), "back at the top");
        assert!(!to(0, px(1.), cx), "just past it");
    }

    /// A move by anything but the wheel is told too: a place restored, a
    /// scroll to the top on a rewind.
    #[gpui::test]
    fn a_move_without_the_wheel_is_told(cx: &mut TestAppContext) {
        let (page, told, ref mut cx) = page(cx);
        page.update(cx, |p, cx| {
            p.list.scroll_to(RowOffset {
                item_ix: 30,
                offset_in_item: Pixels::ZERO,
            });
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 30, "the restored place: {last:?}");
        page.update(cx, |p, cx| {
            p.list.scroll_to_top();
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 0, "back to the top: {last:?}");
    }

    /// What a test drags.
    struct Lifted;

    impl Render for Lifted {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }

    /// A page whose list's rows are dragged within it, a shell's foot over
    /// its end, beside something that is not the page.
    struct Reordered {
        list: RowListState,
        rows: usize,
        gap: Option<usize>,
        dropped: Option<usize>,
        /// How many times the rows were told to have moved under the drag.
        told: usize,
        /// The page is off screen, another in its place.
        away: bool,
        /// Something stands below the list on its page, above the foot.
        picking: bool,
    }

    const ROWS: usize = 200;
    const TALL: f32 = 20.;
    /// The foot's height, and that of what stands above it while picking.
    const FOOT: f32 = 100.;
    const PICKS: f32 = 60.;
    /// The page's width.
    const WIDE: f32 = 300.;

    impl Render for Reordered {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let page = div()
                .w(px(WIDE))
                .h_full()
                .flex()
                .flex_col()
                .on_drag_move::<Lifted>(cx.listener(
                    |this, e: &DragMoveEvent<Lifted>, window, cx| {
                        let at = e.event.position;
                        let rows = this.rows;
                        this.gap = e
                            .bounds
                            .contains(&at)
                            .then(|| this.list.gap_at(at.y, rows))
                            .flatten();
                        let view = cx.weak_entity();
                        this.list.scroll_under_drag(
                            at,
                            e.bounds,
                            move |at, _, cx| {
                                view.update(cx, |this, _| {
                                    this.told += 1;
                                    this.gap = this.list.gap_at(at.y, rows);
                                })
                                .ok();
                            },
                            window,
                            cx,
                        );
                    },
                ))
                .on_drop(cx.listener(|this, _: &Lifted, _, _| this.dropped = this.gap))
                .child(
                    div().flex_1().min_h_0().child(
                        RowList::new(&self.list, |ix, _, _| {
                            div()
                                .id(ix)
                                .h(px(TALL))
                                .w_full()
                                .on_drag(Lifted, |_, _, _, cx| cx.new(|_| Lifted))
                                .into_any_element()
                        })
                        .under_foot()
                        .when(self.picking, RowList::clear_of_foot),
                    ),
                )
                .when(self.picking, |d| d.child(div().h(px(PICKS + FOOT))));
            div()
                .size_full()
                .when(!self.away, |d| d.child(page))
                .child(super::super::over_pages(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .right_0()
                        .h(px(FOOT))
                        .child(super::super::foot_probe()),
                    cx,
                ))
        }
    }

    fn reordered(rows: usize, cx: &mut TestAppContext) -> (Entity<Reordered>, VisualTestContext) {
        cx.update(crate::theme::init);
        let list = RowListState::new();
        list.reset(rows, RowKind::Line);
        let (page, mut cx) = cx.add_window_view(|_, _| Reordered {
            list,
            rows,
            gap: None,
            dropped: None,
            told: 0,
            away: false,
            picking: false,
        });
        cx.run_until_parked_with_frame();
        // The foot's height reaches the page by the next frame.
        frames(2, &mut cx);
        (page, cx)
    }

    /// The height the foot starts at.
    fn foot(cx: &mut VisualTestContext) -> Pixels {
        cx.update(|window, _| window.viewport_size().height) - px(FOOT)
    }

    fn touch(phase: TouchPhase, y: Pixels, cx: &mut VisualTestContext) {
        touch_at(phase, point(px(100.), y), cx);
    }

    fn touch_at(phase: TouchPhase, position: Point<Pixels>, cx: &mut VisualTestContext) {
        cx.simulate_event(TouchEvent {
            id: TouchId(1),
            position,
            phase,
            ..Default::default()
        });
        frames(1, cx);
    }

    /// A row lifted from the middle of the screen, clear of both ends.
    fn lift(cx: &mut VisualTestContext) {
        hold(px(110.), cx);
        touch(TouchPhase::Moved, px(200.), cx);
        assert!(cx.update(|_, cx| cx.has_active_drag()), "the row lifted");
    }

    /// A finger resting on the row at `y` until the row can lift.
    fn hold(y: Pixels, cx: &mut VisualTestContext) {
        touch(TouchPhase::Started, y, cx);
        cx.advance_clock(std::time::Duration::from_millis(600));
        cx.run_until_parked_with_frame();
    }

    /// `count` of the display's frames; how many had been asked for.
    fn frames(count: usize, cx: &mut VisualTestContext) -> usize {
        (0..count)
            .filter(|_| crate::components::testing::frame(std::time::Duration::from_millis(16), cx))
            .count()
    }

    fn top(page: &Entity<Reordered>, cx: &mut VisualTestContext) -> usize {
        page.read_with(cx, |p, _| p.list.top().item_ix)
    }

    /// A row carried to the foot and held still there scrolls the list
    /// under it, long after the row it was lifted from has gone, and lands
    /// in the gap then under the finger.
    #[gpui::test]
    fn a_row_held_at_the_foot_scrolls_the_list(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        lift(cx);
        frames(3, cx);
        assert_eq!(frames(3, cx), 0, "nothing scrolls away from the ends");
        assert_eq!(top(&page, cx), 0);

        touch(TouchPhase::Moved, foot - px(5.), cx);
        frames(60, cx);
        let scrolled = top(&page, cx);
        assert!(scrolled > 20, "{scrolled}");
        let under = page.read_with(cx, |p, _| p.list.gap_at(foot - px(5.), ROWS));
        assert!(
            page.read_with(cx, |p, _| p.gap)
                .zip(under)
                .is_some_and(|(gap, under)| gap.abs_diff(under) <= 1),
            "the gap follows the rows"
        );

        // Moved away it stops, and asks for no more frames.
        touch(TouchPhase::Moved, px(200.), cx);
        frames(2, cx);
        let stopped = top(&page, cx);
        assert_eq!(frames(5, cx), 0);
        assert_eq!(top(&page, cx), stopped);

        let gap = page.read_with(cx, |p, _| p.gap);
        assert!(gap.is_some_and(|gap| gap > scrolled), "{gap:?}");
        touch(TouchPhase::Ended, px(200.), cx);
        assert_eq!(page.read_with(cx, |p, _| p.dropped), gap);
    }

    /// At the list's end a drag still held there scrolls nothing, asks for
    /// no frames, and lands after the last row; the way up is the same.
    #[gpui::test]
    fn a_row_held_past_the_last_row_stops_there(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        lift(cx);
        touch(TouchPhase::Moved, foot - px(1.), cx);
        frames(600, cx);
        assert_eq!(frames(5, cx), 0, "still asking for frames at the end");
        assert_eq!(page.read_with(cx, |p, _| p.list.shown().end), ROWS);
        assert_eq!(page.read_with(cx, |p, _| p.gap), Some(ROWS));

        touch(TouchPhase::Moved, px(1.), cx);
        frames(600, cx);
        assert_eq!(frames(5, cx), 0, "still asking for frames at the top");
        assert_eq!(top(&page, cx), 0);
        assert_eq!(page.read_with(cx, |p, _| p.gap), Some(0));
    }

    /// A row lifted near the foot stays under the finger until it is
    /// carried on toward the foot.
    #[gpui::test]
    fn a_row_lifted_at_the_foot_waits_to_be_carried_on(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        hold(foot - px(50.), cx);
        touch(TouchPhase::Moved, foot - px(62.), cx);
        assert!(cx.update(|_, cx| cx.has_active_drag()), "the row lifted");
        frames(30, cx);
        assert_eq!(top(&page, cx), 0);
        touch(TouchPhase::Moved, foot - px(10.), cx);
        frames(30, cx);
        assert!(top(&page, cx) > 0);
    }

    /// Held over the foot, where a thumb at the end of a page is, a row goes
    /// on scrolling the list, its gap among the rows that show, and lands
    /// there when it is let go.
    #[gpui::test]
    fn a_row_let_go_over_the_foot_lands_at_its_gap(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        lift(cx);
        touch(TouchPhase::Moved, foot + px(FOOT / 2.), cx);
        frames(30, cx);
        assert!(top(&page, cx) > 10, "{}", top(&page, cx));
        let gap = page.read_with(cx, |p, _| p.gap).expect("a gap");
        let before = page.read_with(cx, |p, _| p.list.row_bounds(gap - 1));
        assert!(before.is_some_and(|row| row.top() < foot), "{before:?}");
        touch(TouchPhase::Ended, foot + px(FOOT / 2.), cx);
        // The list has a frame to move on in before the finger lifts.
        let dropped = page.read_with(cx, |p, _| p.dropped).expect("a drop");
        assert!(dropped.abs_diff(gap) <= 1, "{dropped} for {gap}");
    }

    /// Held where the last row that shows ends, a drag lands after it.
    #[gpui::test]
    fn a_row_ending_at_the_edge_has_a_gap_after_it(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        let (row, gap) = page.read_with(cx, |p, _| {
            let ends = |ix: &usize| p.list.row_bounds(*ix).is_some_and(|b| b.bottom() == foot);
            (p.list.shown().find(ends), p.list.gap_at(foot, ROWS))
        });
        assert_eq!(gap, row.map(|ix| ix + 1));
        assert!(gap.is_some());
    }

    /// The foot takes the pointer from the page again once nothing is
    /// dragged.
    #[gpui::test]
    fn the_foot_blocks_a_press_with_nothing_dragged(cx: &mut TestAppContext) {
        let (_, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        hold(foot + px(FOOT / 2.), cx);
        touch(TouchPhase::Moved, px(200.), cx);
        assert!(!cx.update(|_, cx| cx.has_active_drag()));
    }

    /// With the selection bar below the list, its rows down to the bar take
    /// a drop without running away, and over the bar the drag keeps a gap.
    #[gpui::test]
    fn a_row_over_what_stands_below_the_list_keeps_its_gap(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        page.update(cx, |p, cx| {
            p.picking = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let end = foot(cx) - px(PICKS);
        lift(cx);
        touch(TouchPhase::Moved, end - EDGE - px(4.), cx);
        frames(10, cx);
        assert_eq!(top(&page, cx), 0, "scrolled away from its end");

        touch(TouchPhase::Moved, end + px(PICKS / 2.), cx);
        frames(30, cx);
        assert!(top(&page, cx) > 10, "{}", top(&page, cx));
        let gap = page.read_with(cx, |p, _| p.gap).expect("a gap");
        assert!(gap < ROWS / 2, "{gap}: the end of the list");
        touch(TouchPhase::Ended, end + px(PICKS / 2.), cx);
        // The list has a frame to move on in before the finger lifts.
        let dropped = page.read_with(cx, |p, _| p.dropped).expect("a drop");
        assert!(dropped.abs_diff(gap) <= 1, "{dropped} for {gap}");
    }

    /// Carried off its page while the list scrolls, a drag leaves no gap
    /// behind, and the list stops.
    #[gpui::test]
    fn a_row_carried_off_its_page_has_no_gap(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        lift(cx);
        touch(TouchPhase::Moved, foot - px(5.), cx);
        frames(10, cx);
        assert!(top(&page, cx) > 0);
        touch_at(TouchPhase::Moved, point(px(WIDE + 50.), foot - px(5.)), cx);
        frames(2, cx);
        let stopped = top(&page, cx);
        assert_eq!(frames(5, cx), 0);
        assert_eq!(top(&page, cx), stopped);
        assert_eq!(page.read_with(cx, |p, _| p.gap), None);
    }

    /// A list with nowhere to scroll tells of no move: the queue stops
    /// following what plays only when its rows are carried off.
    #[gpui::test]
    fn a_list_that_fits_tells_of_no_move(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(12, cx);
        let foot = foot(cx);
        lift(cx);
        touch(TouchPhase::Moved, foot - px(5.), cx);
        frames(10, cx);
        assert_eq!(frames(5, cx), 0);
        assert_eq!(page.read_with(cx, |p, _| p.told), 0);
        assert_eq!(page.read_with(cx, |p, _| p.gap), Some(12));
    }

    /// A list whose page is put away with a drag held at its foot stays
    /// where it was.
    #[gpui::test]
    fn a_list_off_screen_stops_scrolling(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let foot = foot(cx);
        lift(cx);
        touch(TouchPhase::Moved, foot - px(5.), cx);
        frames(10, cx);
        page.update(cx, |p, cx| {
            p.away = true;
            cx.notify();
        });
        cx.run_until_parked_with_frame();
        let left = top(&page, cx);
        frames(60, cx);
        assert_eq!(frames(5, cx), 0, "still asking for frames off screen");
        assert!(top(&page, cx) <= left + 1, "{left} to {}", top(&page, cx));
    }

    /// The blank above the first row is the start and below the last the
    /// end; over a row, its upper half is before it and its lower after.
    #[gpui::test]
    fn a_gap_is_told_by_height(cx: &mut TestAppContext) {
        let (page, ref mut cx) = reordered(ROWS, cx);
        let gap = |y: f32, rows: usize, cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| p.list.gap_at(px(y), rows))
        };
        assert_eq!(gap(-5., ROWS, cx), Some(0));
        assert_eq!(gap(2. * TALL + 4., ROWS, cx), Some(2));
        assert_eq!(gap(2. * TALL + 14., ROWS, cx), Some(3));
        assert_eq!(gap(5. * TALL + 4., 5, cx), Some(5));
        assert_eq!(gap(10., 0, cx), None);
    }
}
