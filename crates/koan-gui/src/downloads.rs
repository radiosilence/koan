//! The downloads page: what koan is fetching from the server, and what it
//! just finished or failed to fetch, until those are cleared. The first place
//! to look when something does not play: a transfer that has stopped moving
//! says so, its rate falling to nothing while its bar stays put, and a
//! failure keeps its reason.
//!
//! The list follows the Transfers slice, which moves a handful of times in a
//! transfer's life, and below it every track still waiting its turn, asked
//! for or fetched to play, in the order the download queue will take them:
//! the queue hands a worker one at a time, so a record asked for whole is a
//! few transfers and the rest waiting. Read again whenever the transfers
//! move, the queue is edited or another track plays, which reorders them.
//!
//! The heading says what is still to come against the cache: the bytes
//! running transfers have left and an estimate for those waiting (from each
//! track's bit rate and length), how long that takes at the rate they are
//! arriving, and whether it is more than the cache keeps. Under it the cache
//! as a bar: pinned downloads, which stay until unpinned or removed, those
//! fetched to play, which eviction takes, and kept covers, against the limit.
//! A running row's bar is its transfer's glide
//! (`transfers::bar`): the share at each reading and the rate the bytes
//! arrive at, drawn on the GPU between readings with no frame drawn. The rate
//! beside it is the Figures slice's, about fifteen readings a second.
//!
//! Every write says what it changes first: cancelling fails the queue
//! entries waiting on the track, removing a file deletes it, and clearing
//! forgets the settled rows.

use koan_kit::app::*;
use koan_runtime::{CacheUsage, Transfer, TransferFigure, TransferState, WaitingDownload};

use crate::components::sheet as ask;
use crate::components::{
    Button, ButtonKind, EmptyState, Page, PageHeader, ProgressBar, RowKind, ScrollArea, TableRow,
    UsageBar,
};
use crate::components::{Stack, Text};
use crate::engine::{command, engine};
use crate::mirror::{Mirror, Slice};
use crate::navigator::{Navigator, Route};
use crate::paint::Paint;
use crate::theme::Tone;
use crate::theme::{Icon, TypeRole};
use crate::time::{bytes, eta};

/// The status column's width, in points: "12.3 MB/s · 45.6 of 78.9 MB · 2 min".
const STATUS: f32 = 240.0;
/// The bar's, beside it.
const BAR: f32 = 80.0;
/// A row's verb.
const VERB: f32 = 64.0;
/// On a phone, one short column in place of the bar and the status: the
/// bar while running, otherwise the size or the state in a word.
const COMPACT_STATUS: f32 = 64.0;
/// On a phone, the verb as its glyph alone.
const COMPACT_VERB: f32 = 44.0;
/// The least time between two reads of the cache by kind.
const USAGE_EVERY: std::time::Duration = std::time::Duration::from_secs(1);
/// The waiting downloads listed, at most: the rest are counted under them.
const WAITING_SHOWN: u32 = 200;

