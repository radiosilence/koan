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
);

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
            div()
                .size_full()
                .child(RowList::new(&self.list, |ix, _, _| {
                    div()
                        .h(px(20.))
                        .child(format!("row {ix}"))
                        .into_any_element()
                }))
        }
    }

    /// Every range a list told, in order.
    type Told = Rc<RefCell<Vec<std::ops::Range<usize>>>>;

    /// A list of a hundred rows with a header, and every range it told.
    fn page(cx: &mut TestAppContext) -> (Entity<Page>, Told, &mut VisualTestContext) {
        cx.update(crate::theme::init);
        let told = Rc::new(RefCell::new(Vec::new()));
        let list = RowListState::new();
        list.set_lead(true, 100, RowKind::Line);
        let heard = told.clone();
        list.on_shown(move |shown, _, _| heard.borrow_mut().push(shown));
        assert!(list.shown().is_empty(), "nothing shown before a layout");
        let (page, cx) = cx.add_window_view(|_, _| Page { list });
        cx.run_until_parked();
        (page, told, cx)
    }

    /// The first layout tells the rows it shows: a page needs no wheel to
    /// learn which rows' artwork to ask for.
    #[gpui::test]
    fn the_first_layout_tells_the_rows_shown(cx: &mut TestAppContext) {
        let (page, told, cx) = page(cx);
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 0);
        assert!(last.len() > 1, "a screenful, not one row: {last:?}");
        page.read_with(cx, |p, _| assert_eq!(p.list.shown(), last));
    }

    /// A move by anything but the wheel is told too: a place restored, a
    /// scroll to the top on a rewind.
    #[gpui::test]
    fn a_move_without_the_wheel_is_told(cx: &mut TestAppContext) {
        let (page, told, cx) = page(cx);
        page.update(cx, |p, cx| {
            p.list.scroll_to(RowOffset {
                item_ix: 30,
                offset_in_item: Pixels::ZERO,
            });
            cx.notify();
        });
        cx.run_until_parked();
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 30, "the restored place: {last:?}");
        page.update(cx, |p, cx| {
            p.list.scroll_to_top();
            cx.notify();
        });
        cx.run_until_parked();
        let last = told.borrow().last().cloned().expect("told");
        assert_eq!(last.start, 0, "back to the top: {last:?}");
    }
}
