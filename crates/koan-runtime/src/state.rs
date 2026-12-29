//! Engine state as slices, and one cursor per client.
//!
//! The engine publishes whole slices, never deltas. A slice says everything
//! about its corner of the state, so applying one cannot go wrong: there is no
//! merge to get right and no earlier message it depends on.
//!
//! Slices are cut by **rate of change, not by subject**. Playback position and
//! transfer figures move ten times a second; the queue and the set of transfers
//! move when someone does something. A client subscribes per slice, so putting
//! a fast thing next to a slow one makes every reader of the slow one wake at
//! the fast one's rate.
//!
//! Nothing is dropped. Each slice carries a sequence number and each client
//! keeps its own cursor, so falling behind costs you the intermediate values of
//! a slice and never the fact that it changed. A cursor that has seen nothing
//! reads the whole state, which is how a client seeds itself.

use std::sync::{Arc, Weak};
use std::time::Instant;

use crate::types::{
    ArtistWalk, ConnectionInfo, CoverPreload, DeviceInfo, DeviceReach, NowPlaying, OutputsInfo,
    QueueItem, QueueLock, RendererInfo, RendererOutput, SyncProgress, Transfer, TransferFigure,
};

/// One slice of engine state, whole.
// Boxing is what clippy wants for the size spread and is not on offer across
// the FFI. The saving would be nothing anyway: a handful of these exist at a
// time, built a few times a second, never held in a collection.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum StateSlice {
    /// Everything a transport bar shows other than the position. `position_ms`
    /// is always zero here — it has a slice of its own, and leaving it in would
    /// make every tick a change to this one.
    Playback { now_playing: NowPlaying },
    /// Where the playhead is, how far it can be dragged, and whether it is
    /// moving on its own.
    ///
    /// An anchor, not a reading. A client that knows the playhead was at
    /// `position_ms` when this arrived, and that it is playing, knows where it
    /// is now without being told again — so this is published when that stops
    /// being true (a seek, a pause, a new track, a stall) rather than on a
    /// clock. It is the one number in the engine that changes without anything
    /// happening, and a stream that had to keep saying so could never be quiet.
    ///
    /// One slice because they move together and are read by one thing. The
    /// seekable extent belongs here rather than beside the track's title: it
    /// grows for as long as a download is arriving, and a field that moves at
    /// that rate drags every reader of whatever it sits next to along with it.
    ///
    /// `seek` counts the seeks the player in view had answered when this was
    /// read (`KoanEngine::seeks`), and every one counted has already moved the
    /// playhead: the first playhead whose count reaches a seek's answers it,
    /// wherever the player put it (clamped, declined), and none before it
    /// does. `None` while a device that does not say is controlled.
    Playhead {
        position_ms: u64,
        seekable_ms: u64,
        playing: bool,
        seek: Option<u64>,
    },
    /// The queue, in order. The whole list: a queue that is one copy refetched
    /// whole has nothing to forget to patch.
    ///
    /// The version travels with the rows rather than in `Playback`: a client
    /// that wants to know the queue moved is reading the queue, and one that
    /// is drawing a transport bar is not — leaving it there re-ran every
    /// reader of what is playing on every edit to what is queued.
    ///
    /// Sent when the queue's content changes, not when its rows' statuses do:
    /// those arrive as `QueuePatch`, so a queue of tens of thousands of rows
    /// is not sent again for every track change and download.
    Queue { items: Vec<QueueItem>, version: u64 },
    /// Every row of the `Queue` whose `version` is `base` that reads
    /// differently now — a status, a duration, a failure, where its bytes are
    /// — whole. Relative to the base rather than to the last patch, so the
    /// latest one is all a client needs: put the rows of the last one it
    /// applied back as the base had them, and apply this. A patch for any
    /// other base is stale and ignored; the queue it described has been sent
    /// whole since.
    QueuePatch { base: u64, items: Vec<QueueItem> },
    /// What the queue still is, when it is still a playlist or a record.
    Lock { lock: Option<QueueLock> },
    /// Every transfer koan knows about — running first, then whatever settled
    /// most recently. Structural only; see `Figures`.
    Transfers { transfers: Vec<Transfer> },
    /// The byte counts behind those transfers. The fast half.
    Figures { figures: Vec<TransferFigure> },
    /// The library's rows changed — a scan, a sync, an import, an organize, a
    /// download landing, a folder being forgotten.
    ///
    /// A version, not a mirror. A record's tracks and a search's results are
    /// asked for on demand; sending every album's tracks across the boundary
    /// so a client can hold a copy is the opposite of the point. What a client
    /// needs is to know to ask again.
    Library { version: u64 },
    /// Moves whenever the play history does. Pages derived from it ask again.
    History { version: u64 },
    /// Bytes in the download cache, as downloads land, trims remove them and
    /// clears empty it.
    Cache { bytes: u64 },
    /// What koan is doing on its own: the startup and watched-folder scan, and
    /// the automatic sync with a server.
    ///
    /// Flags rather than a version, because a client draws a row per running
    /// task and nothing else. They flip twice per task, which is why they can
    /// be published rather than asked after.
    Tasks { scanning: bool, syncing: bool },
    /// How far the running remote sync has got, automatic or asked for.
    /// `None` when no sync is running.
    ///
    /// Apart from `Tasks` because it moves once per page of a sync — a few
    /// hundred times in a first sync of a large library — and a reader that
    /// only draws whether a task is running should not wake for each.
    Sync { progress: Option<SyncProgress> },
    /// How far fetching every record's cover ahead has got
    /// (`remote.preload_covers`). `None` when it is not running.
    Covers { progress: Option<CoverPreload> },
    /// How far looking up the library's artists' biographies and photographs
    /// ahead has got (`koan_core::artist_info`). `None` when it is not
    /// running, as it is not for a library a koan server resolves.
    Artists { progress: Option<ArtistWalk> },
    /// The other devices koan can play on, and which one this app is
    /// controlling: `None` for this one. While it is another, `Playback`,
    /// `Playhead` and `Queue` describe that device rather than this one, so
    /// every page that shows what is playing shows it without knowing.
    ///
    /// `target_reach` is how the controlled device can be reached, from its
    /// connections rather than a failed command, so a client can mark it out
    /// of reach before anything is pressed. `None` while this one is in view.
    Devices {
        devices: Vec<DeviceInfo>,
        target: Option<String>,
        target_reach: Option<DeviceReach>,
    },
    /// The server and the network, as far as devices are concerned.
    Connection { connection: ConnectionInfo },
    /// UPnP renderers on the network, and the one this koan is playing to.
    /// Unlike `Devices`, a renderer is this device's output: the transport and
    /// queue stay this device's own while one plays.
    Renderers {
        renderers: Vec<RendererInfo>,
        output: Option<RendererOutput>,
        /// The last search for renderers was refused the local network: on
        /// macOS, the app has not been allowed it, and none can be found.
        local_network_blocked: bool,
    },
    /// What the device in view plays through: this one, or the one being
    /// controlled. `None` while a controlled device has not said.
    Outputs { outputs: Option<OutputsInfo> },
}