pub struct DownloadsPage {
    nav: Entity<Navigator>,
    transfers: Entity<Slice<Vec<Transfer>>>,
    figures: Entity<Slice<Vec<TransferFigure>>>,
    cache: Entity<Slice<u64>>,
    connection: Entity<Slice<Option<koan_runtime::ConnectionInfo>>>,
    /// The cache by kind and its limit: read as the page opens and again
    /// whenever the cache's size moves.
    usage: CacheUsage,
    /// A read under way, and whether another was asked for meanwhile: the
    /// Cache slice moves with every cover the preload keeps, so reads are
    /// coalesced, one at a time and at most one a `USAGE_EVERY`.
    usage_reading: bool,
    usage_again: bool,
    _usage: Task<()>,
    /// Downloads asked for that have not arrived, listed or waiting their
    /// turn: read again whenever the transfers move.
    owed: u32,
    /// The first tracks waiting their turn, in the order they will be
    /// fetched, how many wait in all and what they come to.
    waiting: Vec<WaitingDownload>,
    waiting_count: u32,
    waiting_bytes: u64,
    /// The queue entry playing when the waiting list was last read: another
    /// one puts its track first.
    playing: Option<String>,
    /// Reads are numbered as asked, and one is taken only if it is newer
    /// than the last taken: they run side by side and may land out of order.
    asked: u64,
    taken: u64,
    /// Tracks cancelled from the waiting list, hidden until a read asked
    /// after the cancel landed is taken (the number, once it is asked).
    cancelled: Vec<(i64, Option<u64>)>,
    _owed: Task<()>,
    _recheck: Task<()>,
    focus: FocusHandle,
    /// The keyboard's place in the list.
    cursor: crate::components::ListCursor,
    /// Where the cursor was laid out, for the menu key and the scroll.
    spot: crate::components::CursorSpot,
    /// The list holds the keyboard, as of the last frame.
    keyed: bool,
    /// How many transfers the list shows, as of the last frame.
    count: usize,
    /// Where the cursor was as of the last frame, and the track under it:
    /// a row moves when its transfer starts or finishes, and the cursor
    /// goes with the track rather than staying on its old place.
    cursor_seen: Option<(usize, i64)>,
    target: Option<String>,
    _subscriptions: [Subscription; 8],
}

fn remote(cx: &App) -> bool {
    cx.global::<Mirror>().devices.read(cx).0.target.is_some()
}

impl DownloadsPage {
    pub fn new(nav: &Entity<Navigator>, cx: &mut Context<Self>) -> Self {
        let mirror = cx.global::<Mirror>().clone();
        let mut page = Self {
            nav: nav.clone(),
            _subscriptions: [
                cx.observe(&mirror.devices, |this, devices, cx| {
                    let target = devices.read(cx).0.target.as_ref();
                    if target != this.target.as_ref() {
                        this.target = target.cloned();
                        this._owed = this.read_owed(cx);
                        cx.notify();
                    }
                }),
                cx.observe(&mirror.transfers, |this, _, cx| {
                    this._owed = this.read_owed(cx);
                    cx.notify();
                }),
                // The rates; a running row's bar takes frames of its own.
                cx.observe(&mirror.figures, |_, _, cx| cx.notify()),
                cx.observe(&mirror.cache, |this, _, cx| {
                    this.ask_usage(cx);
                    cx.notify();
                }),
                // A pin or an unpin moves bytes between the bar's kinds
                // without changing the total, and is a library write.
                cx.observe(&mirror.library, |this, _, cx| this.ask_usage(cx)),
                cx.observe(&mirror.connection, |_, _, cx| cx.notify()),
                // Another track playing goes first, and an edited queue
                // waits in its new order.
                cx.observe(&mirror.playback, |this, playback, cx| {
                    let playing = playback.read(cx).0.queue_item_id.clone();
                    if this.playing != playing {
                        this.playing = playing;
                        this._owed = this.read_owed(cx);
                    }
                }),
                cx.observe(&mirror.queue, |this, _, cx| {
                    this._owed = this.read_owed(cx);
                }),
            ],
            target: mirror.devices.read(cx).0.target.clone(),
            transfers: mirror.transfers,
            figures: mirror.figures,
            cache: mirror.cache,
            connection: mirror.connection,
            usage: CacheUsage::default(),
            usage_reading: false,
            usage_again: false,
            _usage: Task::ready(()),
            owed: 0,
            waiting: Vec::new(),
            waiting_count: 0,
            waiting_bytes: 0,
            playing: None,
            asked: 0,
            taken: 0,
            cancelled: Vec::new(),
            _owed: Task::ready(()),
            _recheck: Task::ready(()),
            focus: cx.focus_handle().tab_stop(true),
            cursor: Default::default(),
            spot: Default::default(),
            keyed: false,
            count: 0,
            cursor_seen: None,
        };
        page._owed = page.read_owed(cx);
        page.ask_usage(cx);
        page
    }

