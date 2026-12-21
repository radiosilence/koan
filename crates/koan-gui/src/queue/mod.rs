//! The queue: the main stage, grouped by record.
//!
//! The view outlives page switches (the shell holds it for the life of the
//! window), so its selection and scroll position survive a visit elsewhere.
//! Rows are laid out again only when the queue is sent whole; a patch (a
//! track change, a download landing) redraws the rows on screen, which read
//! their item as it is now. A patch never changes a row's height or place, so
//! the list keeps its measurements across one.

pub mod rows;

use std::collections::{HashMap, HashSet};

use koan_kit::app::*;
use koan_runtime::{CreditPart, EntryStatus, QueueItem, QueueLock};

use crate::components::Text;
use crate::components::{
    Availability, AvailabilityMark, Button, ButtonKind, Cover, DragChip, EmptyState, INSERTION,
    IconToggle, KoanContextMenu, Menu, MenuEntry, MenuPanel, MenuRow, Page, PageHeader, RowKind,
    RowList, RowListState, RowMetrics, RowOffset, SelectionBar, TableRow, ToolbarButton,
    ToolbarGroup, ToolbarMenu, ToolbarSelection,
};
use crate::covers::{self, CoversHandle};
use crate::engine::{command, engine};
use crate::library::drag::{Playable, PlayableDrag, PlaylistDrag};
use crate::library::feed::Feed;
use crate::library::{Lib, actions};
use crate::links::{self, names};
use crate::mirror::{Mirror, Queue};
use crate::navigator::{Navigator, Route};
use crate::paint::Paint;
use crate::platform::actions::{
    ClearSelection, Delete, EndOfQueue, Redo, SelectAll, TopOfQueue, Undo,
};
use crate::platform::drop;
use crate::theme::Tone;
use crate::theme::{self, Hsla, Icon, KoanIcon, KoanStyled, TypeRole};
use crate::window_state;
use rows::Row;

// The queue's own keys. Delete, select all, undo and redo are the
// platform's Edit actions, shared with the menu bar.
actions!(
    queue,
    [
        PlaySelected,
        SelectPrevious,
        SelectNext,
        ExtendPrevious,
        ExtendNext,
    ]
);

pub const CONTEXT: &str = "Queue";

/// The queue's columns, in points at 100 %, the Mac's: the playing mark (a
/// word's room in the plain look), the place on the record (wider when a
/// record in the queue numbers by disc), then the figures trailing.
const MARK: f32 = 16.0;
/// A phone's pick checkbox column, while picking.
const PICK: f32 = 28.0;
const MARK_WORD: f32 = 56.0;
const PLACE: f32 = 24.0;
const PLACE_WIDE: f32 = 36.0;
const AVAILABILITY: f32 = 14.0;
const AVAILABILITY_WORD: f32 = 48.0;
const HEART: f32 = 16.0;
const CODEC: f32 = 48.0;
/// Geist Mono's advance, in ems: a length's characters are this wide at
/// its role's size. And the room the column keeps beside its widest clock.
const ADVANCE: f32 = 0.6;
const LENGTH_PAD: f32 = 4.0;

pub fn bindings() -> Vec<KeyBinding> {
    let ctx = Some(CONTEXT);
    vec![
        KeyBinding::new("enter", PlaySelected, ctx),
        KeyBinding::new("up", SelectPrevious, ctx),
        KeyBinding::new("down", SelectNext, ctx),
        KeyBinding::new("shift-up", ExtendPrevious, ctx),
        KeyBinding::new("shift-down", ExtendNext, ctx),
        KeyBinding::new("menu", crate::components::list_actions::ShowMenu, ctx),
        KeyBinding::new("shift-f10", crate::components::list_actions::ShowMenu, ctx),
    ]
}

/// A row, as the selection and the arrows name it: by queue item rather than
/// by position, so it survives the queue being sent whole. A heading is
/// named by its run's first item.
#[derive(Clone, PartialEq, Eq, Debug)]
struct RowRef {
    item: String,
    heading: bool,
}

/// Rows dragged within the queue, by the row the drag began on. What moves
/// is named by queue item as the drag begins (`QueueView::dragging`), so a
/// queue sent whole while the drag lasts (a download landing, a library
/// rescan) still takes the drop.
#[derive(Clone)]
pub(crate) struct DraggedRows {
    row: usize,
}

/// The library tracks under the queue rows being dragged, set as the drag
/// begins for the drop targets outside the queue (a playlist in the sidebar)
/// that take them. Unlinked items have no library track and are left out.
#[derive(Default)]
pub(crate) struct QueueDragTracks(pub Vec<i64>);

impl Global for QueueDragTracks {}

/// What a drag of queue rows shows: the first row's sleeve and how many.
struct DragPreview(SharedString, Option<i64>);

impl Render for DragPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Paint::of(window, cx);
        let side = RowMetrics::nav_art(&p.look);
        let chip = DragChip::new(self.0.clone());
        match self.1 {
            Some(album) => chip.sleeve(covers::art(Some(album), side, window.scale_factor(), cx)),
            None => chip,
        }
    }
}

pub struct QueueView {
    /// A finger swiping a row away: the row and how far it has gone.
    swipe: Option<(usize, Pixels)>,
    /// A pan begun on this row that has not moved yet: on iOS a pan's first
    /// step carries no movement (the platform resamples it to the frames),
    /// so whether it swipes the row is decided by the first step that moves.
    swipe_pending: Option<usize>,
    /// A swipe let go short of removing its row, easing back: the row, and
    /// the timer that lets its layer go once it is in place.
    unswipe: Option<(usize, Task<()>)>,
    /// The swiped row's offset, which the GPU composes the row and its bin
    /// at: held by the finger, carried back or off by the release.
    swiped: crate::components::Follow,
    /// How fast the swiping finger moves across.
    swipe_speed: crate::components::Speed,
    /// The row swiped away, by its key, going off at the finger's speed and
    /// kept off until the queue drops it: its index can change meanwhile.
    gone: Option<String>,
    queue: Entity<Queue>,
    focus: FocusHandle,
    list: RowListState,
    /// The `Queue::whole` the list was last reset for.
    whole: u64,
    /// Picked queue items. A heading reads as picked when its whole run is.
    selected: HashSet<String>,
    /// Where a shift-click or shift-arrow extends from, and where the arrows
    /// move from.
    anchor: Option<RowRef>,
    cursor: Option<RowRef>,
    /// Where the cursor's row was laid out, for the menu key.
    spot: crate::components::CursorSpot,
    /// The row at the top of the list and its index then, kept as the list
    /// scrolls and as the view draws, so a queue sent whole can be shown from
    /// the same row.
    top: Option<(RowRef, usize)>,
    /// The row a drag in the queue would drop before, for the one insertion
    /// line drawn while it lasts.
    drop_at: Option<usize>,
    /// The row a secondary click landed on, for the list's one context menu.
    menu_row: Option<usize>,
    /// The queue items a drag of rows carries, named as it began.
    dragging: Vec<String>,
    /// The navigator's rewinds of the queue already answered.
    rewinds: u32,
    /// Where the rows' links lead.
    nav: Entity<Navigator>,
    /// The library, once it has loaded: the rows' hearts, and the verbs
    /// the context menu shares with the library's.
    lib: Option<(Lib, Subscription)>,
    /// Keeping the playing track in view as it changes, the Mac's: on from
    /// the crosshair, off by a scroll of the person's own or with nothing
    /// playing. For the session only.
    following: bool,
    /// Under touch, picking rows: a tap ticks a row rather than playing it,
    /// as the iOS app's Select does.
    picking: bool,
    /// The queue item last brought into view while following, and its row.
    followed: Option<String>,
    followed_row: Option<usize>,
    /// Why the rest of the queue cannot be shuffled in place now, `None`
    /// when it can (`dice_refusal`).
    dice: Option<&'static str>,
    /// The queue items as of the last edit, which the next is told against.
    known: HashSet<String>,
    /// Their order, so rows after a removed one can close up.
    order: Vec<(String, usize)>,
    /// Under touch, the rows moved up by an edit that removed rows above
    /// them: by how far, and how many edits have closed rows up.
    closing: HashMap<String, Closing>,
    /// The rows on screen as last laid out, by key, with their measured
    /// heights: what a row closing up over them moves by, since a row that
    /// wraps is taller than its kind.
    heights: HashMap<String, Pixels>,
    closings: u64,
    /// How many times picking has been entered or left.
    pick_changes: u64,
    /// Rows are shifting over for picking starting or ending, by this much.
    pick_shift: Option<Pixels>,
    /// Lets go of what rows move by, once they have.
    _moved: Option<Task<()>>,
    /// Items moved by a drag here, landing with the next edit.
    moved: Vec<String>,
    /// The rows that landed with the last edit, and how many edits have
    /// landed rows: the rows lift for a moment where they went.
    landed: HashSet<String>,
    landing: u64,
    _settle: Option<Task<()>>,
    /// On a phone able to sign in to the demonstration server: the empty
    /// queue offers it, this being the first page such a phone shows.
    demo_offered: bool,
    _demo: Vec<Subscription>,
    _subscriptions: [Subscription; 6],
}

impl QueueView {
    fn follow_demo(&mut self, cx: &mut Context<Self>) {
        let offered = crate::settings::demo_offered(cx);
        if offered != self.demo_offered {
            self.demo_offered = offered;
            cx.notify();
        }
    }

    fn empty_state(&self) -> EmptyState {
        let empty = EmptyState::new(Icon::QueueSection, "queue is empty")
            .detail("Find something to play from albums or artists.");
        if !self.demo_offered {
            return empty;
        }
        empty.action(
            Button::new("try-demo", ButtonKind::Link)
                .label("Try the demo server")
                .on_click(|_, _, cx| crate::settings::answer(crate::settings::Incoming::Demo, cx)),
        )
    }