/// Which slot a slice occupies. One per variant, in apply order.
#[derive(Clone, Copy)]
enum Slot {
    // First, so a client applying a batch knows whose playback follows.
    Devices,
    Playback,
    Playhead,
    Queue,
    QueuePatch,
    Lock,
    Transfers,
    Figures,
    Library,
    History,
    Cache,
    Tasks,
    Sync,
    Covers,
    Artists,
    Connection,
    Renderers,
    Outputs,
}

pub(crate) const SLOTS: usize = 18;

impl StateSlice {
    fn slot(&self) -> Slot {
        match self {
            Self::Playback { .. } => Slot::Playback,
            Self::Playhead { .. } => Slot::Playhead,
            Self::Queue { .. } => Slot::Queue,
            Self::QueuePatch { .. } => Slot::QueuePatch,
            Self::Lock { .. } => Slot::Lock,
            Self::Transfers { .. } => Slot::Transfers,
            Self::Figures { .. } => Slot::Figures,
            Self::Library { .. } => Slot::Library,
            Self::History { .. } => Slot::History,
            Self::Cache { .. } => Slot::Cache,
            Self::Tasks { .. } => Slot::Tasks,
            Self::Sync { .. } => Slot::Sync,
            Self::Covers { .. } => Slot::Covers,
            Self::Artists { .. } => Slot::Artists,
            Self::Devices { .. } => Slot::Devices,
            Self::Connection { .. } => Slot::Connection,
            Self::Renderers { .. } => Slot::Renderers,
            Self::Outputs { .. } => Slot::Outputs,
        }
    }
}