    /// Reads the cache by kind, or, with a read under way, reads again once
    /// it and a pause have passed.
    fn ask_usage(&mut self, cx: &mut Context<Self>) {
        if self.usage_reading {
            self.usage_again = true;
            return;
        }
        self.usage_reading = true;
        let read = engine(cx).cache_usage();
        self._usage = cx.spawn(async move |this, cx| {
            let usage = read.await;
            this.update(cx, |this, cx| {
                if let Ok(usage) = usage
                    && this.usage != usage
                {
                    this.usage = usage;
                    cx.notify();
                }
            })
            .ok();
            cx.background_executor().timer(USAGE_EVERY).await;
            this.update(cx, |this, cx| {
                this.usage_reading = false;
                if std::mem::take(&mut this.usage_again) {
                    this.ask_usage(cx);
                }
            })
            .ok();
        });
    }

    fn read_owed(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.asked += 1;
        let number = self.asked;
        if remote(cx) {
            self.taken = number;
            self.waiting.clear();
            self.waiting_count = 0;
            self.waiting_bytes = 0;
            self.owed = 0;
            return Task::ready(());
        }
        let read = engine(cx).owed_downloads(WAITING_SHOWN);
        cx.spawn(async move |this, cx| {
            let Ok(owed) = read.await else { return };
            this.update(cx, |this, cx| {
                if number <= this.taken {
                    return;
                }
                this.taken = number;
                this.cancelled
                    .retain(|(_, after)| after.is_none_or(|after| after > number));
                if this.owed != owed.owed
                    || this.waiting_count != owed.waiting_count
                    || this.waiting_bytes != owed.waiting_bytes
                    || this.waiting != owed.waiting
                {
                    this.owed = owed.owed;
                    this.waiting_count = owed.waiting_count;
                    this.waiting_bytes = owed.waiting_bytes;
                    this.waiting = owed.waiting;
                    cx.notify();
                }
            })
            .ok();
        })
    }

    /// Every row the list shows: the transfers, then what waits its turn,
    /// each waiting one with its estimated size. A waiting track a transfer
    /// has taken since the list was read is the transfer's row alone, and
    /// one just cancelled is gone.
    ///
    /// In the order things happen: what is arriving now, what waits its
    /// turn, then what finished or failed, which matters least.
    /// The second value is how many rows come before the finished ones.
    fn listed(&self, cx: &App) -> (Vec<Row>, usize) {
        let transfers = &self.transfers.read(cx).0;
        let transfer = |t: &Transfer| Row {
            transfer: t.clone(),
            estimate: None,
            waiting: false,
        };
        let mut rows: Vec<Row> = transfers
            .iter()
            .filter(|t| !t.state.is_settled())
            .map(transfer)
            .collect();
        rows.extend(
            self.waiting
                .iter()
                .filter(|w| {
                    let id = w.transfer.track_id;
                    !transfers.iter().any(|t| t.track_id == id)
                        && !self.cancelled.iter().any(|(c, _)| *c == id)
                })
                .map(|w| Row {
                    transfer: w.transfer.clone(),
                    estimate: w.estimated_bytes,
                    waiting: true,
                }),
        );
        let unsettled = rows.len();
        rows.extend(
            transfers
                .iter()
                .filter(|t| t.state.is_settled())
                .map(transfer),
        );
        (rows, unsettled)
    }

    /// Stop downloads the person no longer wants. A waiting one leaves the
    /// list at once, since no transfer settles to say so.
    fn cancel(&mut self, id: i64, cx: &mut Context<Self>) {
        if let Some(gone) = self.waiting.iter().find(|w| w.transfer.track_id == id) {
            self.waiting_count = self.waiting_count.saturating_sub(1);
            self.waiting_bytes = self
                .waiting_bytes
                .saturating_sub(gone.estimated_bytes.unwrap_or(0));
            self.cancelled.push((id, None));
            cx.notify();
        }
        let cancel = engine(cx).cancel_downloads(vec![id]);
        // Its own task: a read the slices ask for meanwhile replaces
        // `_owed`, and this one must still be asked once the cancel landed.
        self._recheck = cx.spawn(async move |this, cx| {
            if let Err(e) = cancel.await {
                log::warn!("cancel download: {e}");
            }
            this.update(cx, |this, cx| {
                let read = this.read_owed(cx);
                let number = this.asked;
                for (c, after) in &mut this.cancelled {
                    if *c == id {
                        *after = Some(number);
                    }
                }
                this._recheck = read;
            })
            .ok();
        });
    }