    pub fn new(nav: &Entity<Navigator>, cx: &mut Context<Self>) -> Self {
        let queue = cx.global::<Mirror>().queue.clone();
        let covers = cx.global::<CoversHandle>().0.clone();
        let lock = cx.global::<Mirror>().lock.clone();
        let playback = cx.global::<Mirror>().playback.clone();
        let subscriptions = [
            cx.observe(&playback, |this, playback, cx| {
                let now = &playback.read(cx).0;
                let dice = dice_refusal(now);
                if dice != this.dice {
                    this.dice = dice;
                    cx.notify();
                }
                // The cursor is the playback's: it can move in an update of
                // its own, after the queue's rows already have.
                this.follow(cx);
            }),
            // What the queue follows names the header.
            cx.observe(&lock, |_, _, cx| cx.notify()),
            cx.observe(&queue, |this, queue, cx| {
                if queue.read(cx).whole != this.whole {
                    this.lay_out(cx);
                    this.land(cx);
                }
                this.follow(cx);
                cx.notify();
            }),
            cx.observe(&covers, |_, _, cx| cx.notify()),
            // The playing row is in the accent, and this view is cached.
            theme::observe_accent(cx),
            // The queue's sidebar row chosen while the queue shows: its top.
            cx.observe(nav, |this, nav, cx| {
                let rewinds = nav.read(cx).rewinds(Route::Queue);
                if rewinds != this.rewinds {
                    this.rewinds = rewinds;
                    this.list.scroll_to_top();
                    // Held now, not at the next paint: a queue sent whole in
                    // between must keep the top, not the row left behind.
                    this.top = None;
                    cx.notify();
                }
            }),
        ];
        // The list calls this as it scrolls, with its own state held, so the
        // handler reads the queue and never the list.
        let list = RowListState::new();
        // The heading scrolls away with the rows.
        list.set_lead(true, 0, RowKind::Text);
        let weak = cx.weak_entity();
        list.on_scroll(move |start, _, cx| {
            weak.update(cx, |this, cx| this.keep_top(start, cx)).ok();
        });
        let follow_demo = crate::mobile::handheld()
            .then(|| cx.try_global::<crate::settings::Settings>())
            .flatten()
            .map(|settings| (settings.model.clone(), settings.sharing.clone()))
            .map(|(model, sharing)| {
                vec![
                    cx.observe(&model, |this, _, cx| this.follow_demo(cx)),
                    cx.observe(&sharing, |this, _, cx| this.follow_demo(cx)),
                ]
            })
            .unwrap_or_default();
        let mut view = Self {
            demo_offered: crate::mobile::handheld() && crate::settings::demo_offered(cx),
            _demo: follow_demo,
            queue,
            focus: cx.focus_handle().tab_stop(true),
            list,
            whole: 0,
            selected: HashSet::new(),
            anchor: None,
            cursor: None,
            spot: Default::default(),
            top: None,
            rewinds: nav.read(cx).rewinds(Route::Queue),
            drop_at: None,
            menu_row: None,
            swipe: None,
            swipe_pending: None,
            unswipe: None,
            swiped: crate::components::Follow::new(),
            swipe_speed: crate::components::Speed::new(),
            gone: None,
            dragging: Vec::new(),
            nav: nav.clone(),
            lib: None,
            following: false,
            picking: false,
            followed: None,
            followed_row: None,
            dice: dice_refusal(&cx.global::<Mirror>().playback.read(cx).0),
            known: HashSet::new(),
            moved: Vec::new(),
            landed: HashSet::new(),
            landing: 0,
            order: Vec::new(),
            closing: HashMap::new(),
            heights: HashMap::new(),
            closings: 0,
            pick_changes: 0,
            pick_shift: None,
            _moved: None,
            _settle: None,
            _subscriptions: subscriptions,
        };
        // The queue can arrive before the window's saved layout is read.
        let grouped = window_state::GROUPED.load(std::sync::atomic::Ordering::Relaxed);
        if view.queue.read(cx).grouped != grouped {
            crate::mirror::regroup(&view.queue, grouped, cx);
        }
        view.lay_out(cx);
        view.known = view.queue.read(cx).at.keys().cloned().collect();
        view
    }