/// The latest of every slice, and when each last moved.
struct Slots {
    /// Shared, so neither comparing nor copying one out holds the lock.
    latest: [Option<Arc<StateSlice>>; SLOTS],
    seq: [u64; SLOTS],
    clock: u64,
}

impl Default for Slots {
    fn default() -> Self {
        Self {
            latest: [const { None }; SLOTS],
            seq: [0; SLOTS],
            clock: 0,
        }
    }
}

/// What the engine publishes and clients read.
pub struct EngineState {
    slots: parking_lot::Mutex<Slots>,
    /// Held by a publisher of a slice from reading the last one to storing
    /// its own, so two never interleave and readers wait on neither.
    sending: [parking_lot::Mutex<()>; SLOTS],
    /// Woken on every publish. Carries the clock so a receiver that was busy
    /// still sees it moved.
    tick: tokio::sync::watch::Sender<u64>,
    /// The same, per slot: what a cursor reading only some slots waits on,
    /// so the figures moving fifteen times a second during a download do
    /// not wake a reader of the devices alone (each wake of an app's reader
    /// is a hop onto its main thread across the bindings, to find nothing).
    slot_ticks: [tokio::sync::watch::Sender<u64>; SLOTS],
    /// The playhead as clients last heard it, and a wake when it moves: what
    /// a `ClockStream` counts whole seconds from.
    anchor: parking_lot::Mutex<Option<Anchor>>,
    anchor_moved: tokio::sync::watch::Sender<u64>,
    /// The playing track's length, from the Playback slice: where a clock
    /// stops counting, since a playhead reckoned past it is the next track's
    /// anchor not yet sent. 0 for none.
    duration_ms: std::sync::atomic::AtomicU64,
}

impl EngineState {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            slots: parking_lot::Mutex::new(Slots::default()),
            sending: [const { parking_lot::Mutex::new(()) }; SLOTS],
            tick: tokio::sync::watch::channel(0).0,
            slot_ticks: std::array::from_fn(|_| tokio::sync::watch::channel(0).0),
            anchor: parking_lot::Mutex::new(None),
            anchor_moved: tokio::sync::watch::channel(0).0,
            duration_ms: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Replace a slice. A no-op when it says the same thing as the last one,
    /// which is what keeps a slice nobody touched off the wire entirely.
    ///
    /// Publishing more often than clients read is free: only the latest value
    /// of each slice is kept, so a burst inside one tick collapses to one
    /// message.
    pub fn publish(&self, slice: StateSlice) {
        self.send(slice, false);
    }

    pub(crate) fn active_figures(&self) -> Vec<TransferFigure> {
        let slots = self.slots.lock();
        let Some(StateSlice::Figures { figures }) = slots.latest[Slot::Figures as usize].as_deref()
        else {
            return Vec::new();
        };
        let Some(StateSlice::Transfers { transfers }) =
            slots.latest[Slot::Transfers as usize].as_deref()
        else {
            return Vec::new();
        };
        figures
            .iter()
            .filter(|f| {
                transfers
                    .iter()
                    .any(|t| t.track_id == f.track_id && !t.state.is_settled())
            })
            .cloned()
            .collect()
    }

    /// Publish a playhead anchor whether or not it reads the same as the last.
    ///
    /// An anchor is a value at a moment, and the moment is not in the slice: a
    /// playhead held at 0:00 through the silence before a track, while clients
    /// counted on from an earlier 0:00, is re-anchored with the same three
    /// fields. The caller has already judged it stale.
    pub fn reanchor(&self, slice: StateSlice) {
        self.send(slice, true);
    }