    /// Nothing can be fetched now: waiting downloads wait for the server.
    fn out_of_reach(&self, cx: &App) -> bool {
        self.connection
            .read(cx)
            .0
            .as_ref()
            .is_some_and(|c| c.out_of_reach)
    }

    fn header(&self, settled: usize, cx: &mut Context<Self>) -> PageHeader {
        let used = self.cache.read(cx).0;
        let figures = self.figures.read(cx).0.clone();
        let transfers = self.transfers.read(cx).0.clone();
        let coming = Coming::of(&transfers, &figures, self.waiting_bytes);
        if remote(cx) {
            return PageHeader::new("downloads").detail(
                Stack::column().children(
                    coming
                        .said()
                        .into_iter()
                        .map(|text| Text::new(TypeRole::Control).tone(Tone::Muted).child(text)),
                ),
            );
        }
        let limit = self.usage.limit;
        let cache = match limit {
            _ if used == 0 => "nothing cached".to_string(),
            // A limit of nothing keeps only what is playing and next.
            Some(0) => format!("{} cached, kept only while needed", bytes(used)),
            Some(limit) => format!("{} cached of {}", bytes(used), bytes(limit)),
            None => format!("{} cached", bytes(used)),
        };
        // What all of it would leave in the cache, past what it keeps: the
        // oldest plays go first, but what was asked for stays.
        let overflows = matches!(limit, Some(limit) if limit > 0 && used + coming.bytes > limit);
        // What is listed but not here, said first: a page of rows is
        // otherwise easily taken for music already on this device.
        // Queued: what waits its turn and what is on its way now. A failed
        // download waits for a retry, not in the queue; its row says so.
        let queued = self.waiting_count
            + transfers
                .iter()
                .filter(|t| matches!(t.state, TransferState::Queued | TransferState::Running))
                .count() as u32;
        let owed = match (queued, self.out_of_reach(cx)) {
            (0, _) => None,
            (n, true) => Some(format!("{n} queued, waiting for your server")),
            (n, false) => Some(format!("{n} queued")),
        };
        let line = |text: String, tone: Tone| Text::new(TypeRole::Control).tone(tone).child(text);
        let detail = Stack::column()
            .children(
                owed.into_iter()
                    .chain(coming.said())
                    .map(|text| line(text, Tone::Muted)),
            )
            .child(line(cache, Tone::Muted))
            .children(overflows.then(|| line("more than the cache keeps".to_owned(), Tone::Bad)))
            .children(usage_bar(&self.usage));
        let header = PageHeader::new("downloads").detail(detail);
        if settled == 0 {
            return header;
        }
        header.action(
            Button::new("clear-finished", ButtonKind::Compact)
                .icon(Icon::Clear)
                .label("clear finished")
                .on_click(move |_, window, cx| ask_clear_settled(settled, window, cx)),
        )
    }

    /// The record a transfer came off, which is where to find it.
    fn open(nav: &Entity<Navigator>, album: Option<i64>, cx: &mut App) {
        if let Some(album) = album {
            nav.update(cx, |nav, cx| {
                if nav.go(Route::Album(album)) {
                    cx.notify();
                }
            });
        }
    }