    /// After an edit, the rows that landed: those added (from a drop, a
    /// menu, another device) and those a drag here moved. A queue new
    /// throughout, or one restored, is drawn still: nothing landed in it.
    fn land(&mut self, cx: &mut Context<Self>) {
        let queue = self.queue.read(cx);
        let now: HashSet<String> = queue.at.keys().cloned().collect();
        let mut landed: HashSet<String> = now.difference(&self.known).cloned().collect();
        if landed.len() == now.len() {
            landed.clear();
        }
        // Rows after a removed row close up over where it stood, unless
        // the whole queue was replaced.
        let gone: HashSet<&String> = self.known.difference(&now).collect();
        let order = laid_out(&queue.rows, &queue.base);
        self.closing.clear();
        if !gone.is_empty() && gone.len() < self.known.len() {
            self.closing = closings(&self.order, &order, &self.heights);
            self.closings += 1;
        }
        let closed = !self.closing.is_empty();
        self.order = order;
        if closed {
            self.let_go_of_moves(cx);
        }
        landed.extend(
            std::mem::take(&mut self.moved)
                .into_iter()
                .filter(|id| now.contains(id)),
        );
        self.known = now;
        if landed.is_empty() {
            return;
        }
        self.landed = landed;
        self.landing += 1;
        // Let go once the lift has run, so a row scrolled in later is still.
        self._settle = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::theme::Motion::SETTLE)
                .await;
            this.update(cx, |this, _| this.landed.clear()).ok();
        }));
    }

    /// Rows are told how they moved for one settle's length, so a row
    /// scrolled in later simply stands where it is.
    fn let_go_of_moves(&mut self, cx: &mut Context<Self>) {
        self._moved = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(crate::theme::Motion::SETTLE)
                .await;
            this.update(cx, |this, _| {
                this.closing.clear();
                this.pick_shift = None;
            })
            .ok();
        }));
    }

    /// Picking started or ended under touch: the rows shift over to make
    /// room for their ticks, or back.
    fn set_picking(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.picking == on {
            return;
        }
        self.picking = on;
        self.pick_changes += 1;
        self.pick_shift = Some(Pixels::from(if on { -PICK } else { PICK }));
        self.let_go_of_moves(cx);
        cx.notify();
    }

    /// Starts picking, as Select does; for tools that walk the pages.
    pub fn walk_pick(&mut self, cx: &mut Context<Self>) {
        self.set_picking(true, cx);
    }

    /// The landing a row is part of, while its lift runs.
    fn landed(&self, id: &str) -> Option<u64> {
        self.landed.contains(id).then_some(self.landing)
    }

    /// Where row `row` was drawn last frame, in the window; `None` while it
    /// is off screen. For tools that drive the window headlessly.
    pub fn row_bounds(&self, row: usize) -> Option<Bounds<Pixels>> {
        self.list.row_bounds(row)
    }

    /// "Group by album": the rows under record headings, or flat.
    fn set_grouped(&mut self, grouped: bool, window: &mut Window, cx: &mut Context<Self>) {
        window_state::GROUPED.store(grouped, std::sync::atomic::Ordering::Relaxed);
        window_state::save(window.window_bounds(), cx);
        crate::mirror::regroup(&self.queue, grouped, cx);
    }

    /// The rows' hearts read and toggle the library's favourites; the
    /// context menu offers the library's verbs on the rows' tracks.
    pub fn set_lib(&mut self, lib: Lib, cx: &mut Context<Self>) {
        let observed = cx.observe(&lib.feed, |_, _, cx| cx.notify());
        self.lib = Some((lib, observed));
        cx.notify();
    }

    fn feed(&self) -> Option<&Entity<Feed>> {
        self.lib.as_ref().map(|(lib, _)| &lib.feed)
    }

    /// The queue was sent whole: its rows were laid out off the main thread
    /// (`Queue::prepare`); what is left here is keeping the pick and the list.
    fn lay_out(&mut self, cx: &mut Context<Self>) {
        let queue = self.queue.read(cx);
        self.whole = queue.whole;
        self.selected.retain(|id| queue.at.contains_key(id));
        let top = self.list.top();
        // The rows on screen as measured, before the reset forgets them, for
        // the rows below a removed one to close up by (`land`).
        self.heights = self
            .list
            .shown()
            .filter_map(|ix| {
                let (key, _) = self.order.get(ix)?;
                Some((key.clone(), self.list.row_bounds(ix)?.size.height))
            })
            .collect();
        // A hint for the rows not yet measured, so the scrollbar is sized for
        // the whole queue from the first frame.
        self.list.reset(queue.rows.len(), RowKind::Text);
        let kept = self.top.take();
        let landing = match kept.and_then(|(r, at)| Some((self.row_of(&r, cx)?, at))) {
            Some((row, at)) => RowOffset {
                item_ix: row,
                // The offset into the row belongs to it only if it is still
                // the row the list was at.
                offset_in_item: if at == top.item_ix {
                    top.offset_in_item
                } else {
                    Pixels::ZERO
                },
            },
            // The row is gone: stay at the same place in the list.
            None => RowOffset {
                item_ix: top.item_ix,
                offset_in_item: Pixels::ZERO,
            },
        };
        self.list.scroll_to(landing);
        if self
            .anchor
            .as_ref()
            .is_some_and(|r| self.row_of(r, cx).is_none())
        {
            self.anchor = None;
        }
        if self
            .cursor
            .as_ref()
            .is_some_and(|r| self.row_of(r, cx).is_none())
        {
            self.cursor = None;
        }
    }

    fn keep_top(&mut self, row: usize, cx: &App) {
        if row < self.rows(cx).len() {
            #[cfg(feature = "profiler")]
            crate::measure::TOP.store(row, std::sync::atomic::Ordering::Relaxed);
            self.top = Some((self.row_ref(row, cx), row));
        }
    }

    fn rows<'a>(&self, cx: &'a App) -> &'a [Row] {
        &self.queue.read(cx).rows
    }

    fn row_of(&self, r: &RowRef, cx: &App) -> Option<usize> {
        let queue = self.queue.read(cx);
        let track = *queue.track_rows.get(&r.item)?;
        if !r.heading {
            return Some(track);
        }
        let above = track.checked_sub(1)?;
        matches!(queue.rows[above], Row::Heading { first, .. } if queue.rows[track] == (Row::Track { ix: first, grouped: true }))
            .then_some(above)
    }

    fn row_ref(&self, row: usize, cx: &App) -> RowRef {
        let queue = self.queue.read(cx);
        let base = &queue.base;
        match queue.rows[row] {
            Row::Heading { first, .. } => RowRef {
                item: base[first].queue_item_id.clone(),
                heading: true,
            },
            Row::Track { ix, .. } => RowRef {
                item: base[ix].queue_item_id.clone(),
                heading: false,
            },
        }
    }

    fn row_items<'a>(&self, row: usize, cx: &'a App) -> impl Iterator<Item = &'a String> {
        // A click is dispatched against the frame last painted, whose rows
        // the queue may no longer have.
        let queue = self.queue.read(cx);
        queue
            .rows
            .get(row)
            .map_or(0..0, |row| row.items())
            .map(|ix| &queue.base[ix].queue_item_id)
    }

    fn is_selected(&self, row: usize, cx: &App) -> bool {
        if self.selected.is_empty() {
            return false;
        }
        // A row the queue no longer has is no part of the pick.
        let mut items = self.row_items(row, cx).peekable();
        items.peek().is_some() && items.all(|id| self.selected.contains(id))
    }

    /// The picked queue items, in queue order. Ordered by their indexes
    /// rather than by walking the queue, so it costs the pick's size.
    fn selected_ids(&self, cx: &App) -> Vec<String> {
        let at = &self.queue.read(cx).at;
        let mut picked: Vec<(usize, &String)> = self
            .selected
            .iter()
            .filter_map(|id| Some((*at.get(id)?, id)))
            .collect();
        picked.sort_unstable_by_key(|(ix, _)| *ix);
        picked.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// A finger begins swiping `row`, `dx` across already.
    fn arm_swipe(&mut self, row: usize, dx: Pixels, window: &Window) {
        self.unswipe = None;
        self.gone = None;
        let dx = dx.min(Pixels::ZERO);
        self.swiped.follow(Point::new(dx, Pixels::ZERO), window);
        self.swipe = Some((row, dx));
    }

    /// The queue items a row action applies to: the selection when the row
    /// is in it, the row alone otherwise.
    fn acting_on(&self, row: usize, cx: &App) -> Vec<String> {
        if self.is_selected(row, cx) {
            self.selected_ids(cx)
        } else {
            self.row_items(row, cx).cloned().collect()
        }
    }

    fn select_only(&mut self, row: usize, cx: &App) {
        self.selected = self.row_items(row, cx).cloned().collect();
        let r = self.row_ref(row, cx);
        self.anchor = Some(r.clone());
        self.cursor = Some(r);
        self.spot.moved();
    }

    fn select_range(&mut self, to: usize, cx: &App) {
        let from = self
            .anchor
            .as_ref()
            .and_then(|r| self.row_of(r, cx))
            .unwrap_or(to);
        self.selected = (from.min(to)..=from.max(to))
            .flat_map(|row| self.row_items(row, cx).cloned())
            .collect();
        if self.anchor.is_none() {
            self.anchor = Some(self.row_ref(to, cx));
        }
        self.cursor = Some(self.row_ref(to, cx));
        self.spot.moved();
    }

    fn toggle(&mut self, row: usize, cx: &App) {
        let ids: Vec<String> = self.row_items(row, cx).cloned().collect();
        if ids.iter().all(|id| self.selected.contains(id)) {
            for id in &ids {
                self.selected.remove(id);
            }
        } else {
            self.selected.extend(ids);
        }
        let r = self.row_ref(row, cx);
        self.anchor = Some(r.clone());
        self.cursor = Some(r);
        self.spot.moved();
    }

    fn click(&mut self, row: usize, event: &ClickEvent, cx: &mut Context<Self>) {
        if row >= self.queue.read(cx).rows.len() {
            return;
        }
        let modifiers = event.modifiers();
        // A tap plays the row, or while picking ticks it: a touch screen has
        // no click to pick with.
        let touch = cx.global::<crate::theme::KoanTheme>().touch;
        // A quick second tap is the same tap again, not a second play.
        if touch && event.click_count() > 1 {
            return;
        }
        if touch && self.picking {
            self.toggle(row, cx);
        } else if event.click_count() >= 2 || touch {
            self.play_row(row, cx);
        } else if modifiers.shift {
            self.select_range(row, cx);
        } else if modifiers.secondary(cx) {
            self.toggle(row, cx);
        } else {
            self.select_only(row, cx);
        }
        cx.notify();
    }

    fn play_row(&self, row: usize, cx: &App) {
        let Some(id) = self.row_items(row, cx).next().cloned() else {
            return;
        };
        command(cx, "play", move |e| e.play(id));
    }

    fn remove(&mut self, ids: Vec<String>, cx: &mut Context<Self>) {
        if ids.is_empty() {
            return;
        }
        for id in &ids {
            self.selected.remove(id);
        }
        command(cx, "remove from queue", move |e| e.remove_from_queue(ids));
        cx.notify();
    }

    fn play_selected(&mut self, _: &PlaySelected, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_ids(cx).into_iter().next() {
            command(cx, "play", move |e| e.play(id));
        }
    }

    fn remove_selected(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let ids = self.selected_ids(cx);
        self.remove(ids, cx);
    }

    fn step(&mut self, by: isize, extend: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows(cx).len().checked_sub(1) else {
            return;
        };
        let to = match self.cursor.as_ref().and_then(|r| self.row_of(r, cx)) {
            Some(row) => row.saturating_add_signed(by).min(last),
            None if by < 0 => last,
            None => 0,
        };
        if extend {
            self.select_range(to, cx);
        } else {
            self.select_only(to, cx);
        }
        self.list.reveal(to);
        cx.notify();
    }

    fn select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, false, cx);
    }

    fn select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, false, cx);
    }

    fn extend_previous(&mut self, _: &ExtendPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.step(-1, true, cx);
    }

    fn extend_next(&mut self, _: &ExtendNext, _: &mut Window, cx: &mut Context<Self>) {
        self.step(1, true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = self.queue.read(cx).at.keys().cloned().collect();
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        command(cx, "undo", |e| e.undo(None));
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        command(cx, "redo", |e| e.redo(None));
    }

    /// Moves what was dragged to before row `dest`; `dest` past the last row
    /// is the end of the queue. The layout the drag began in must still be
    /// the one on screen: the engine puts items whose target it cannot find
    /// at the end of the queue, so a stale target would move them there.
    fn drop_rows(&mut self, dest: usize, cx: &mut Context<Self>) {
        self.drop_at = None;
        cx.notify();
        let queue = self.queue.read(cx);
        // What is still queued of what was picked up.
        let moving: Vec<String> = std::mem::take(&mut self.dragging)
            .into_iter()
            .filter(|id| queue.at.contains_key(id))
            .collect();
        if moving.is_empty() {
            return;
        }
        let Some((target, after)) = rows::drop_target(&queue.rows, dest, &moving, &queue.base)
        else {
            return;
        };
        crate::components::landed(cx);
        self.moved = moving.clone();
        command(cx, "move in queue", move |e| {
            e.move_in_queue(moving, target, after)
        });
    }

    /// Queues what was dragged from the library before row `dest`, where
    /// `rows::place` says.
    fn drop_library(&mut self, dragged: &PlayableDrag, dest: usize, cx: &mut Context<Self>) {
        use koan_runtime::Placement;
        self.drop_at = None;
        cx.notify();
        crate::components::landed(cx);
        let queue = self.queue.read(cx);
        let id = |ix: usize| queue.base.get(ix).map(|item| item.queue_item_id.clone());
        let sets = dragged.sets.to_vec();
        let place = rows::place(&queue.rows, dest);
        if place == rows::Place::End {
            command(cx, "queue from the library", move |e| {
                e.queue(sets, Placement::Append)
            });
        } else if let rows::Place::After(ix) = place {
            let Some(after) = id(ix) else {
                return;
            };
            command(cx, "queue from the library", move |e| {
                e.queue(
                    sets,
                    Placement::After {
                        queue_item_id: after,
                    },
                )
            });
        } else {
            // Nothing to place after: appended, then moved to the top.
            let Some(first) = id(0) else {
                return;
            };
            command(cx, "queue from the library", move |e| {
                let added = e.clone().queue(sets, Placement::Append);
                async move {
                    let added = added.await?;
                    if added.is_empty() {
                        return Ok(());
                    }
                    e.move_in_queue(added, first, false).await
                }
            });
        }
    }

    fn drag_label(&self, row: usize, cx: &App) -> SharedString {
        let queue = self.queue.read(cx);
        let count = if self.is_selected(row, cx) {
            self.selected.len()
        } else {
            queue.rows.get(row).map_or(0, |row| row.items().len())
        };
        let only = queue
            .rows
            .get(row)
            .and_then(|row| queue.base.get(row.items().start))
            .filter(|_| count == 1);
        if let Some(only) = only {
            only.title.clone().into()
        } else {
            format!("{count} tracks").into()
        }
    }

    fn render_row(
        &mut self,
        row: usize,
        p: &Paint,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let count = self.rows(cx).len();
        if row >= count {
            return div().into_any_element();
        }
        let ticked = self.is_selected(row, cx);
        // While a phone picks, a pick is a ticked checkbox at the row's
        // leading edge, as the iOS app's circle, not a highlighted row.
        let pick = (p.look.touch && self.picking).then_some(ticked);
        let selected = ticked && pick.is_none();
        let cursor = self.focus.is_focused(window)
            && self.cursor.as_ref().and_then(|r| self.row_of(r, cx)) == Some(row);
        // The insertion line keeps the accent over a picked row.
        let insertion = p.accent;
        let p = &p.picked(selected);
        let r = self.rows(cx)[row];
        // A track's place among the queue's items, headings not counted; a
        // heading has none.
        let place = match r {
            Row::Track { ix, .. } => Some((ix, self.queue.read(cx).items.len())),
            Row::Heading { .. } => None,
        };
        // The sleeve first: asking for one can start a fetch, which needs the
        // app, and the rows below only borrow the queue.
        let album = match r {
            Row::Heading { first, .. } => Some(self.queue.read(cx).items[first].album_id),
            Row::Track { ix, grouped: false } => Some(self.queue.read(cx).items[ix].album_id),
            Row::Track { grouped: true, .. } => None,
        };
        let sleeve = album.map(|album| {
            let side = if matches!(r, Row::Heading { .. }) {
                RowMetrics::heading_sleeve(&p.look)
            } else {
                RowMetrics::sleeve(&p.look)
            };
            let art = covers::art(album, side, window.scale_factor(), cx);
            Cover::new(art, side)
                .id(("sleeve", row as u64))
                .into_any_element()
        });
        // What a track row reads beyond its item: its heart, and its
        // transfer, whose progress the availability mark's ring glides on
        // the GPU.
        let mut favourite = None;
        let mut availability = None;
        if let Row::Track { ix, .. } = r {
            let item = &self.queue.read(cx).items[ix];
            let (status, track, on_server, on_disk) =
                (item.status, item.track_id, item.on_server, item.on_disk);
            let mut transfer = None;
            let mut out_of_reach = false;
            let mut pinned = false;
            if let (Some(track), Some(feed)) = (track, self.feed()) {
                let feed = feed.read(cx);
                favourite = Some(feed.is_favourite(Playable::Track(track)));
                transfer = feed.transfers.get(&track).copied();
                // This device's reach and pins: another device's queue, shown
                // while it is controlled, is fetched and kept by that device.
                let here = cx
                    .global::<crate::mirror::Mirror>()
                    .devices
                    .read(cx)
                    .0
                    .target
                    .is_none();
                pinned = here && feed.is_saved(track);
                out_of_reach = feed.out_of_reach && here;
            }
            // Without the library's feed (an offscreen render), the row's own
            // status is all there is to go on.
            if self.lib.is_none() && status == EntryStatus::Downloading {
                transfer = Some(koan_runtime::TransferState::Running);
            }
            availability = crate::transfers::saved(
                crate::transfers::of_queue_row(
                    status,
                    track,
                    on_server,
                    on_disk,
                    transfer,
                    out_of_reach,
                ),
                pinned,
            );
        }
        let feed = self.feed().cloned();
        let queue = self.queue.read(cx);
        // The first of the rows that landed takes the insertion line into
        // it: the row above it did not land.
        let first_landed = row == 0
            || self
                .landed(match self.rows(cx)[row - 1] {
                    Row::Heading { first, .. } => &queue.base[first].queue_item_id,
                    Row::Track { ix, .. } => &queue.base[ix].queue_item_id,
                })
                .is_none();
        let (row_frame, _) = match r {
            Row::Heading { first, len } => {
                let run = &queue.items[first..first + len];
                // Named by what the row is, so hover and drag state stay with
                // it when the queue moves under the pointer.
                let id = SharedString::from(format!("h:{}", queue.base[first].queue_item_id));
                let look = Look {
                    p,
                    nav: &self.nav,
                    row: &id,
                    picked: selected,
                    waiting: true,
                    pick,
                    pick_in: self.pick_shift.map(|_| self.pick_changes),
                };
                let landed = self.landed(&queue.base[first].queue_item_id);
                let frame = heading(
                    TableRow::new(ElementId::Name(id.clone()), RowKind::Heading)
                        .landed(landed)
                        .seam(first_landed),
                    &run[0],
                    detail(run),
                    sleeve.unwrap_or_else(|| div().into_any_element()),
                    &look,
                );
                (frame, id)
            }
            Row::Track { ix, grouped } => {
                let kind = if grouped { RowKind::Text } else { RowKind::Art };
                let id = SharedString::from(queue.base[ix].queue_item_id.clone());
                let look = Look {
                    p,
                    nav: &self.nav,
                    row: &id,
                    picked: selected,
                    waiting: true,
                    pick,
                    pick_in: self.pick_shift.map(|_| self.pick_changes),
                };
                let item = &queue.items[ix];
                let numbering = Numbering {
                    by_disc: item
                        .album_id
                        .is_some_and(|album| queue.disc_records.contains(&album)),
                    wide: !queue.disc_records.is_empty(),
                    longest: queue.longest,
                };
                let frame = track(
                    TableRow::new(ElementId::Name(id.clone()), kind)
                        .landed(self.landed(&id))
                        .seam(first_landed),
                    item,
                    grouped,
                    sleeve,
                    numbering,
                    Extras {
                        favourite,
                        feed,
                        availability,
                    },
                    &look,
                );
                (frame, id)
            }
        };
        let dragged = DraggedRows { row };
        // The insertion line, while a drag in the queue is over this row: above
        // it, or below the last row for the end of the queue.
        let dragging = cx.has_active_drag();
        let line_above = dragging && self.drop_at == Some(row);
        let line_below = dragging && row + 1 == count && self.drop_at == Some(count);
        // Whatever is dragged over the row, the insertion line goes above it
        // in its upper half and below it in its lower.
        let aim = move |this: &mut Self,
                        at: Point<Pixels>,
                        bounds: Bounds<Pixels>,
                        cx: &mut Context<Self>| {
            if !bounds.contains(&at) {
                return;
            }
            let at = rows::insertion_point(row, at.y > bounds.center().y);
            if this.drop_at != Some(at) {
                this.drop_at = Some(at);
                cx.perform_haptic(HapticFeedback::Selection);
                cx.notify();
            }
        };
        let view = cx.entity();
        let list = self.list.clone();
        let row_key = {
            let queue = self.queue.read(cx);
            match r {
                Row::Heading { first, .. } => heading_key(&queue.base[first].queue_item_id),
                Row::Track { ix, .. } => queue.base[ix].queue_item_id.clone(),
            }
        };
        let swiped = self.swipe.is_some_and(|(at, _)| at == row)
            || self.unswipe.as_ref().is_some_and(|(at, _)| *at == row)
            || self.gone.as_ref() == Some(&row_key);
        let touch = p.look.touch;
        let bad = p.bad;
        let on_bad = p.look.palette.bg.hsla();
        let frame = row_frame
            .selected(selected)
            .cursor(cursor)
            .spot(&self.spot)
            .when(p.a11y, |frame| {
                frame
                    .when_some(place, |frame, (ix, items)| frame.place(ix, items))
                    .on_reveal(move |_, _| list.reveal_around(row))
            })
            .when(line_above, |d| {
                d.border_t(INSERTION).border_color(insertion)
            })
            .when(line_below, |d| {
                d.border_b(INSERTION).border_color(insertion)
            })
            .on_drag_move::<DraggedRows>(cx.listener(
                move |this, e: &DragMoveEvent<DraggedRows>, _, cx| {
                    aim(this, e.event.position, e.bounds, cx)
                },
            ))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _, _, _| this.menu_row = Some(row)),
            )
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.click(row, event, cx);
            }))
            .on_drag(dragged, move |dragged, _, _, cx| {
                let (label, album) = view.update(cx, |this, cx| {
                    // A new drag starts from no insertion point, carrying
                    // the queue items under it.
                    this.drop_at = None;
                    this.dragging = this.acting_on(dragged.row, cx);
                    let queue = this.queue.read(cx);
                    let tracks = this
                        .dragging
                        .iter()
                        .filter_map(|id| queue.items.get(*queue.at.get(id)?)?.track_id)
                        .collect();
                    let album = queue
                        .rows
                        .get(dragged.row)
                        .and_then(|row| queue.items.get(row.items().start))
                        .and_then(|item| item.album_id);
                    let label = this.drag_label(dragged.row, cx);
                    cx.set_global(QueueDragTracks(tracks));
                    (label, album)
                });
                cx.new(|_| DragPreview(label, album))
            })
            .on_drag_move::<PlayableDrag>(cx.listener(
                move |this, e: &DragMoveEvent<PlayableDrag>, _, cx| {
                    aim(this, e.event.position, e.bounds, cx)
                },
            ))
            .on_drop(cx.listener(move |this, _: &DraggedRows, _, cx| {
                let dest = this.drop_at.unwrap_or(row);
                this.drop_rows(dest, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &PlayableDrag, _, cx| {
                let dest = this.drop_at.unwrap_or(row);
                this.drop_library(dragged, dest, cx);
            }))
            .on_drag_move::<PlaylistDrag>(cx.listener(
                move |this, e: &DragMoveEvent<PlaylistDrag>, _, cx| {
                    aim(this, e.event.position, e.bounds, cx)
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &PlaylistDrag, _, cx| {
                let dest = this.drop_at.unwrap_or(row);
                this.drop_library(&dragged.as_library(), dest, cx);
            }))
            .into_any_element();
        if !touch {
            return frame;
        }
        // Under touch a row swiped toward the leading edge follows the finger
        // over a bin that fills the room it leaves, and is taken out of the
        // queue once let go past a quarter of the width, as iOS lists remove
        // a row. The swipe is heard by the row's place, which stays put, so
        // the end of a fling still reaches it once the row has slid away.
        // The row and its bin are layers the GPU offsets while a finger
        // holds the row or it eases back, mounted only then.
        let shifted = {
            let queue = self.queue.read(cx);
            let (id, key) = match r {
                Row::Heading { first, .. } => {
                    let id = &queue.base[first].queue_item_id;
                    (id, heading_key(id))
                }
                Row::Track { ix, .. } => {
                    let id = &queue.base[ix].queue_item_id;
                    (id, id.clone())
                }
            };
            let closes = self.closing.get(&key).map(|closing| {
                (
                    format!("close:{}:{key}", self.closings),
                    closing.by(&p.look),
                )
            });
            let shifts = self
                .pick_shift
                .map(|by| (format!("pick:{}:{id}", self.pick_changes), by));
            (closes, shifts)
        };
        let frame = match shifted.0 {
            Some((key, by)) => crate::components::Shifted::new(
                SharedString::from(key),
                Point::new(Pixels::ZERO, by),
                frame,
            )
            .into_any_element(),
            None => frame.into_any_element(),
        };
        let frame = match shifted.1 {
            Some((key, by)) => crate::components::Shifted::new(
                SharedString::from(key),
                Point::new(by, Pixels::ZERO),
                frame,
            )
            .into_any_element(),
            None => frame,
        };
        let place = if swiped {
            crate::components::SwipeAction::new(
                &self.swiped,
                frame,
                div()
                    .absolute()
                    .inset_0()
                    .bg(bad)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(KoanIcon::new(Icon::Remove).color(on_bad)),
            )
            .into_any_element()
        } else {
            frame
        };
        div()
            .relative()
            .overflow_hidden()
            .child(place)
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, window, cx| {
                if event.source != ScrollSource::Touch {
                    return;
                }
                let delta = event.delta.pixel_delta(Pixels::from(16.));
                match event.touch_phase {
                    koan_kit::app::platform::TouchPhase::Started => {
                        this.swipe_pending = None;
                        // From here, so that a flick whose first step is also
                        // its last is read at its speed.
                        this.swipe_speed = crate::components::Speed::new();
                        // A pan along the list is the list's to scroll.
                        if delta.y != Pixels::ZERO {
                            return;
                        }
                        // Not moved yet: the first step that moves decides.
                        if delta.x == Pixels::ZERO {
                            this.swipe_pending = Some(row);
                            return;
                        }
                        this.arm_swipe(row, delta.x, window);
                    }
                    koan_kit::app::platform::TouchPhase::Moved => {
                        if this.swipe.is_none() && this.swipe_pending == Some(row) {
                            if delta.x == Pixels::ZERO && delta.y == Pixels::ZERO {
                                return;
                            }
                            this.swipe_pending = None;
                            if delta.y != Pixels::ZERO {
                                return;
                            }
                            // Armed at the start, so this step moves it.
                            this.arm_swipe(row, Pixels::ZERO, window);
                        }
                        let Some((at, dx)) = this.swipe.filter(|(at, _)| *at == row) else {
                            return;
                        };
                        let to = (dx + delta.x)
                            .min(Pixels::ZERO)
                            .max(-window.viewport_size().width);
                        // Felt as the swipe passes the point where letting
                        // go removes the row, either way.
                        let threshold = -window.viewport_size().width / 4.0;
                        if (dx < threshold) != (to < threshold) {
                            cx.perform_haptic(HapticFeedback::Light);
                        }
                        this.swiped.follow(Point::new(to, Pixels::ZERO), window);
                        this.swipe_speed.step(f32::from(to - dx));
                        this.swipe = Some((at, to));
                        cx.stop_propagation();
                        return;
                    }
                    phase => {
                        // A lift carries what of the finger's way no step has
                        // shown: all of it, for a flick lifted before a frame.
                        let rest = if phase == koan_kit::app::platform::TouchPhase::Ended
                            && delta.y == Pixels::ZERO
                        {
                            delta.x
                        } else {
                            Pixels::ZERO
                        };
                        if this.swipe_pending == Some(row) {
                            this.swipe_pending = None;
                            if this.swipe.is_none() && rest != Pixels::ZERO {
                                this.arm_swipe(row, Pixels::ZERO, window);
                            }
                        }
                        let Some((_, dx)) = this.swipe.take().filter(|(at, _)| *at == row) else {
                            return;
                        };
                        let width = window.viewport_size().width;
                        let to = (dx + rest).min(Pixels::ZERO).max(-width);
                        this.swiped.follow(Point::new(to, Pixels::ZERO), window);
                        this.swipe_speed.step(f32::from(to - dx));
                        let speed = this.swipe_speed.get();
                        if swiped_away(phase, to, speed, width) {
                            // Off at the finger's speed, and out of the
                            // queue once it is.
                            let ids = this.acting_on(row, cx);
                            this.gone = Some(row_key.clone());
                            let length = this.swiped.fling(
                                Point::new(-width, Pixels::ZERO),
                                Point::new(speed, 0.0),
                                window,
                                cx,
                            );
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(length).await;
                                this.update(cx, |this, cx| this.remove(ids, cx)).ok();
                            })
                            .detach();
                        } else {
                            let length = this.swiped.release(
                                Point::default(),
                                Point::new(speed, 0.0),
                                window,
                                cx,
                            );
                            let back = cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(length).await;
                                this.update(cx, |this, cx| {
                                    if this.unswipe.as_ref().is_some_and(|(at, _)| *at == row) {
                                        this.unswipe = None;
                                        cx.notify();
                                    }
                                })
                                .ok();
                            });
                            this.unswipe = Some((row, back));
                        }
                    }
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }
}