    fn send(&self, slice: StateSlice, always: bool) {
        let i = slice.slot() as usize;
        let _sending = self.sending[i].lock();
        let last = self.slots.lock().latest[i].clone();
        if !always && last.as_deref() == Some(&slice) {
            return;
        }
        let slice = Arc::new(slice);
        let mut slots = self.slots.lock();
        slots.clock += 1;
        let clock = slots.clock;
        slots.seq[i] = clock;
        if let StateSlice::Playhead {
            position_ms,
            playing,
            ..
        } = &*slice
        {
            *self.anchor.lock() = Some(Anchor {
                position_ms: *position_ms,
                playing: *playing,
                at: Instant::now(),
            });
            let _ = self.anchor_moved.send(clock);
        }
        if let StateSlice::Playback { now_playing } = &*slice {
            self.duration_ms.store(
                now_playing.duration_ms,
                std::sync::atomic::Ordering::Relaxed,
            );
        }
        slots.latest[i] = Some(slice);
        drop(slots);
        let _ = self.tick.send(clock);
        let _ = self.slot_ticks[i].send(clock);
    }

    /// The playhead as clients last heard it.
    pub fn anchor(&self) -> Option<Anchor> {
        *self.anchor.lock()
    }

    /// The playing track's length, as the Playback slice last said; 0 for
    /// none.
    pub fn duration_ms(&self) -> u64 {
        self.duration_ms.load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Woken each time the playhead is anchored afresh.
    pub fn anchor_moves(&self) -> tokio::sync::watch::Receiver<u64> {
        self.anchor_moved.subscribe()
    }

    /// Everything that moved past `seen`, and advance it.
    pub(crate) fn since(&self, seen: &mut [u64; SLOTS]) -> Vec<StateSlice> {
        let slots = self.slots.lock();
        let mut batch = Vec::new();
        for (i, seen) in seen.iter_mut().enumerate() {
            if slots.seq[i] > *seen {
                *seen = slots.seq[i];
                if let Some(slice) = &slots.latest[i] {
                    batch.push(slice.clone());
                }
            }
        }
        drop(slots);
        batch.into_iter().map(|s| (*s).clone()).collect()
    }
}

/// One client's place in the state stream.
///
/// A cursor, not a subscription queue. A broadcast channel loses whatever was
/// published while the client was away.
/// A cursor cannot lose a change. It can only arrive later, holding a newer
/// value, which is what every slice being a whole snapshot makes safe.
pub struct StateStream {
    /// Weak, so a client's loop ends when the engine goes rather than holding
    /// it up. The loop *is* the subscription — there is nothing to unregister.
    state: Weak<EngineState>,
    inner: tokio::sync::Mutex<Cursor>,
}

struct Cursor {
    seen: [u64; SLOTS],
    /// What wakes it: every publish, for a cursor reading everything, or
    /// only its own slots' publishes.
    ticks: Vec<tokio::sync::watch::Receiver<u64>>,
}

impl Cursor {
    /// Marks every wake seen, before reading, so a publish that lands
    /// between the read and the wait still counts as a change.
    fn mark_seen(&mut self) {
        for tick in &mut self.ticks {
            tick.borrow_and_update();
        }
    }

    /// Until one of its slots moves. `None` once the engine is gone.
    async fn changed(&mut self) -> Option<()> {
        if let [tick] = self.ticks.as_mut_slice() {
            return tick.changed().await.ok();
        }
        let mut waits: Vec<_> = self
            .ticks
            .iter_mut()
            .map(|tick| Box::pin(tick.changed()))
            .collect();
        std::future::poll_fn(|cx| {
            for wait in &mut waits {
                if let std::task::Poll::Ready(moved) = wait.as_mut().poll(cx) {
                    return std::task::Poll::Ready(moved.ok());
                }
            }
            std::task::Poll::Pending
        })
        .await
    }
}

impl StateStream {
    pub fn new(state: &Arc<EngineState>) -> Arc<Self> {
        Arc::new(Self {
            state: Arc::downgrade(state),
            inner: tokio::sync::Mutex::new(Cursor {
                // Nothing seen, so the first read delivers the whole state and
                // a client needs no separate call to seed itself.
                seen: [0; SLOTS],
                ticks: vec![state.tick.subscribe()],
            }),
        })
    }

    /// A cursor that answers with the downloads alone: the transfers, their
    /// figures and whether the server can be reached.
    pub fn transfers(state: &Arc<EngineState>) -> Arc<Self> {
        Self::only(state, &[Slot::Transfers, Slot::Figures, Slot::Connection])
    }