    fn row(
        &self,
        index: usize,
        listed: &Row,
        p: &Paint,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (t, estimate, waiting) = (&listed.transfer, listed.estimate, listed.waiting);
        let id = t.track_id;
        let page = cx.entity().downgrade();
        let controlled = remote(cx);
        let figure = self
            .figures
            .read(cx)
            .0
            .iter()
            .find(|f| f.track_id == id)
            .cloned();
        let (status_text, warns) = match t.state {
            TransferState::Queued if !controlled && self.out_of_reach(cx) => {
                ("waiting for your server".to_owned(), false)
            }
            TransferState::Queued => (
                estimate.map_or_else(
                    || "waiting".to_owned(),
                    |n| format!("waiting · ~{}", bytes(n)),
                ),
                false,
            ),
            TransferState::Running => (
                figure.as_ref().map(rate_and_size).unwrap_or_default(),
                false,
            ),
            TransferState::Done => (
                figure
                    .as_ref()
                    .filter(|f| f.total_bytes > 0)
                    .map_or_else(|| "done".to_owned(), |f| bytes(f.total_bytes)),
                false,
            ),
            TransferState::Failed => ("failed".to_owned(), true),
        };
        let line = match (&t.failure_reason, t.album.is_empty()) {
            (Some(reason), _) => reason.clone(),
            // On a phone the figures have no column of their own: a running
            // row says its rate and time left under its title.
            _ if p.look.compact && t.state == TransferState::Running => figure
                .as_ref()
                .map(rate_and_size)
                .unwrap_or_else(|| "starting".to_owned()),
            (None, true) => t.artist.clone(),
            (None, false) => format!("{} — {}", t.artist, t.album),
        };
        let bar = (t.state == TransferState::Running).then(|| {
            let glide = crate::transfers::bar(id, cx);
            // A download whose size the server never said runs the bar's
            // indeterminate stretch, as before there were glides.
            if glide.known() {
                ProgressBar::new(("bar", id as u64), Some(glide.value())).glide(&glide)
            } else {
                ProgressBar::new(("bar", id as u64), None)
            }
        });
        let row = TableRow::new(("download", id as u64), RowKind::Text)
            .cursor(self.keyed && self.cursor.at == Some(index))
            .spot(&self.spot)
            .title(
                Text::new(TypeRole::Body)
                    .tone(Tone::Ink)
                    .truncate()
                    .child(t.title.clone()),
            )
            .line(
                Text::new(TypeRole::Meta)
                    .tone(if t.failure_reason.is_some() {
                        Tone::Bad
                    } else {
                        Tone::Muted
                    })
                    .truncate()
                    .child(line),
            )
            .map(|row| {
                let status = |status: String| {
                    Stack::row()
                        .type_role(TypeRole::Fine)
                        .justify_end()
                        .tone(if warns { Tone::Bad } else { Tone::Muted })
                        .truncate()
                        .child(status)
                };
                // A phone's width is the title's: the rate and the verb's
                // word give way to the bar and the verb's glyph.
                let row = if p.look.compact {
                    let short = match bar {
                        Some(bar) => div().w_full().child(bar).into_any_element(),
                        // The header says what the queue waits for; a row,
                        // what it comes to.
                        None if t.state == TransferState::Queued => status(
                            estimate
                                .map_or_else(|| "waiting".to_owned(), |n| format!("~{}", bytes(n))),
                        )
                        .into_any_element(),
                        None => status(status_text).into_any_element(),
                    };
                    row.figure_fitted(COMPACT_STATUS, short)
                } else {
                    row.figure(BAR, div().w_full().children(bar))
                        .figure(STATUS, status(status_text))
                };
                if controlled {
                    row
                } else {
                    row.figure(
                        if p.look.compact { COMPACT_VERB } else { VERB },
                        verb(t, p.look.compact, waiting, page.clone()),
                    )
                }
            });
        let album = t.album_id;
        div()
            .id(("download-row", id as u64))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                // The keyboard carries on from the row clicked.
                this.cursor.place(index);
                Self::open(&this.nav, album, cx);
            }))
            .child(row)
            .into_any_element()
    }
}