/// Whether a row's swipe ending in `phase`, `dx` from its place and moving
/// `speed` points a second, removes the row: let go past a quarter of the
/// `width`, or flicked. A touch the system took away (a swipe home or to
/// another app) was not let go, and the row goes back.
fn swiped_away(
    phase: koan_kit::app::platform::TouchPhase,
    dx: Pixels,
    speed: f32,
    width: Pixels,
) -> bool {
    let flicked = speed < -crate::components::Speed::FLICK && dx < -Pixels::from(8.);
    phase == koan_kit::app::platform::TouchPhase::Ended && (dx < -width / 4.0 || flicked)
}

/// The queue's verbs on the rows a right click acts on, then the library's
/// on their tracks: a playlist to add them to, a favourite, organising,
/// their record, their files on this device, a share link.
fn row_menu(menu: Menu, view: &Entity<QueueView>, cx: &mut Context<Menu>) -> Menu {
    let lib = view.read(cx).lib.as_ref().map(|(lib, _)| lib.clone());
    if let Some((lib, t)) = lib.zip(links::take_pressed(cx)) {
        return actions::menu(menu, &lib, t.items, t.album, None, cx);
    }
    let this = view.read(cx);
    let Some(row) = this.menu_row.filter(|&row| row < this.rows(cx).len()) else {
        return menu;
    };
    let ids = this.acting_on(row, cx);
    // What was asked for, not what is laid out: a regroup lands on the
    // background executor, and a second toggle before it would undo the first.
    let grouped = window_state::GROUPED.load(std::sync::atomic::Ordering::Relaxed);
    let heading = matches!(this.rows(cx)[row], Row::Heading { .. })
        && ids.len() == this.rows(cx)[row].items().len();
    let remove_label = match (heading, ids.len()) {
        (true, _) => "remove record".to_string(),
        (false, 1) => "remove".to_string(),
        (false, n) => format!("remove {n} tracks"),
    };
    // Named when the menu opens, as the rows it acts on are: the queue can be
    // sent whole while the menu is open.
    let first = this.row_items(row, cx).next().cloned();
    // The library's tracks under the rows, for the verbs on their files; the
    // one item when the menu is over one track; the record when over its
    // heading.
    let (tracks, one, record) = {
        let queue = this.queue.read(cx);
        let items: Vec<&QueueItem> = ids
            .iter()
            .filter_map(|id| queue.at.get(id).map(|&ix| &queue.items[ix]))
            .collect();
        let tracks: Vec<i64> = items.iter().filter_map(|item| item.track_id).collect();
        let one = (ids.len() == 1 && !heading)
            .then(|| items.first().map(|item| (*item).clone()))
            .flatten();
        let record = heading
            .then(|| {
                items
                    .first()
                    .map(|item| (item.album_id, item.album.clone(), item.album_artist.clone()))
            })
            .flatten();
        (tracks, one, record)
    };
    let title = match tracks.len() {
        1 => "1 track".to_owned(),
        n => format!("{n} tracks"),
    };
    let lib = this.lib.as_ref().map(|(lib, _)| lib.clone());
    let nav = this.nav.clone();
    // The record to go to: the heading's, or the one track's.
    let album = record
        .as_ref()
        .and_then(|(album, _, _)| *album)
        .or_else(|| one.as_ref().and_then(|item| item.album_id));
    // What a share link is described as, as the Mac names it.
    let share_name = match (&record, &one) {
        (Some((_, album, artist)), _) => Some(format!("{artist} — {album}")),
        (_, Some(item)) => Some(item.title.clone()),
        _ => None,
    };
    let picked: std::sync::Arc<[Playable]> = tracks.iter().map(|&id| Playable::Track(id)).collect();
    let remove = view.clone();
    let mut menu = menu
        .item(
            MenuEntry::new("play")
                .icon(Icon::Play)
                .on_click(move |_, _, cx| {
                    if let Some(id) = first.clone() {
                        command(cx, "play", move |e| e.play(id));
                    }
                }),
        )
        .item(
            MenuEntry::new(remove_label)
                .icon(Icon::Remove)
                .on_click(move |_, _, cx| {
                    let ids = ids.clone();
                    remove.update(cx, |this, cx| this.remove(ids, cx));
                }),
        );
    if let Some(lib) = lib.as_ref().filter(|_| !picked.is_empty()) {
        menu = menu
            .separator()
            .item(actions::playlist_entry(lib, picked, None));
    }
    // A phone keeps no folders of its own to organise, as on iOS.
    if !crate::mobile::handheld() {
        menu = menu
            .separator()
            .item(MenuEntry::new("organise…").icon(Icon::Organize).on_click({
                let (tracks, title) = (tracks.clone(), title.clone());
                move |_, window, cx| {
                    crate::organize::open(title.clone(), tracks.clone(), window, cx)
                }
            }));
    }
    if let (Some(lib), Some(track)) = (lib.clone(), one.as_ref().and_then(|item| item.track_id)) {
        let favourited = lib.feed.read(cx).is_favourite(Playable::Track(track));
        menu = menu.item(
            MenuEntry::new(if favourited {
                "unfavourite"
            } else {
                "favourite"
            })
            .icon(if favourited {
                Icon::Favourited
            } else {
                Icon::Favourite
            })
            .on_click(move |_, _, cx| actions::favourite(&lib, &[Playable::Track(track)], cx)),
        );
    }
    if let Some(album) = album {
        menu = menu.item(MenuEntry::new("go to album").icon(Icon::Album).on_click(
            move |_, _, cx| {
                nav.update(cx, |nav, cx| {
                    if nav.go(Route::Album(album)) {
                        cx.notify();
                    }
                })
            },
        ));
    }
    // One track says which of the two applies; a record or a pick is
    // usually part of the way there, and both do.
    let on_disk = one.as_ref().map(|item| item.on_disk);
    // Save only while some of the rows are not saved, unsave only while some
    // are; without the library's feed, both.
    let (can_pin, can_unpin) = lib.as_ref().map_or((true, true), |lib| {
        let feed = lib.feed.read(cx);
        tracks.iter().fold((false, false), |(p, u), &t| {
            let on = feed.is_saved(t);
            (p || !on, u || on)
        })
    });
    // Saving applies cached or not: a track cached to play is saved where it
    // is.
    if can_pin {
        let tracks = tracks.clone();
        menu = menu.item(
            MenuEntry::new("offline")
                .icon(Icon::Saved)
                .on_click(move |_, _, cx| {
                    let tracks = tracks.clone();
                    command(cx, "offline", move |e| e.download_to_cache(tracks))
                }),
        );
    }
    // Unsaving applies cached or not too: a saved track not yet arrived is
    // fetched no more.
    if can_unpin {
        let tracks = tracks.clone();
        menu = menu.item(
            MenuEntry::new("unoffline")
                .icon(Icon::SavedPending)
                .on_click(move |_, _, cx| {
                    let tracks = tracks.clone();
                    command(cx, "unoffline", move |e| e.unpin_downloads(tracks))
                }),
        );
    }
    if on_disk != Some(false) {
        let tracks = tracks.clone();
        menu = menu.item(
            MenuEntry::new(if on_disk.is_some() {
                "remove cached file…"
            } else {
                "remove cached files…"
            })
            .icon(Icon::Clear)
            .on_click(move |_, window, cx| {
                actions::ask_remove_downloads(engine(cx), title.clone(), tracks.clone(), window, cx)
            }),
        );
    }
    if !tracks.is_empty() {
        let sets = vec![koan_runtime::TrackSet::Tracks { ids: tracks }];
        let unavailable = actions::share_links_unavailable(cx);
        menu = menu.item(
            MenuEntry::new(if record.is_some() {
                "copy album share link"
            } else {
                "copy share link"
            })
            .icon(Icon::Share)
            .disabled(unavailable.is_some())
            .on_click(move |_, _, cx| {
                actions::copy_share_link(engine(cx), sets.clone(), share_name.clone(), cx)
            }),
        );
        if let Some(why) = unavailable {
            menu = menu.note(why);
        }
    }
    menu.separator()
        .item(
            MenuEntry::new("undo")
                .icon(Icon::Undo)
                .on_click(|_, _, cx| command(cx, "undo", |e| e.undo(None))),
        )
        .item(
            MenuEntry::new("redo")
                .icon(Icon::Redo)
                .on_click(|_, _, cx| command(cx, "redo", |e| e.redo(None))),
        )
        .separator()
        .item(
            MenuEntry::new("jump to playing")
                .icon(Icon::JumpToPlaying)
                .on_click({
                    let view = view.clone();
                    move |_, _, cx| view.update(cx, |this, cx| this.jump_to_playing(cx))
                }),
        )
        .item(
            MenuEntry::new("group by album")
                .icon(Icon::Album)
                .toggled(grouped)
                .on_click({
                    let view = view.clone();
                    move |_, window, cx| {
                        view.update(cx, |this, cx| this.set_grouped(!grouped, window, cx))
                    }
                }),
        )
}