    /// A cursor that answers with what the phone's Live Activity shows: the
    /// devices, and what is playing here and on which renderer.
    pub fn activity(state: &Arc<EngineState>) -> Arc<Self> {
        Self::only(
            state,
            &[
                Slot::Devices,
                Slot::Playback,
                Slot::Playhead,
                Slot::Renderers,
            ],
        )
    }

    /// A cursor that never answers with any slot but these, and is never
    /// woken by any other.
    fn only(state: &Arc<EngineState>, slots: &[Slot]) -> Arc<Self> {
        let mut seen = [u64::MAX; SLOTS];
        for slot in slots {
            seen[*slot as usize] = 0;
        }
        Arc::new(Self {
            state: Arc::downgrade(state),
            inner: tokio::sync::Mutex::new(Cursor {
                seen,
                ticks: slots
                    .iter()
                    .map(|slot| state.slot_ticks[*slot as usize].subscribe())
                    .collect(),
            }),
        })
    }
}

impl StateStream {
    /// Everything that has changed since this stream last answered, at most one
    /// message per slice.
    ///
    /// Waits when nothing has. `None` once the engine is gone, which ends the
    /// caller's loop.
    pub async fn next(&self) -> Option<Vec<StateSlice>> {
        let mut cursor = self.inner.lock().await;
        loop {
            let state = self.state.upgrade()?;
            // Marked seen *before* reading, so a publish that lands between the
            // read and the wait still counts as a change and `changed()`
            // returns at once rather than sleeping through it.
            cursor.mark_seen();
            let batch = state.since(&mut cursor.seen);
            if !batch.is_empty() {
                return Some(batch);
            }
            drop(state);
            cursor.changed().await?;
        }
    }
}

/// The playhead as a client last heard it.
///
/// Kept by whoever publishes so it can answer the only question that matters
/// for a value that changes on its own: would the client still be right? A
/// playhead advancing at one second per second is something the far side can
/// work out; a seek, a pause, a track boundary and a stall are not.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub position_ms: u64,
    pub playing: bool,
    pub at: Instant,
}

impl Anchor {
    /// Where a client holding this anchor believes the playhead is now.
    pub fn reckoning(&self, now: Instant) -> u64 {
        if self.playing {
            self.position_ms + now.duration_since(self.at).as_millis() as u64
        } else {
            self.position_ms
        }
    }