impl Render for DownloadsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Paint::of(window, cx);
        let (transfers, unsettled) = self.listed(cx);
        self.keyed = self.focus.is_focused(window);
        self.count = transfers.len();
        // The keys left the cursor where it was: if its track moved, follow it.
        if let Some((at, track)) = self.cursor_seen
            && self.cursor.at == Some(at)
            && let Some(now) = transfers.iter().position(|r| r.transfer.track_id == track)
            && now != at
        {
            self.cursor.place(now);
        }
        self.cursor.clamp(self.count);
        self.cursor_seen = self
            .cursor
            .at
            .and_then(|at| Some((at, transfers.get(at)?.transfer.track_id)));
        // Waiting past the ones listed, said under them.
        let more = self.waiting_count.saturating_sub(self.waiting.len() as u32);
        let settled = transfers
            .iter()
            .filter(|r| {
                matches!(
                    r.transfer.state,
                    TransferState::Done | TransferState::Failed
                )
            })
            .count();
        let header = self.header(settled, cx);
        // The heading scrolls away with the transfers, which pass under the
        // toolbar.
        let (page, body) = if transfers.is_empty() {
            (
                Page::new(header),
                EmptyState::new(Icon::Downloads, "nothing downloading")
                    .detail("Tracks fetched from your server appear here while they arrive.")
                    .into_any_element(),
            )
        } else {
            // The count of those waiting past the list goes under the last
            // of them, above what finished.
            let mut drawn: Vec<AnyElement> = transfers
                .iter()
                .enumerate()
                .map(|(index, r)| self.row(index, r, &p, window, cx))
                .collect();
            let finished = drawn.split_off(unsettled);
            let rows: Vec<AnyElement> =
                std::iter::once(crate::components::page_head(header, &p.look).into_any_element())
                    .chain(drawn)
                    .chain((more > 0).then(|| {
                        TableRow::new("more-waiting", RowKind::Text)
                            .title(
                                Text::new(TypeRole::Meta)
                                    .tone(Tone::Muted)
                                    .truncate()
                                    .child(format!("and {more} more waiting")),
                            )
                            .into_any_element()
                    }))
                    .chain(finished)
                    .collect();
            (
                Page::bare(),
                ScrollArea::items("downloads", rows)
                    .under_bar()
                    .follow(&self.spot)
                    .into_any_element(),
            )
        };
        crate::library::keys::keyed(
            div()
                .key_context("List")
                .track_focus(&self.focus)
                .size_full(),
            cx,
        )
        .child(page.body(body))
    }
}

impl Focusable for DownloadsPage {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// ↑ ↓ walk the transfers and Return opens the record one came off; the
/// row's verb is the next stop for Tab. Nothing here is picked.
impl crate::library::keys::KeyedList for DownloadsPage {
    fn cursor(&mut self) -> &mut crate::components::ListCursor {
        &mut self.cursor
    }

    fn spot(&self) -> Option<&crate::components::CursorSpot> {
        Some(&self.spot)
    }

    fn len(&self) -> usize {
        self.count
    }

    fn pick(&mut self, _: usize, _: usize, _: &mut Context<Self>) {}

    fn toggle(&mut self, _: usize, _: &mut Context<Self>) {}

    /// The list follows the cursor's spot, told by the keys.
    fn reveal(&mut self, _: usize, _: &mut Context<Self>) {}

    fn activate(&mut self, ix: usize, _: &mut Window, cx: &mut Context<Self>) {
        let album = self.listed(cx).0.get(ix).and_then(|r| r.transfer.album_id);
        Self::open(&self.nav, album, cx);
    }
}

/// One row of the list: a transfer, or a track still waiting its turn with
/// its estimated size.
struct Row {
    transfer: Transfer,
    estimate: Option<u64>,
    waiting: bool,
}

/// What a running transfer's status says: its rate, or that it has stalled,
/// how much of how much has arrived, and how long the rest will take at
/// that rate.
fn rate_and_size(f: &TransferFigure) -> String {
    let rate = if f.bytes_per_second > 0 {
        format!("{}/s", bytes(f.bytes_per_second))
    } else {
        "stalled".to_owned()
    };
    match (f.bytes_written, f.total_bytes) {
        (_, 0) if f.bytes_written == 0 => rate,
        (written, 0) => format!("{rate} · {}", bytes(written)),
        (written, total) => {
            let left = total.saturating_sub(written);
            let eta = eta(left, f.bytes_per_second)
                .map(|eta| format!(" · {eta}"))
                .unwrap_or_default();
            format!("{rate} · {} of {}{eta}", bytes(written), bytes(total))
        }
    }
}

/// What is still to come: the bytes the running transfers have left, an
/// estimate for those waiting, and the rate they arrive at together.
struct Coming {
    bytes: u64,
    rate: u64,
    /// Whether any of it is known; nothing running or waiting says nothing.
    any: bool,
}

impl Coming {
    fn of(transfers: &[Transfer], figures: &[TransferFigure], waiting_bytes: u64) -> Self {
        let running: Vec<&TransferFigure> = figures
            .iter()
            .filter(|f| {
                transfers
                    .iter()
                    .any(|t| t.track_id == f.track_id && t.state == TransferState::Running)
            })
            .collect();
        Self {
            bytes: waiting_bytes
                + running
                    .iter()
                    .map(|f| f.total_bytes.saturating_sub(f.bytes_written))
                    .sum::<u64>(),
            rate: running.iter().map(|f| f.bytes_per_second).sum(),
            any: !running.is_empty() || waiting_bytes > 0,
        }
    }