pub(crate) fn line(
    content: impl Into<SharedString>,
    role: TypeRole,
    color: Hsla,
    p: &Paint,
) -> Div {
    wrapping(content, role, color, p).truncate()
}

/// `line`, wrapping onto as many lines as it needs.
pub(crate) fn wrapping(
    content: impl Into<SharedString>,
    role: TypeRole,
    color: Hsla,
    p: &Paint,
) -> Div {
    div()
        .min_w_0()
        .text_role(role, &p.look)
        .text_color(color)
        .child(content.into())
}

/// A record's run as its heading sums it up: the year, how many tracks, how
/// long, and the codec where the run has one.
pub(crate) fn detail(run: &[QueueItem]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(year) = run[0].year.as_ref().filter(|y| !y.is_empty()) {
        parts.push(year.clone());
    }
    parts.push(match run.len() {
        1 => "1 track".into(),
        n => format!("{n} tracks"),
    });
    let total: u64 = run.iter().filter_map(|item| item.duration_ms).sum();
    if total > 0 {
        parts.push(crate::time::clock(total));
    }
    let mut codecs = run.iter().filter_map(|item| item.codec.as_deref());
    if let Some(codec) = codecs.next()
        && codecs.all(|c| c == codec)
    {
        parts.push(codec.to_uppercase());
    }
    parts.join(" · ")
}

/// The glyph with icons on, its word without.
fn glyph(icon: Icon, word: &'static str, role: TypeRole, color: Hsla, p: &Paint) -> AnyElement {
    if p.look.icons {
        KoanIcon::new(icon)
            .role(role)
            .color(color)
            .into_any_element()
    } else {
        div().text_color(color).child(word).into_any_element()
    }
}

/// What every part of one row draws with: the look, where links lead, and
/// the row's own id, which names its parts.
pub(crate) struct Look<'a> {
    pub p: &'a Paint,
    pub nav: &'a Entity<Navigator>,
    pub row: &'a SharedString,
    /// Picked: drawn in `on_selection`, which `p` already is.
    pub picked: bool,
    /// Rows of the queue mark a track waiting to play; a playlist's rows
    /// are not waiting for anything.
    pub waiting: bool,
    /// While picking on a phone, whether the row is ticked: drawn as a
    /// checkbox, and its names are not links.
    pub pick: Option<bool>,
    /// While picking has just changed, how many times it has: its ticks
    /// fade in. A row scrolled in later has its tick already.
    pub pick_in: Option<u64>,
}

/// The kinds of row a queue is laid out in, in the order `laid_out` numbers
/// them.
const ROW_KINDS: [RowKind; 3] = [RowKind::Heading, RowKind::Text, RowKind::Art];

/// How far a row closes up after an edit: the measured heights of the rows
/// that went from above it, and how many of each kind went unmeasured.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Closing {
    measured: Pixels,
    unmeasured: [i32; 3],
}