    /// Whether that belief has come apart, by more than `tolerance`.
    pub fn stale(&self, position_ms: u64, playing: bool, now: Instant, tolerance: u64) -> bool {
        playing != self.playing || self.reckoning(now).abs_diff(position_ms) > tolerance
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::types::RunRole;
    use std::time::Duration;

    fn anchor(position_ms: u64, playing: bool) -> Anchor {
        Anchor {
            position_ms,
            playing,
            at: Instant::now(),
        }
    }

    #[tokio::test]
    async fn a_devices_cursor_hears_only_devices() {
        let state = EngineState::new();
        let stream = StateStream::only(&state, &[Slot::Devices]);
        state.publish(StateSlice::Library { version: 1 });
        state.publish(StateSlice::Devices {
            devices: Vec::new(),
            target: Some("mac".into()),
            target_reach: None,
        });
        let batch = stream.next().await.expect("the engine is here");
        assert!(matches!(
            batch.as_slice(),
            [StateSlice::Devices { target: Some(t), .. }] if t == "mac"
        ));
    }

    #[tokio::test]
    async fn a_transfers_cursor_hears_only_the_downloads() {
        let state = EngineState::new();
        let stream = StateStream::transfers(&state);
        state.publish(StateSlice::Library { version: 1 });
        state.publish(StateSlice::History { version: 1 });
        state.publish(StateSlice::Transfers {
            transfers: Vec::new(),
        });
        state.publish(StateSlice::Figures {
            figures: Vec::new(),
        });
        let batch = stream.next().await.expect("the engine is here");
        assert!(matches!(
            batch.as_slice(),
            [StateSlice::Transfers { .. }, StateSlice::Figures { .. }]
        ));
    }

    /// Counts the wakes a future's waker is given.
    struct Wakes(std::sync::atomic::AtomicUsize);

    impl std::task::Wake for Wakes {
        fn wake(self: Arc<Self>) {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A reader of some slots is not woken by the others: every wake of an
    /// app's reader crosses to its main thread to find nothing.
    #[test]
    fn a_filtered_cursor_sleeps_through_other_slots() {
        let state = EngineState::new();
        let stream = StateStream::only(&state, &[Slot::Devices]);
        let wakes = Arc::new(Wakes(std::sync::atomic::AtomicUsize::new(0)));
        let waker = std::task::Waker::from(wakes.clone());
        let mut cx = std::task::Context::from_waker(&waker);
        let mut next = std::pin::pin!(stream.next());
        assert!(next.as_mut().poll(&mut cx).is_pending());
        for version in 1..=50 {
            state.publish(StateSlice::Library { version });
            state.publish(StateSlice::Figures {
                figures: Vec::new(),
            });
        }
        let woken = || wakes.0.load(std::sync::atomic::Ordering::SeqCst);
        assert_eq!(woken(), 0, "woken by slots it does not read");
        state.publish(StateSlice::Devices {
            devices: Vec::new(),
            target: None,
            target_reach: None,
        });
        assert!(woken() > 0, "not woken by its own slot");
        match next.as_mut().poll(&mut cx) {
            std::task::Poll::Ready(Some(batch)) => {
                assert!(matches!(batch.as_slice(), [StateSlice::Devices { .. }]));
            }
            other => panic!("expected the devices, got {:?}", other.is_ready()),
        }
    }

    /// One of several slots moving wakes a reader of all of them.
    #[tokio::test]
    async fn a_filtered_cursor_wakes_for_any_of_its_slots() {
        let state = EngineState::new();
        let stream = StateStream::transfers(&state);
        let waiting = {
            let stream = stream.clone();
            tokio::spawn(async move { stream.next().await })
        };
        tokio::task::yield_now().await;
        state.publish(StateSlice::Figures {
            figures: Vec::new(),
        });
        let batch = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("woken by its second slot")
            .expect("not cancelled")
            .expect("the engine is here");
        assert!(matches!(batch.as_slice(), [StateSlice::Figures { .. }]));
    }

    #[test]
    fn a_playhead_running_on_is_not_worth_saying() {
        let held = anchor(10_000, true);
        let now = held.at + Duration::from_millis(500);
        // Exactly where a client would have put it by itself.
        assert!(!held.stale(10_500, true, now, 32));
    }

    #[test]
    fn a_seek_is() {
        let held = anchor(10_000, true);
        let now = held.at + Duration::from_millis(500);
        assert!(held.stale(90_000, true, now, 32));
        // And so is a jump backwards, which is the same distance the other way.
        assert!(held.stale(2_000, true, now, 32));
    }

    #[test]
    fn a_pause_is_said_even_where_the_position_agrees() {
        let held = anchor(10_000, true);
        let now = held.at + Duration::from_millis(500);
        assert!(held.stale(10_500, false, now, 32));
    }

    #[test]
    fn a_paused_playhead_stays_where_it_was_left() {
        let held = anchor(10_000, false);
        let now = held.at + Duration::from_secs(30);
        assert!(!held.stale(10_000, false, now, 32));
        // A stall while playing is the same shape: time passed, the playhead
        // did not, and that is worth saying.
        assert!(anchor(10_000, true).stale(10_000, true, now, 32));
    }

    fn library(version: u64) -> StateSlice {
        StateSlice::Library { version }
    }

    fn queue(n: usize) -> StateSlice {
        StateSlice::Queue {
            version: n as u64,
            items: (0..n)
                .map(|i| QueueItem {
                    queue_item_id: format!("01930000-0000-7000-8000-{i:012}"),
                    track_id: Some(i as i64),
                    album_id: Some((i / 12) as i64),
                    artist_id: Some(1),
                    album_artist_id: Some(1),
                    title: format!("Track {i}"),
                    artist: "An Artist Whose Name Is Of Ordinary Length".into(),
                    album_artist: "An Artist Whose Name Is Of Ordinary Length".into(),
                    artist_credit: Vec::new(),
                    album_artist_credit: Vec::new(),
                    credit_differs: false,
                    run: RunRole::Opens,
                    album: "A Record With A Reasonably Long Title".into(),
                    year: Some("1994".into()),
                    codec: Some("flac".into()),
                    track_number: Some((i % 12) as i64 + 1),
                    disc: Some(1),
                    duration_ms: Some(240_000),
                    status: crate::types::EntryStatus::Queued,
                    playlist_entry_id: None,
                    failure_reason: None,
                    on_server: true,
                    on_disk: false,
                })
                .collect(),
        }
    }

    #[test]
    fn a_fresh_cursor_reads_the_whole_state() {
        let state = EngineState::new();
        state.publish(library(1));
        state.publish(StateSlice::Playhead {
            position_ms: 5,
            seekable_ms: 0,
            playing: true,
            seek: Some(0),
        });

        let mut seen = [0; SLOTS];
        let batch = state.since(&mut seen);
        assert_eq!(batch.len(), 2);
        assert!(state.since(&mut seen).is_empty());
    }

    #[test]
    fn only_the_latest_of_a_slice_survives_a_window() {
        let state = EngineState::new();
        let mut seen = [0; SLOTS];
        state.since(&mut seen);

        for ms in 1..=100 {
            state.publish(StateSlice::Playhead {
                position_ms: ms,
                seekable_ms: 0,
                playing: true,
                seek: Some(0),
            });
        }

        let batch = state.since(&mut seen);
        assert_eq!(
            batch,
            vec![StateSlice::Playhead {
                position_ms: 100,
                seekable_ms: 0,
                playing: true,
                seek: Some(0),
            }]
        );
    }

    #[test]
    fn a_slice_that_says_the_same_thing_is_not_a_change() {
        let state = EngineState::new();
        let mut seen = [0; SLOTS];
        state.publish(library(7));
        state.since(&mut seen);

        state.publish(library(7));
        assert!(state.since(&mut seen).is_empty());
        state.publish(library(8));
        assert_eq!(state.since(&mut seen), vec![library(8)]);
    }

    #[test]
    fn an_anchor_at_the_same_place_is_still_sent() {
        let state = EngineState::new();
        let mut seen = [0; SLOTS];
        let held = StateSlice::Playhead {
            position_ms: 0,
            seekable_ms: 0,
            playing: true,
            seek: Some(0),
        };
        state.reanchor(held.clone());
        state.since(&mut seen);

        state.reanchor(held.clone());
        assert_eq!(state.since(&mut seen), vec![held]);
    }

    /// A slow client misses values, never the fact that a slice moved. This is
    /// what a broadcast receiver could not promise, and the bug it cost was a
    /// transport that appeared to stall whenever downloads got busy.
    #[test]
    fn falling_behind_loses_values_and_never_a_slice() {
        let state = EngineState::new();
        let mut seen = [0; SLOTS];
        state.since(&mut seen);

        // Two slices move while the client is away, one of them repeatedly.
        state.publish(StateSlice::Playhead {
            position_ms: 1,
            seekable_ms: 0,
            playing: true,
            seek: Some(0),
        });
        state.publish(library(1));
        state.publish(StateSlice::Playhead {
            position_ms: 2,
            seekable_ms: 0,
            playing: true,
            seek: Some(0),
        });
        state.publish(library(2));

        let batch = state.since(&mut seen);
        assert_eq!(batch.len(), 2);
        assert!(batch.contains(&StateSlice::Playhead {
            position_ms: 2,
            seekable_ms: 0,
            playing: true,
            seek: Some(0),
        }));
        assert!(batch.contains(&library(2)));
    }

    /// What a snapshot costs, since the design turns on it being cheap enough
    /// to send whole rather than as a delta.
    ///
    /// A library-sized queue, published and read the way the watcher does it:
    /// one equality check against the last one and one clone out to a client.
    /// The ceiling is loose on purpose — it is here to catch an order of
    /// magnitude, not to police a millisecond on a busy CI box.
    #[test]
    fn a_queue_snapshot_is_cheap_enough_to_send_whole() {
        let state = EngineState::new();
        let mut seen = [0; SLOTS];

        let start = std::time::Instant::now();
        for version in 0..10u64 {
            state.publish(queue(5_000));
            // The version moving is what a real queue change looks like: the
            // items differ, so the equality check runs to completion.
            state.publish(library(version));
            state.since(&mut seen);
        }
        let each = start.elapsed() / 10;
        println!("5,000-row queue snapshot: {each:?} per publish + read");
        assert!(each < std::time::Duration::from_millis(100), "{each:?}");
    }
}