    /// "~12.3 GB to come", then "1 h 20 min left at 2.5 MB/s": two lines,
    /// each short enough for a phone's width.
    fn said(&self) -> Vec<String> {
        if !self.any || self.bytes == 0 {
            return Vec::new();
        }
        std::iter::once(format!("~{} to come", bytes(self.bytes)))
            .chain(
                eta(self.bytes, self.rate)
                    .map(|eta| format!("{eta} left at {}/s", bytes(self.rate))),
            )
            .collect()
    }
}

/// A row's one verb: retry a failure, cancel what is still to come, remove
/// a file that arrived. On a phone, its glyph alone, the word its tooltip
/// and its name to a screen reader.
fn verb(
    t: &Transfer,
    glyph_only: bool,
    waiting: bool,
    page: WeakEntity<DownloadsPage>,
) -> AnyElement {
    let id = t.track_id;
    let title = t.title.clone();
    let (label, icon) = match t.state {
        TransferState::Failed => ("retry", Icon::Rescan),
        TransferState::Queued | TransferState::Running => ("cancel", Icon::Close),
        TransferState::Done => ("remove", Icon::Clear),
    };
    let state = t.state;
    let button = if glyph_only {
        Button::icon_only(("verb", id as u64), icon, label)
    } else {
        Button::new(("verb", id as u64), ButtonKind::Compact)
            .icon(icon)
            .label(label)
    };
    button
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if remote(cx) {
                return;
            }
            match state {
                TransferState::Failed => {
                    command(cx, "retry download", move |e| e.retry_downloads(vec![id]))
                }
                TransferState::Queued | TransferState::Running => {
                    ask_cancel(id, &title, waiting, page.clone(), window, cx)
                }
                TransferState::Done => ask_remove(id, &title, window, cx),
            }
        })
        .into_any_element()
}

fn ask_cancel(
    id: i64,
    title: &str,
    waiting: bool,
    page: WeakEntity<DownloadsPage>,
    window: &mut Window,
    cx: &mut App,
) {
    ask::confirm(
        ask::Confirm {
            title: "cancel download".into(),
            verb: "cancel download".into(),
            destructive: false,
            lines: vec![format!("“{title}” stops downloading.").into()],
            // A waiting one has no transfer to settle; one listed in the
            // store stays, cancelled.
            note: Some(if waiting {
                "It leaves this list; asking for it again downloads it.".into()
            } else {
                "It stays here as cancelled, and the queue skips it, until it is retried.".into()
            }),
        },
        window,
        cx,
        move |cx| {
            if remote(cx) {
                return;
            }
            if page.update(cx, |page, cx| page.cancel(id, cx)).is_err() {
                command(cx, "cancel download", move |e| e.cancel_downloads(vec![id]));
            }
        },
    );
}

fn ask_remove(id: i64, title: &str, window: &mut Window, cx: &mut App) {
    ask::confirm(
        ask::Confirm {
            title: "remove cached file".into(),
            verb: "remove".into(),
            destructive: true,
            lines: vec![format!("The copy of “{title}” on this device is deleted.").into()],
            note: Some("It stays on the server and is cached again when played; if it was offlined, it is unofflined.".into()),
        },
        window,
        cx,
        move |cx| {if !remote(cx){command(cx, "remove download", move |e| e.clear_downloads(vec![id]))}},
    );
}