impl Closing {
    /// Row `key` of kind `kind` counted above: by its measured height, or
    /// by its kind's where it was not on screen.
    fn add(&mut self, key: &str, kind: usize, heights: &HashMap<String, Pixels>) {
        match heights.get(key) {
            Some(h) => self.measured += *h,
            None => self.unmeasured[kind] += 1,
        }
    }

    fn less(self, other: Self) -> Self {
        Self {
            measured: self.measured - other.measured,
            unmeasured: std::array::from_fn(|k| self.unmeasured[k] - other.unmeasured[k]),
        }
    }

    fn by(&self, look: &crate::theme::Look) -> Pixels {
        ROW_KINDS
            .iter()
            .zip(self.unmeasured)
            .fold(self.measured, |by, (kind, n)| {
                by + RowMetrics::height(*kind, look) * n as f32
            })
    }
}

/// The rows of `now` that close up after an edit from `was`, and how far:
/// the rows above each before the edit less those above it after, each
/// at its measured height where `heights` has it.
fn closings(
    was: &[(String, usize)],
    now: &[(String, usize)],
    heights: &HashMap<String, Pixels>,
) -> HashMap<String, Closing> {
    let mut above = Closing::default();
    let mut before: HashMap<&str, Closing> = HashMap::new();
    for (key, kind) in was {
        before.insert(key, above);
        above.add(key, *kind, heights);
    }
    let mut above = Closing::default();
    let mut closing = HashMap::new();
    for (key, kind) in now {
        if let Some(before) = before.get(key.as_str()) {
            let closes = before.less(above);
            if closes != Closing::default() {
                closing.insert(key.clone(), closes);
            }
        }
        above.add(key, *kind, heights);
    }
    closing
}

fn heading_key(first: &str) -> String {
    format!("head:{first}")
}

/// Each row's key and the index in `ROW_KINDS` of its height.
fn laid_out(rows: &[Row], base: &[QueueItem]) -> Vec<(String, usize)> {
    rows.iter()
        .map(|row| match *row {
            Row::Heading { first, .. } => (heading_key(&base[first].queue_item_id), 0),
            Row::Track { ix, grouped } => {
                (base[ix].queue_item_id.clone(), if grouped { 1 } else { 2 })
            }
        })
        .collect()
}

impl Look<'_> {
    fn id(&self, part: &str, ix: usize) -> ElementId {
        ElementId::Name(format!("{}:{part}:{ix}", self.row).into())
    }
}

/// How a track row numbers itself: by disc and track on a record with a
/// second disc, and wider wherever any record in the queue does.
#[derive(Clone, Copy)]
pub(crate) struct Numbering {
    pub by_disc: bool,
    pub wide: bool,
    /// The longest length in the list, in characters: the length column is
    /// as wide as that clock.
    pub longest: usize,
}

/// A track row's heart and transfer.
pub(crate) struct Extras {
    /// `None` for a track the library does not hold, or before it loads.
    pub favourite: Option<bool>,
    pub feed: Option<Entity<Feed>>,
    /// Where its file is, or its transfer's glide.
    pub availability: Option<Availability>,
}

fn link(
    id: ElementId,
    text: impl Into<SharedString>,
    route: Option<Route>,
    look: &Look,
) -> Stateful<Div> {
    let route = route.filter(|_| look.pick.is_none());
    links::link(id, text, route, look.nav, look.p.ink)
}

fn credit(parts: &[CreditPart], fallback: &str, part: &str, look: &Look) -> Vec<AnyElement> {
    let parts = if look.pick.is_some() { &[][..] } else { parts };
    links::credit(
        parts,
        fallback,
        |ix| look.id(part, ix),
        look.nav,
        look.p.ink,
    )
}

/// A phone's pick, while picking: the kōan checkbox at the row's leading
/// edge, ticked as it is picked.
fn picked_circle(row: TableRow, look: &Look) -> TableRow {
    let Some(ticked) = look.pick else {
        return row;
    };
    row.lead(
        PICK,
        div().flex().items_center().child(match look.pick_in {
            Some(changes) => crate::components::FadeIn::new(
                look.id("pick-in", changes as usize),
                crate::components::CheckBox::new(look.id("pick", 0), ticked),
            )
            .into_any_element(),
            None => crate::components::CheckBox::new(look.id("pick", 0), ticked).into_any_element(),
        }),
    )
}

pub(crate) fn heading(
    row: TableRow,
    first: &QueueItem,
    detail: String,
    sleeve: AnyElement,
    look: &Look,
) -> TableRow {
    let p = look.p;
    let (parts, artist) = if first.album_artist.is_empty() {
        (&first.artist_credit, &first.artist)
    } else {
        (&first.album_artist_credit, &first.album_artist)
    };
    let row = if p.a11y {
        row.spoken(crate::components::spoken([
            first.album.as_str(),
            artist.as_str(),
            detail.as_str(),
        ]))
    } else {
        row
    };
    let album = link(
        look.id("album", 0),
        first.album.clone(),
        first.album_id.map(Route::Album),
        look,
    )
    .into_any_element();
    // A phone's heading, beside a larger sleeve, has its credit in `fine`
    // with the figures under it.
    let touch = p.look.touch;
    picked_circle(row, look)
        .lead_exact(RowMetrics::heading_sleeve(&p.look), sleeve)
        .title(names(vec![album], TypeRole::Body, p.strong, p))
        .line(names(
            credit(parts, artist, "artist", look),
            if touch {
                TypeRole::Fine
            } else {
                TypeRole::Meta
            },
            p.muted,
            p,
        ))
        .line(line(detail, TypeRole::Fine, p.muted, p))
}

pub(crate) fn track(
    row: TableRow,
    item: &QueueItem,
    grouped: bool,
    sleeve: Option<AnyElement>,
    numbering: Numbering,
    extras: Extras,
    look: &Look,
) -> TableRow {
    let p = look.p;
    let playing = item.status == EntryStatus::Playing;
    let title_color = match item.status {
        EntryStatus::Playing => p.accent_text,
        EntryStatus::Played => p.muted,
        EntryStatus::Failed => p.bad,
        // A phone's titles are the brightest text, as the iOS app's, and
        // the figures beside them the wash's own colour at a quarter and a
        // half, so the marks among them read as they do there.
        EntryStatus::Queued | EntryStatus::Downloading | EntryStatus::PriorityPending
            if p.look.touch =>
        {
            p.strong
        }
        EntryStatus::Queued | EntryStatus::Downloading | EntryStatus::PriorityPending => p.ink,
    };
    let played = item.status == EntryStatus::Played;
    let length_role = if p.look.touch {
        TypeRole::Fine
    } else {
        TypeRole::Meta
    };
    let (place_color, length_color) = if p.look.touch {
        let step = if played { 0.5 } else { 1.0 };
        (p.strong.opacity(0.25 * step), p.strong.opacity(0.5 * step))
    } else {
        (p.muted, p.muted)
    };
    let place = Text::new(TypeRole::Meta)
        .text_color(if playing { p.accent_text } else { place_color })
        .child(rows::track_place(item, numbering.by_disc));
    // A grouped row names its artists only where they differ from the
    // record's; a row standing alone names its artist and record.
    let secondary = if grouped {
        item.credit_differs
            .then(|| credit(&item.artist_credit, &item.artist, "artist", look))
    } else {
        let mut parts = credit(&item.artist_credit, &item.artist, "artist", look);
        if !item.album.is_empty() {
            parts.push(
                div()
                    .flex_shrink_0()
                    .child("\u{a0}·\u{a0}")
                    .into_any_element(),
            );
            parts.push(
                link(
                    look.id("album", 0),
                    item.album.clone(),
                    item.album_id.map(Route::Album),
                    look,
                )
                .into_any_element(),
            );
        }
        Some(parts)
    };
    // What the track is doing, the Mac's status column: the bars while it
    // plays, moving with the music; a tick once played; the pending square
    // while it waits; next in line to download, or failed.
    let quiet = if look.picked { p.on_selection } else { p.rule };
    // What the mark means, said when the pointer rests on it.
    let meaning = match item.status {
        EntryStatus::Playing => Some("playing"),
        EntryStatus::Played => Some("played"),
        EntryStatus::PriorityPending => Some("downloads next"),
        EntryStatus::Failed => Some("couldn't be played"),
        EntryStatus::Queued | EntryStatus::Downloading if look.waiting => {
            Some("waiting for its download")
        }
        EntryStatus::Queued | EntryStatus::Downloading => None,
    };
    let mark = Text::new(TypeRole::Fine)
        .id(look.id("status", 0))
        .when_some(meaning, |d, meaning| {
            d.tooltip(move |window, cx| {
                crate::components::Tooltip::view(crate::theme::label(meaning), window, cx)
            })
        })
        .map(|d| match item.status {
            // Bars in the look that draws glyphs, as the library's rows:
            // moving with what is heard, so they fall with a pause's fade and
            // lie flat while paused. The word otherwise.
            EntryStatus::Playing if p.look.icons => d.child(crate::levels::bars(p.accent_text)),
            EntryStatus::Playing => d.child(glyph(
                Icon::PlayMark,
                "playing",
                TypeRole::Fine,
                p.accent_text,
                p,
            )),
            EntryStatus::Played => {
                d.child(glyph(Icon::Check, "played", TypeRole::Fine, p.muted, p))
            }
            EntryStatus::PriorityPending => d.child(glyph(
                Icon::Downloads,
                "next",
                TypeRole::Fine,
                p.accent_text,
                p,
            )),
            EntryStatus::Failed => d.child(glyph(
                Icon::WarningFilled,
                "failed",
                TypeRole::Fine,
                p.bad,
                p,
            )),
            EntryStatus::Queued | EntryStatus::Downloading => d
                // A phone's rows carry the availability mark, and a hollow
                // square there reads as a tick to be made.
                .when(p.look.icons && look.waiting && !p.look.touch, |d| {
                    d.child(glyph(Icon::Pending, "", TypeRole::Fine, quiet, p))
                }),
        });
    let row = if p.a11y {
        let length = item.duration_ms.map(crate::time::clock).unwrap_or_default();
        row.spoken(crate::components::spoken([
            item.title.as_str(),
            if grouped && !item.credit_differs {
                ""
            } else {
                item.artist.as_str()
            },
            if grouped { "" } else { item.album.as_str() },
            length.as_str(),
            meaning.unwrap_or(""),
            if extras.favourite == Some(true) {
                "favourite"
            } else {
                ""
            },
            extras
                .availability
                .as_ref()
                .and_then(|a| a.help())
                .unwrap_or(""),
        ]))
    } else {
        row
    };
    // Every list of tracks measures its rows, so titles and credits wrap.
    let row = picked_circle(row.wraps(true), look);
    let row = row.lead(if p.look.icons { MARK } else { MARK_WORD }, mark);
    let row = if grouped {
        row.lead(if numbering.wide { PLACE_WIDE } else { PLACE }, place)
    } else {
        row.lead_exact(
            RowMetrics::sleeve(&p.look),
            sleeve.unwrap_or_else(|| div().into_any_element()),
        )
    };
    let row = row.title(wrapping(item.title.clone(), TypeRole::Body, title_color, p));
    let row = match secondary {
        Some(parts) => row.line(links::name_lines(parts, TypeRole::Meta, p.muted, p)),
        None => row,
    };
    row.figure(
        if p.look.icons {
            AVAILABILITY
        } else {
            AVAILABILITY_WORD
        },
        AvailabilityMark::new(extras.availability.clone())
            .id(look.id("availability", 0))
            .picked(look.picked)
            .into_any_element(),
    )
    // A phone's row is the title and the length: the heart and the format
    // are the menu's and the record's, as on iOS.
    .when(!p.look.touch, |row| {
        row.figure(
            if look.p.look.touch { 44.0 } else { HEART },
            heart(item, &extras, look),
        )
        .figure(
            CODEC,
            Text::new(TypeRole::Fine)
                .tone(Tone::Muted)
                .picked(look.picked)
                .children(item.codec.as_ref().map(|codec| codec.to_uppercase())),
        )
    })
    .figure(
        numbering.longest as f32 * ADVANCE * length_role.points() + LENGTH_PAD,
        div()
            .text_role(length_role, &p.look)
            .text_color(length_color)
            .child(item.duration_ms.map(crate::time::clock).unwrap_or_default()),
    )
}

/// The heart, as the Mac's: shown while the track is a favourite or the row
/// is under the pointer, and toggling it.
fn heart(item: &QueueItem, extras: &Extras, look: &Look) -> AnyElement {
    let slot = div().flex().justify_center();
    let (Some(track), Some(favourite), Some(feed)) =
        (item.track_id, extras.favourite, extras.feed.clone())
    else {
        return slot.into_any_element();
    };
    slot.child(
        crate::components::Heart::new(look.id("heart", 0), favourite)
            .role(TypeRole::Fine)
            .when(!favourite && !look.p.look.touch, |d| {
                // The row's own group, which `TableRow` names for every row.
                d.invisible()
                    .group_hover(crate::components::ROW_GROUP, |s| s.visible())
            })
            .on_click(move |_, _, cx| {
                feed.update(cx, |feed, cx| {
                    feed.toggle_favourite(Playable::Track(track), cx)
                });
            }),
    )
    .into_any_element()
}

impl Focusable for QueueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QueueView {
    /// Scrolls to the playing row and follows it, as the crosshair does.
    fn jump_to_playing(&mut self, cx: &mut Context<Self>) {
        if !self.following {
            self.toggle_follow(cx);
        } else if let Some((_, row)) = self.playing_row(cx) {
            self.list.centre(row);
            cx.notify();
        }
    }

    /// The cursor's row: the track playing, or the one the player waits
    /// on while it downloads or after it failed, which a row's status names
    /// otherwise.
    fn playing_row(&self, cx: &App) -> Option<(String, usize)> {
        let id = cx
            .global::<Mirror>()
            .playback
            .read(cx)
            .0
            .queue_item_id
            .clone()?;
        let row = *self.queue.read(cx).track_rows.get(&id)?;
        Some((id, row))
    }

    /// The crosshair: jump to the playing track and follow it, or stop.
    fn toggle_follow(&mut self, cx: &mut Context<Self>) {
        if self.following {
            self.following = false;
        } else if let Some((id, row)) = self.playing_row(cx) {
            self.list.centre(row);
            self.following = true;
            self.followed = Some(id);
            self.followed_row = Some(row);
        }
        cx.notify();
    }

    /// While following, a new playing track is brought into view; with no
    /// track under the cursor there is nothing to follow.
    fn follow(&mut self, cx: &mut Context<Self>) {
        if !self.following {
            return;
        }
        match self.playing_row(cx) {
            None => self.following = false,
            // Revealed when it changes, and when an edit moves it.
            Some((id, row)) => {
                if self.followed.as_ref() != Some(&id) || self.followed_row != Some(row) {
                    self.list.centre(row);
                    self.followed = Some(id);
                    self.followed_row = Some(row);
                    cx.notify();
                }
            }
        }
    }
}

/// Why the dice cannot shuffle the rest of the queue now, the Mac's
/// `queueDiceRefusal`: shuffle play keeps an order of its own beside the
/// queue, and with nothing after the cursor there is nothing to shuffle.
fn dice_refusal(now: &koan_runtime::NowPlaying) -> Option<&'static str> {
    if now.shuffle {
        Some("shuffle play is on: turn it off to shuffle the queue itself")
    } else if !now.queue_shufflable {
        Some("nothing after this track to shuffle")
    } else {
        None
    }
}

impl QueueView {
    /// The page's header, the Mac's: what the queue is (a playlist or a
    /// record it follows, or the queue), how many tracks and how long, and
    /// what can be done to it as a whole.
    fn header(&self, cx: &mut Context<Self>) -> PageHeader {
        let queue = self.queue.read(cx);
        let count = queue.items.len() as u64;
        let total: u64 = queue.items.iter().filter_map(|item| item.duration_ms).sum();
        let title = match &cx.global::<Mirror>().lock.read(cx).0 {
            Some(QueueLock::Playlist { playlist }) => format!("playing {}", playlist.name),
            Some(QueueLock::Album { album }) => format!("playing {}", album.title),
            None => "queue".into(),
        };
        let mut detail = crate::library::chrome::count(count, "track", "tracks");
        if total > 0 {
            detail = format!("{detail} · {}", crate::time::clock(total));
        }
        PageHeader::data(title).detail(detail)
    }

    /// A phone's bar while picking, along the page's foot as the iOS app's:
    /// how many are picked, adding them to a playlist, removing them, and
    /// done.
    fn pick_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let picked = self.selected.len();
        let view = cx.entity();
        let tracks: std::sync::Arc<[Playable]> = {
            let queue = self.queue.read(cx);
            self.selected_ids(cx)
                .iter()
                .filter_map(|id| queue.items.get(*queue.at.get(id)?)?.track_id)
                .map(Playable::Track)
                .collect()
        };
        let mut bar = SelectionBar::new(if picked == 0 {
            "select items".to_owned()
        } else {
            format!("{picked} selected")
        });
        if let Some((lib, _)) = self.lib.as_ref().filter(|_| !tracks.is_empty()) {
            let lib = lib.clone();
            let end = view.clone();
            bar = bar.icon_verb(
                "queue-pick-playlist",
                Icon::Playlist,
                "playlist",
                false,
                move |_, window, cx| {
                    let end = end.clone();
                    let after: actions::After = Some(std::rc::Rc::new(move |cx: &mut App| {
                        end.update(cx, |this, cx| {
                            this.set_picking(false, cx);
                            this.selected.clear();
                            cx.notify();
                        })
                    }));
                    crate::library::pick_playlist::open(&lib, tracks.clone(), after, window, cx);
                },
            );
        }
        let (remove, done) = (view.clone(), view);
        bar.icon_verb(
            "queue-pick-remove",
            Icon::Remove,
            "remove",
            picked == 0,
            move |_, _, cx| {
                remove.update(cx, |this, cx| {
                    let ids = this.selected_ids(cx);
                    this.remove(ids, cx);
                    this.set_picking(false, cx);
                    cx.notify();
                })
            },
        )
        .on_done(move |_, _, cx| {
            done.update(cx, |this, cx| {
                this.set_picking(false, cx);
                this.selected.clear();
                cx.notify();
            })
        })
        .into_any_element()
    }

    /// The queue's controls in the window's toolbar, the Mac's: while rows
    /// are picked, how many and what to do with them; then jump to playing,
    /// the dice, grouping, undo and redo, and the rest under ⋯.
    pub fn controls(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let queue = self.queue.read(cx);
        let count = queue.items.len() as u64;
        // What was asked for, not what is laid out yet.
        let grouped = window_state::GROUPED.load(std::sync::atomic::Ordering::Relaxed);
        let saveable = queue.items.iter().any(|i| i.track_id.is_some());
        let picked = self.selected.len();
        let view = cx.entity();
        let touch = cx.global::<crate::theme::KoanTheme>().touch;
        let mut controls = ToolbarGroup::new();
        // Under touch, picking is a mode of its own, entered by Select and
        // left by it or by the bar's Done, as the iOS app's; the bar along
        // the page's foot says what is picked and what to do with it.
        if touch {
            let pick = view.clone();
            let picking = self.picking;
            controls = controls.child(
                IconToggle::new("queue-select", Icon::Select, "select", picking)
                    .disabled(count == 0 && !picking)
                    .on_change(move |on, _, cx| {
                        let on = *on;
                        pick.update(cx, |this, cx| {
                            this.set_picking(on, cx);
                            this.selected.clear();
                            cx.notify();
                        })
                    }),
            );
        }
        if picked > 0 && !touch {
            let (clear, remove) = (view.clone(), view.clone());
            controls = controls
                .child(
                    ToolbarSelection::new(format!("{picked} selected"))
                        .action("queue-deselect", "clear", move |_, _, cx| {
                            clear.update(cx, |this, cx| {
                                this.selected.clear();
                                cx.notify();
                            })
                        })
                        .action("queue-remove", "remove", move |_, _, cx| {
                            remove.update(cx, |this, cx| {
                                let ids = this.selected_ids(cx);
                                this.remove(ids, cx);
                            })
                        }),
                )
                .spacer();
        }
        let (jump, regroup) = (view.clone(), view.clone());
        controls
            .child(
                IconToggle::new(
                    "queue-follow",
                    Icon::JumpToPlaying,
                    if self.following {
                        "following what's playing"
                    } else {
                        "jump to what's playing and follow it"
                    },
                    self.following,
                )
                .disabled(count == 0)
                .on_change(move |_, _, cx| jump.update(cx, |this, cx| this.toggle_follow(cx))),
            )
            .child(
                // Refused as the Mac refuses it, and saying why.
                ToolbarButton::new(
                    "queue-dice",
                    Icon::Reshuffle,
                    self.dice.unwrap_or("shuffle the rest of the queue"),
                )
                .disabled(self.dice.is_some())
                .on_click(|_, _, cx| command(cx, "shuffle queue", |e| e.shuffle_queue())),
            )
            .child(
                IconToggle::new("queue-group", Icon::Album, "group by album", grouped).on_change(
                    move |on, window, cx| {
                        let on = *on;
                        regroup.update(cx, |this, cx| this.set_grouped(on, window, cx))
                    },
                ),
            )
            .child(
                ToolbarButton::new("queue-undo", Icon::Undo, "undo")
                    .help(crate::platform::actions::help("undo", &Undo, cx))
                    .on_click(|_, _, cx| command(cx, "undo", |e| e.undo(None))),
            )
            .child(
                ToolbarButton::new("queue-redo", Icon::Redo, "redo")
                    .help(crate::platform::actions::help("redo", &Redo, cx))
                    .on_click(|_, _, cx| command(cx, "redo", |e| e.redo(None))),
            )
            .child(more(count, saveable))
            .into_any_element()
    }
}

/// The queue's ⋯: saving it as a playlist, and clearing it. Its tracks are
/// read when "save" is chosen.
fn more(count: u64, saveable: bool) -> impl IntoElement {
    ToolbarMenu::new(
        "queue-more",
        ToolbarButton::new("queue-more-trigger", Icon::More, "more"),
        move |dismiss, _, _| {
            let close = dismiss.clone();
            MenuPanel::new()
                .child(
                    MenuRow::new("queue-save", "save as playlist…")
                        .disabled(!saveable)
                        .on_click(move |_, window, cx| {
                            close(window, cx);
                            let ids: Vec<i64> = cx
                                .global::<Mirror>()
                                .queue
                                .read(cx)
                                .items
                                .iter()
                                .filter_map(|i| i.track_id)
                                .collect();
                            save(ids, window, cx);
                        }),
                )
                .child(
                    MenuRow::new("queue-clear", "clear queue…")
                        .disabled(count == 0)
                        .on_click(move |_, window, cx| {
                            dismiss(window, cx);
                            clear(count, window, cx);
                        }),
                )
        },
    )
}