fn ask_clear_settled(settled: usize, window: &mut Window, cx: &mut App) {
    ask::confirm(
        ask::Confirm {
            title: "clear finished".into(),
            verb: "clear".into(),
            destructive: false,
            lines: vec![
                format!(
                    "{} leave this list.",
                    crate::library::chrome::count(
                        settled as u64,
                        "finished or failed download",
                        "finished and failed downloads"
                    )
                )
                .into(),
            ],
            note: Some("Downloaded files stay on this device; downloads running carry on.".into()),
        },
        window,
        cx,
        |cx| engine(cx).clear_settled_downloads(),
    );
}

/// The cache as a bar: saved downloads in the accent, those cached to play
/// fainter, kept covers muted, against the limit. Saved downloads past the
/// limit are said in the bad tone, since nothing evicts them. Nothing while
/// the cache is empty, or while it keeps only what plays (a limit of
/// nothing). The Downloads page and Settings → Storage both draw it.
pub(crate) fn usage_bar(usage: &CacheUsage) -> Option<UsageBar> {
    let CacheUsage {
        pinned,
        fetched,
        artwork,
        limit,
    } = *usage;
    if pinned + fetched + artwork == 0 || limit == Some(0) {
        return None;
    }
    // What eviction never takes, over the limit: it cannot be met.
    let over = limit.is_some_and(|limit| pinned > limit);
    let saved_label = match limit {
        Some(limit) if over => format!(
            "offlined {}, over the {} limit",
            bytes(pinned),
            bytes(limit)
        ),
        _ => format!("offlined {}", bytes(pinned)),
    };
    Some(
        UsageBar::new("cache-usage")
            .capacity(limit.map(|l| l as f64))
            .kind(
                pinned as f64,
                saved_label,
                if over { Tone::Bad } else { Tone::Accent },
            )
            .faint_kind(
                fetched as f64,
                format!("cached to play {}", bytes(fetched)),
                Tone::Accent,
            )
            .kind(
                artwork as f64,
                format!("covers {}", bytes(artwork)),
                Tone::Muted,
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn figure(written: u64, total: u64, rate: u64) -> TransferFigure {
        TransferFigure {
            track_id: 1,
            progress: None,
            bytes_written: written,
            total_bytes: total,
            bytes_per_second: rate,
        }
    }

    #[test]
    fn a_running_transfer_says_its_rate_and_how_far() {
        assert_eq!(
            rate_and_size(&figure(3_000_000, 9_000_000, 1_500_000)),
            "1.5 MB/s · 3 MB of 9 MB · 4 s"
        );
        assert_eq!(rate_and_size(&figure(3_000_000, 0, 0)), "stalled · 3 MB");
        assert_eq!(rate_and_size(&figure(0, 0, 0)), "stalled");
        assert_eq!(
            rate_and_size(&figure(0, 9_000_000, 0)),
            "stalled · 0 bytes of 9 MB"
        );
    }

    /// What is still to come is two short lines, each fitting a phone.
    #[test]
    fn what_is_to_come_is_two_short_lines() {
        let coming = Coming {
            bytes: 6_590_000_000,
            rate: 1_390_000,
            any: true,
        };
        assert_eq!(
            coming.said(),
            vec![
                "~6.59 GB to come".to_owned(),
                "1 h 19 min left at 1.39 MB/s".to_owned()
            ]
        );
        let stalled = Coming { rate: 0, ..coming };
        assert_eq!(stalled.said(), vec!["~6.59 GB to come".to_owned()]);
    }

    #[test]
    fn how_long_is_said_roughly() {
        assert_eq!(eta(100, 0), None);
        assert_eq!(eta(40, 1).as_deref(), Some("40 s"));
        assert_eq!(eta(61, 1).as_deref(), Some("2 min"));
        assert_eq!(eta(3600, 1).as_deref(), Some("1 h"));
        assert_eq!(eta(4800, 1).as_deref(), Some("1 h 20 min"));
    }
}