/// Asks for a name, then makes a playlist of the queue's tracks in order.
fn save(track_ids: Vec<i64>, window: &mut Window, cx: &mut App) {
    let n = track_ids.len() as u64;
    crate::components::sheet::name(
        "save the queue as a playlist",
        "save",
        "",
        move |name| {
            vec![
                format!(
                    "A playlist named “{name}” is made of the queue's {}, in order.",
                    crate::library::chrome::count(n, "track", "tracks")
                )
                .into(),
            ]
        },
        window,
        cx,
        move |name, cx| {
            let ids = track_ids.clone();
            command(cx, "save the queue as a playlist", move |e| {
                e.create_playlist(name, ids)
            });
        },
    );
}

/// Asks before emptying the queue, saying how much goes; undo brings it back.
fn clear(count: u64, window: &mut Window, cx: &mut App) {
    crate::components::sheet::confirm(
        crate::components::sheet::Confirm {
            title: "clear the queue".into(),
            verb: "clear".into(),
            destructive: true,
            lines: vec![
                format!(
                    "{} leave the queue, and playback stops.",
                    crate::library::chrome::count(count, "track", "tracks")
                )
                .into(),
            ],
            note: Some("Undo puts them back.".into()),
        },
        window,
        cx,
        |cx| command(cx, "clear queue", |e| e.clear_queue()),
    );
}

impl QueueView {
    /// A drag over the page, wherever the rows' own handlers did not take
    /// it: outside the page the insertion line goes, and below the last row
    /// it moves to the end, however fast the pointer left the row above.
    fn drag_over_page(
        &mut self,
        page: Bounds<Pixels>,
        at: Point<Pixels>,
        count: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(wanted) = drag_over_page(&self.list, page, at, count) else {
            return;
        };
        if self.drop_at != wanted {
            self.drop_at = wanted;
            if wanted.is_some() {
                cx.perform_haptic(HapticFeedback::Selection);
            }
            cx.notify();
        }
    }
}

/// Where a drag over a page of `count` rows in `list` (the queue's or a
/// playlist's), outside the rows, puts the insertion point; see
/// `page_drop`.
pub(crate) fn drag_over_page(
    list: &crate::components::RowListState,
    page: Bounds<Pixels>,
    at: Point<Pixels>,
    count: usize,
) -> Option<Option<usize>> {
    let first = list.row_bounds(0).filter(|_| count > 0).map(|b| b.top());
    let last = count
        .checked_sub(1)
        .and_then(|last| list.row_bounds(last))
        .map(|b| b.bottom());
    page_drop(page.contains(&at), first, last, at.y, count)
}

/// Where a drag over a page, outside its rows, puts the insertion point:
/// none outside the page, the start above the first row drawn (`first`,
/// its top edge), the end below the last (`last`, its bottom edge), and
/// otherwise what the rows said, which is `None` here.
fn page_drop(
    inside: bool,
    first: Option<Pixels>,
    last: Option<Pixels>,
    y: Pixels,
    count: usize,
) -> Option<Option<usize>> {
    if !inside {
        Some(None)
    } else if first.is_some_and(|top| y < top) {
        Some(Some(0))
    } else if last.is_some_and(|bottom| y > bottom) {
        Some(Some(count))
    } else {
        None
    }
}

impl Render for QueueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Paint::of(window, cx);
        // Titles wrap, onto more lines at a larger text size.
        self.list.at_text_scale(p.look.scale.text);
        let top = self.list.top().item_ix;
        self.keep_top(top, cx);
        let count = self.rows(cx).len();
        let view = cx.entity();
        if self.drop_at.is_some() && !cx.has_active_drag() {
            self.drop_at = None;
        }
        div()
            .id("queue")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            // A scroll of the person's own stops following.
            .on_scroll(cx.listener(|this, _: &ScrollEvent, _, cx| {
                if this.following {
                    this.following = false;
                    cx.notify();
                }
            }))
            // The menu key: the row under the cursor, before the list's menu
            // on this element opens over it.
            .capture_action(cx.listener(
                |this, _: &crate::components::list_actions::ShowMenu, _, cx| {
                    this.menu_row = this.cursor.as_ref().and_then(|r| this.row_of(r, cx));
                    // On screen, so the menu opens over it.
                    if let Some(row) = this.menu_row {
                        this.list.reveal(row);
                        cx.notify();
                    }
                },
            ))
            .on_action(cx.listener(Self::play_selected))
            .on_action(cx.listener(Self::remove_selected))
            .on_action(cx.listener(Self::select_previous))
            .on_action(cx.listener(Self::select_next))
            .on_action(cx.listener(Self::extend_previous))
            .on_action(cx.listener(Self::extend_next))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(|this, _: &ClearSelection, _, cx| {
                this.selected.clear();
                cx.notify();
            }))
            // Moving the view by hand stops following, as a scroll does.
            .on_action(cx.listener(|this, _: &TopOfQueue, _, cx| {
                this.following = false;
                this.list.scroll_to_top();
                this.top = None;
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &EndOfQueue, _, cx| {
                this.following = false;
                if let Some(last) = this.rows(cx).len().checked_sub(1) {
                    this.list.reveal(last);
                    cx.notify();
                }
            }))
            // Files from outside: indexed where they lie and appended.
            .on_drop(cx.listener(|_, paths: &ExternalPaths, _, cx| {
                drop::queue_files(&engine(cx), paths.paths().to_vec(), cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            // One menu for the list, on the row the secondary click landed on:
            // cleared as the press arrives, set by the row it reaches.
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, _, _| {
                if event.button == MouseButton::Right {
                    this.menu_row = None;
                }
            }))
            // A drag that leaves the queue takes its insertion line with it,
            // so a drag released elsewhere leaves none behind; one in the
            // blank space under the last row lands at the end.
            .on_drag_move::<PlayableDrag>(cx.listener(
                move |this, event: &DragMoveEvent<PlayableDrag>, _, cx| {
                    this.drag_over_page(event.bounds, event.event.position, count, cx)
                },
            ))
            .on_drag_move::<DraggedRows>(cx.listener(
                move |this, event: &DragMoveEvent<DraggedRows>, _, cx| {
                    this.drag_over_page(event.bounds, event.event.position, count, cx)
                },
            ))
            // Below the last row: the end of the queue.
            .on_drop(cx.listener(move |this, _: &DraggedRows, _, cx| {
                let dest = this.drop_at.unwrap_or(count);
                this.drop_rows(dest, cx);
            }))
            .on_drop(cx.listener(move |this, dragged: &PlayableDrag, _, cx| {
                let dest = this.drop_at.unwrap_or(count);
                this.drop_library(dragged, dest, cx);
            }))
            .on_drag_move::<PlaylistDrag>(cx.listener(
                move |this, event: &DragMoveEvent<PlaylistDrag>, _, cx| {
                    this.drag_over_page(event.bounds, event.event.position, count, cx)
                },
            ))
            .on_drop(cx.listener(move |this, dragged: &PlaylistDrag, _, cx| {
                let dest = this.drop_at.unwrap_or(count);
                this.drop_library(&dragged.as_library(), dest, cx);
            }))
            .child({
                // The heading scrolls away with the rows, which pass under
                // the toolbar.
                let away = count > 0;
                if away {
                    Page::bare()
                } else {
                    Page::new(self.header(cx))
                }
                .body(if count == 0 {
                    self.empty_state().into_any_element()
                } else {
                    let rows = view.clone();
                    let head = view.clone();
                    RowList::new(&self.list, move |row, window, cx| {
                        rows.update(cx, |this, cx| this.render_row(row, &p, window, cx))
                    })
                    .when(away, |list| {
                        list.under_bar().lead(move |window, cx| {
                            let look = crate::theme::Look::of(window, cx);
                            head.update(cx, |this, cx| {
                                crate::components::page_head(this.header(cx), &look)
                                    .into_any_element()
                            })
                        })
                    })
                    .follow(&self.spot)
                    .named("queue")
                    .into_any_element()
                })
            })
            .when(p.look.touch && self.picking, |page| {
                page.child(self.pick_bar(cx))
            })
            .koan_context_menu_at("queue-menu", Some(self.spot.clone()), window, cx, {
                let view = view.clone();
                move |menu, _, cx| row_menu(menu, &view, cx)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A row below a removed one closes up by the removed row's measured
    /// height, a wrapped row's two lines, not its kind's one; a removed row
    /// never measured counts at its kind's.
    #[test]
    fn rows_close_up_by_what_went_as_measured() {
        let rows = |keys: &[(&str, usize)]| -> Vec<(String, usize)> {
            keys.iter()
                .map(|(k, kind)| (k.to_string(), *kind))
                .collect()
        };
        let was = rows(&[("a", 1), ("b", 1), ("c", 1), ("d", 1)]);
        let now = rows(&[("a", 1), ("d", 1)]);
        let heights: HashMap<String, Pixels> = [
            ("b".to_string(), Pixels::from(64.)),
            ("a".to_string(), Pixels::from(32.)),
        ]
        .into_iter()
        .collect();
        let closing = closings(&was, &now, &heights);
        assert_eq!(closing.get("a"), None, "nothing went above it");
        assert_eq!(
            closing["d"],
            Closing {
                measured: Pixels::from(64.),
                unmeasured: [0, 1, 0],
            },
            "b as measured, c at its kind's height"
        );
    }

    /// A row goes only when a finger lets go of it: past a quarter of the
    /// width, or flicked. A swipe the system cut short leaves it.
    #[test]
    fn a_swipe_the_system_takes_away_removes_nothing() {
        use koan_kit::app::platform::TouchPhase;
        let width = Pixels::from(375.);
        let away = |phase, dx: f32, speed| swiped_away(phase, Pixels::from(dx), speed, width);
        assert!(away(TouchPhase::Ended, -100., 0.));
        assert!(away(TouchPhase::Ended, -30., -1200.));
        assert!(!away(TouchPhase::Ended, -30., -100.));
        assert!(!away(TouchPhase::Cancelled, -100., 0.));
        assert!(!away(TouchPhase::Cancelled, -300., -1200.));
    }

    /// Below the last row the drop is at the end and above the first at the
    /// start, whatever row the pointer last crossed; outside the page there
    /// is none; over the rows, theirs.
    #[test]
    fn the_blank_around_the_rows_is_the_start_or_the_end() {
        let at = |y: f32| Pixels::from(y);
        let rows = (Some(at(40.)), Some(at(200.)));
        assert_eq!(page_drop(true, rows.0, rows.1, at(260.), 5), Some(Some(5)));
        assert_eq!(page_drop(false, rows.0, rows.1, at(260.), 5), Some(None));
        assert_eq!(page_drop(true, rows.0, rows.1, at(120.), 5), None);
        // Above the first row, under the header: the start.
        assert_eq!(page_drop(true, rows.0, rows.1, at(20.), 5), Some(Some(0)));
        // The first and last rows off screen: the list fills the page,
        // nothing is blank.
        assert_eq!(page_drop(true, None, None, at(260.), 5), None);
        assert_eq!(page_drop(true, None, None, at(20.), 5), None);
    }
}
