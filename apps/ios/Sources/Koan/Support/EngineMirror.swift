import Foundation
import KoanFFI
import Observation
import SwiftUI

/// The engine's state, as SwiftUI sees it.
///
/// One object, one loop, no per-model refresh rules. The engine publishes whole
/// slices and this holds the latest of each; views read properties and are
/// invalidated by the framework. Nothing here decides *what* a change means —
/// a slice arrives only when it differs, and the difference is decided in Rust,
/// where every one of these types already has an equality of its own.
///
/// Nothing Swift-side is kept in step with the engine by a rule someone has to
/// remember to write. A snapshot cannot be applied wrongly.
///
/// **`Observable` by hand**, because the macro's sugar is exactly what is in
/// the way: it rewrites stored properties into computed ones that call `access`
/// on read and `withMutation` on write, and this needs the write half driven
/// from a loop rather than from an assignment. `ObservationRegistrar` is
/// public and this is what it is for.
///
/// Two things follow from how observation works, and they decide the shape:
///
/// 1. **Granularity is per keyPath.** Reading `queue` does not subscribe you to
///    `positionMs`. Slices are therefore cut by *rate of change*: the position
///    and the transfer figures move ten times a second and live in properties
///    of their own, so a list that draws neither never hears from them.
/// 2. **It is not per element.** Replacing `queue` invalidates everyone reading
///    it — an array is one property. So anything that moves at its own rate has
///    to leave the array rather than be patched into it, which is why a
///    transfer's byte count is not a field on a queue row.
@MainActor
final class EngineMirror: Observable {
    private let registrar = ObservationRegistrar()

    /// The loop following the engine. Cancelling it ends the subscription.
    private var loop: Task<Void, Never>?

    // MARK: - Slices

    private var _playback = NowPlaying(
        state: .stopped, waiting: false, positionMs: 0, durationMs: 0,
        queueItemId: nil, entry: nil, format: nil, playlistVersion: 0,
        shuffle: false, repeatMode: .off, undoShuffles: 0, queueShufflable: false,
        sleep: nil, sleepFading: false,
        startFailure: nil, outputWait: nil
    )
    private var _playhead = Playhead(positionMs: 0, playing: false, at: .now, seek: 0)
    private var _seekableMs: UInt64 = 0
    private var _queue: [QueueItem] = []
    /// The queue as last sent whole, which `_queue` is with the latest patch
    /// applied; and where each row of it is, by queue item and by what it
    /// came from.
    private var _queueBase: [QueueItem] = []
    private var _queueAt: [String: Int] = [:]
    private var _rowsByTrack: [Int64: [Int]] = [:]
    private var _rowsByPlaylistEntry: [Int64: [Int]] = [:]
    /// The rows the latest patch changed, to put back before the next.
    private var _patched: [Int] = []
    private var _queueVersion: UInt64 = 0
    private var _queueStamp: UInt64 = 0
    private var _queueRowsStamp: UInt64 = 0
    /// The rows each patch since the queue was last sent whole changed, by
    /// the `queueStamp` it moved to: the latest few, enough for a view that
    /// keeps up. `_wholeAt` is the stamp of that send.
    private var _patchLog: [(stamp: UInt64, rows: [Int])] = []
    private var _wholeAt: UInt64 = 0
    private var _queuedByTrack: [Int64: QueueItem] = [:]
    private var _queuedByPlaylistEntry: [Int64: QueueItem] = [:]
    private var _lock: QueueLock?
    private var _transfers: [Transfer] = []
    private var _arrivingByAlbum: [Int64: [Int64]] = [:]
    private var _figures: [Int64: TransferFigure] = [:]
    private var _libraryVersion: UInt64 = 0
    private var _historyVersion: UInt64 = 0
    private var _cacheBytes: UInt64 = 0
    private var _scanning = false
    private var _syncing = false
    private var _syncProgress: SyncProgress?
    private var _covers: CoverPreload?
    private var _artists: ArtistWalk?
    private var _devices: [DeviceInfo] = []
    private var _devicesAt = Date.now
    private var _target: String?
    private var _targetReach: DeviceReach?
    private var _connection: ConnectionInfo?
    private var _renderers: [RendererInfo] = []
    private var _rendererOutput: RendererOutput?
    private var _outputs: OutputsInfo?

    /// Everything a transport bar shows other than the position. Changes per
    /// track, per state, per format — not per tick.
    var playback: NowPlaying {
        access(\.playback)
        return _playback
    }

    /// Where the playhead was when the engine last said, and whether it has
    /// been moving since.
    ///
    /// An anchor rather than a reading: a playhead advancing at one second per
    /// second is the one thing a client can work out for itself, so the engine
    /// says so when that stops being true — a seek, a pause, a track boundary,
    /// a stall — and not otherwise. Ask it for `at(_:)` rather than reading a
    /// number that would have to keep arriving to stay true.
    var playhead: Playhead {
        access(\.playhead)
        return _playhead
    }

    /// How far into the current track a seek can land. Equal to the duration
    /// for anything on disk, and short of it while a download is still
    /// arriving — the engine clamps a seek to the same extent, so a scrub past
    /// this would land somewhere the thumb was never dragged to.
    var seekableMs: UInt64 {
        access(\.seekableMs)
        return _seekableMs
    }

    /// What koan is doing on its own. One property for both, because the only
    /// thing that reads them draws a row for each and would be invalidated by
    /// either.
    var tasks: EngineTasks {
        access(\.tasks)
        return EngineTasks(scanning: _scanning, syncing: _syncing)
    }

    /// How far the running remote sync has got, whoever started it. Apart from
    /// `tasks` because it moves once per page of the sync.
    var syncProgress: SyncProgress? {
        access(\.syncProgress)
        return _syncProgress
    }

    /// How far fetching every record's cover ahead has got, while it runs.
    var covers: CoverPreload? {
        access(\.covers)
        return _covers
    }

    /// How far looking up artists' biographies and photographs ahead has
    /// got, while it runs.
    var artists: ArtistWalk? {
        access(\.artists)
        return _artists
    }

    var queue: [QueueItem] {
        access(\.queue)
        return _queue
    }

    /// The queue's rows as last sent whole, each with its status as it was
    /// then.
    ///
    /// Moves when the queue is edited, and not when a track changes or a
    /// download lands: those arrive as patches to `queue`. A long list lays
    /// itself out from this and has each row it draws read `queueItem(_:)`, so
    /// a track change redraws the rows on screen rather than regrouping every
    /// row in the queue.
    var queueRows: [QueueItem] {
        access(\.queueRows)
        return _queueBase
    }

    /// One row of the queue as it reads now. Observed as `queue`.
    func queueItem(_ id: String) -> QueueItem? {
        access(\.queue)
        return _queueAt[id].map { _queue[$0] }
    }

    /// The other devices koan can play on. Their playheads are as reported
    /// when this arrived; see `devicesAt`.
    var devices: [DeviceInfo] {
        access(\.devices)
        return _devices
    }

    /// When `devices` arrived, to run a playing device's playhead on from.
    var devicesAt: Date {
        access(\.devices)
        return _devicesAt
    }

    /// The device this app is controlling; `nil` for this one. While it is
    /// another, `playback`, `playhead` and `queue` are that device's.
    var target: String? {
        access(\.devices)
        return _target
    }

    /// How the device being controlled can be reached, from its connections;
    /// `nil` while this one is in view.
    var targetReach: DeviceReach? {
        access(\.devices)
        return _targetReach
    }

    /// The server and the network, as far as devices go.
    var connection: ConnectionInfo? {
        access(\.connection)
        return _connection
    }

    /// Whether the signed-in server lists the OpenSubsonic extension `name`:
    /// what decides which of koan's own features a page offers.
    func offers(_ name: String) -> Bool {
        connection?.extensions.contains { $0.name == name } ?? false
    }

    /// The server refused the credential this device signs in with: a revoked
    /// key or a changed password. Until someone signs in again nothing more
    /// arrives from it, so an empty page says this rather than waiting.
    var signInRefused: Bool { connection?.signInRefused == true }

    static let signInRefusedDetail = "Your server refused kōan's sign-in. Sign in again in Settings → Server."

    /// UPnP renderers on the network: amplifiers and streamers this device
    /// can play to.
    var renderers: [RendererInfo] {
        access(\.renderers)
        return _renderers
    }

    /// The renderer playing this device's music in place of its own output.
    /// The transport and queue stay this device's while it does.
    var rendererOutput: RendererOutput? {
        access(\.renderers)
        return _rendererOutput
    }

    /// What the device in view plays through: this one's outputs, or those of
    /// the device being controlled, as it published them. Nil while that
    /// device has said nothing.
    var outputs: OutputsInfo? {
        access(\.outputs)
        return _outputs
    }

    /// Moves whenever the queue is sent whole: on every edit, and not on a
    /// track change or a download. Observed as `queueRows`, which it arrives
    /// with and means the same thing.
    var queueVersion: UInt64 {
        access(\.queueRows)
        return _queueVersion
    }

    /// Moves whenever `queueRows` does: each time the queue is sent whole,
    /// whichever device it is from. `queueVersion` is each source's own
    /// count, so two sources can send the same one. Observed as `queueRows`.
    var queueRowsStamp: UInt64 {
        access(\.queueRows)
        return _queueRowsStamp
    }

    /// Moves whenever `queue` does, patches included: what a view keys work
    /// derived from the queue on, rather than the queue itself. Observed as
    /// `queue`.
    var queueStamp: UInt64 {
        access(\.queue)
        return _queueStamp
    }

    /// The rows of `queue` that patches have changed since it was at
    /// `stamp`, in no order, for a view to redo those and keep the rest. Nil
    /// when the queue has been sent whole since, or `stamp` is further back
    /// than is kept: the view starts again. Not observed — read alongside
    /// `queueStamp`.
    func rowsPatched(since stamp: UInt64) -> [Int]? {
        guard stamp >= _wholeAt, stamp <= _queueStamp else { return nil }
        if stamp == _queueStamp { return [] }
        guard let oldest = _patchLog.first, oldest.stamp <= stamp + 1 else { return nil }
        var rows: [Int] = []
        for entry in _patchLog where entry.stamp > stamp { rows += entry.rows }
        return rows
    }

    /// Queue entries indexed by library track id, so a library row can say what
    /// the queue knows about it without scanning the queue once per row.
    ///
    /// Observed as `queue`, not as itself: it is derived from that array and
    /// moves with it, so giving it an identity of its own would only invite the
    /// two to be invalidated separately. Two indexes over one array patched in
    /// step can disagree; derived from a single slice they cannot.
    var queuedByTrack: [Int64: QueueItem] {
        access(\.queue)
        return _queuedByTrack
    }

    /// Queue entries indexed by the playlist row they came from.
    ///
    /// Keyed on the entry rather than the track, because a playlist may hold the
    /// same track twice and `queuedByTrack` can only answer for one of them.
    /// This is what lets a playlist row ask about *itself*.
    var queuedByPlaylistEntry: [Int64: QueueItem] {
        access(\.queue)
        return _queuedByPlaylistEntry
    }

    /// What the queue still is, while it is still a playlist or a record.
    var lock: QueueLock? {
        access(\.lock)
        return _lock
    }

    /// Every transfer koan knows about — running first, then whatever settled
    /// most recently. Structural: see `figure(for:)` for the numbers.
    var transfers: [Transfer] {
        access(\.transfers)
        return _transfers
    }

    /// The tracks still to settle in the download store, by record. Grouped
    /// once as the transfers arrive, not once per tile that asks. Observed as
    /// `transfers`.
    var arrivingByAlbum: [Int64: [Int64]] {
        access(\.transfers)
        return _arrivingByAlbum
    }

    /// Bumped whenever the library's rows change — a scan, a sync, an import,
    /// an organize, a playlist edit, a download landing.
    ///
    /// A signal, not a mirror. A record's tracks and a search's results are
    /// asked for on demand, so what they want is to know to ask again — which
    /// in SwiftUI is `.task(id: mirror.libraryVersion)` on the page showing
    /// them. The page that draws a thing is the thing that reloads it, so
    /// there is no model to forget one.
    var libraryVersion: UInt64 {
        access(\.libraryVersion)
        return _libraryVersion
    }

    /// Moves when a play is recorded or plays are forgotten: the pages
    /// derived from history ask again.
    var historyVersion: UInt64 {
        access(\.historyVersion)
        return _historyVersion
    }

    /// Bytes in the download cache, kept by the engine as downloads land and
    /// leave.
    var cacheBytes: UInt64 {
        access(\.cacheBytes)
        return _cacheBytes
    }

    // MARK: - Reading the fast slice
    //
    // Behind calls rather than a property, so a view has to mean it. Reading
    // any of these subscribes the caller to a figure that moves ten times a
    // second while anything is downloading — right for a row drawing a ring,
    // wrong for the rest of a list.

    /// The byte counts, keyed by track.
    private var figures: [Int64: TransferFigure] {
        access(\.figures)
        return _figures
    }

    /// How far the transfer for a track has got, if koan is running one.
    func figure(for track: Int64) -> TransferFigure? {
        figures[track]
    }

    /// How many transfers are moving. What the sidebar counts.
    var activeTransfers: Int {
        access(\.transfers)
        return _transfers.count(where: { !$0.state.isSettled })
    }

    /// Whether anything has settled and could be cleared away.
    var hasSettledTransfers: Bool {
        access(\.transfers)
        return _transfers.contains { $0.state.isSettled }
    }

    // MARK: - Following

    /// Follow the engine for as long as this mirror is alive.
    ///
    /// The loop *is* the subscription — there is nothing to register and
    /// nothing to unregister. A batch is everything that changed inside one of
    /// the engine's ticks, so a frame's worth of movement lands as one pass and
    /// SwiftUI sees a single consistent state rather than six.
    func start(engine: KoanEngine) {
        loop?.cancel()
        loop = Task { [weak self] in
            let stream = engine.observe()
            while let batch = await stream.next() {
                guard let self else { return }
                for slice in batch { self.apply(slice) }
            }
        }
    }

    /// Take a slice. Every one that arrives differs from the one held — the
    /// engine already decided that — so this is an assignment and a mutation
    /// notice, and never a merge.
    private func apply(_ slice: StateSlice) {
        switch slice {
        case .playback(let nowPlaying):
            mutate(\.playback) { _playback = nowPlaying }
        case .playhead(let ms, let seekableMs, let playing, let seek):
            // Stamped on arrival. The engine cannot send a clock across the
            // boundary and does not need to: the message is minutes old only
            // if it sat in a queue, and it did not.
            mutate(\.playhead) { _playhead = Playhead(positionMs: ms, playing: playing, at: .now, seek: seek) }
            if seekableMs != _seekableMs {
                mutate(\.seekableMs) { _seekableMs = seekableMs }
            }
        case .queue(let items, let version):
            mutate(\.queueRows) {
                mutate(\.queue) {
                    _queueBase = items
                    _queue = items
                    _queueVersion = version
                    _queueStamp &+= 1
                    _queueRowsStamp &+= 1
                    _wholeAt = _queueStamp
                    _patchLog = []
                    _patched = []
                    _queueAt = Dictionary(
                        items.enumerated().map { ($1.queueItemId, $0) },
                        uniquingKeysWith: { first, _ in first }
                    )
                    _rowsByTrack = [:]
                    _rowsByPlaylistEntry = [:]
                    for (row, item) in items.enumerated() {
                        if let track = item.trackId { _rowsByTrack[track, default: []].append(row) }
                        if let entry = item.playlistEntryId { _rowsByPlaylistEntry[entry, default: []].append(row) }
                    }
                    _queuedByTrack = _rowsByTrack.compactMapValues(preferred)
                    _queuedByPlaylistEntry = _rowsByPlaylistEntry.compactMapValues(preferred)
                }
            }
        case .queuePatch(let base, let items):
            // A patch to a queue that has been sent whole since is stale; and
            // an empty one on an unpatched queue says nothing.
            guard base == _queueVersion, !(items.isEmpty && _patched.isEmpty) else { return }
            mutate(\.queue) {
                _queueStamp &+= 1
                var touched = _patched
                for row in _patched { _queue[row] = _queueBase[row] }
                _patched = []
                for item in items {
                    guard let row = _queueAt[item.queueItemId] else { continue }
                    _queue[row] = item
                    _patched.append(row)
                    touched.append(row)
                }
                _patchLog.append((_queueStamp, touched))
                if _patchLog.count > 16 { _patchLog.removeFirst() }
                // A patch never changes which track or playlist entry a row
                // is, so only those indexes need asking again.
                for row in touched {
                    let item = _queue[row]
                    if let track = item.trackId {
                        _queuedByTrack[track] = _rowsByTrack[track].flatMap(preferred)
                    }
                    if let entry = item.playlistEntryId {
                        _queuedByPlaylistEntry[entry] = _rowsByPlaylistEntry[entry].flatMap(preferred)
                    }
                }
            }
        case .lock(let lock):
            mutate(\.lock) { _lock = lock }
        case .transfers(let transfers):
            mutate(\.transfers) {
                _transfers = transfers
                var arriving: [Int64: [Int64]] = [:]
                for transfer in transfers where !transfer.state.isSettled {
                    if let album = transfer.albumId { arriving[album, default: []].append(transfer.trackId) }
                }
                _arrivingByAlbum = arriving
            }
        case .figures(let figures):
            mutate(\.figures) {
                _figures = Dictionary(
                    figures.map { ($0.trackId, $0) },
                    uniquingKeysWith: { first, _ in first }
                )
            }
        case .library(let version):
            mutate(\.libraryVersion) { _libraryVersion = version }
        case .history(let version):
            mutate(\.historyVersion) { _historyVersion = version }
        case .cache(let bytes):
            if bytes != _cacheBytes {
                mutate(\.cacheBytes) { _cacheBytes = bytes }
            }
        case .tasks(let scanning, let syncing):
            if scanning != _scanning || syncing != _syncing {
                mutate(\.tasks) {
                    _scanning = scanning
                    _syncing = syncing
                }
            }
        case .sync(let progress):
            mutate(\.syncProgress) { _syncProgress = progress }
        case .covers(let progress):
            mutate(\.covers) { _covers = progress }
        case .artists(let progress):
            mutate(\.artists) { _artists = progress }
        case .devices(let devices, let target, let targetReach):
            mutate(\.devices) {
                _devices = devices
                _devicesAt = .now
                _target = target
                _targetReach = targetReach
            }
        case .connection(let connection):
            mutate(\.connection) { _connection = connection }
        case .renderers(let renderers, let output, _):
            mutate(\.renderers) {
                _renderers = renderers
                _rendererOutput = output
            }
        case .outputs(let outputs):
            mutate(\.outputs) { _outputs = outputs }
        }
    }

    /// Of the rows holding one track: a track queued twice prefers the entry
    /// that is doing something over one still sitting idle.
    private func preferred(_ rows: [Int]) -> QueueItem? {
        rows.map { _queue[$0] }.reduce(QueueItem?.none) { held, next in
            guard let held else { return next }
            return next.status == .queued ? held : next
        }
    }

    // MARK: - Observation plumbing
    //
    // What the `@Observable` macro would have written, minus the sugar that
    // insists a mutation is an assignment. A keyPath is an identity here and
    // nothing more — it is never read through.

    private func access<V>(_ keyPath: KeyPath<EngineMirror, V>) {
        registrar.access(self, keyPath: keyPath)
    }

    private func mutate<V>(_ keyPath: KeyPath<EngineMirror, V>, _ body: () -> Void) {
        registrar.withMutation(of: self, keyPath: keyPath) { body() }
    }
}

extension EngineMirror {
    /// Run `body` now, and again whenever anything it read on this mirror
    /// changes.
    ///
    /// For the handful of things that are not views and so have no body to be
    /// invalidated — Control Center, chiefly. `withObservationTracking` fires
    /// its callback *before* the mutation completes and unregisters itself, so
    /// the hop is both what lets the new value be read and what re-arms it.
    func follow(_ body: @escaping @MainActor () -> Void) {
        withObservationTracking(body) { [weak self] in
            Task { @MainActor in self?.follow(body) }
        }
    }

    /// Wait until `settled` holds, or until `deadline` passes.
    ///
    /// For the two places that have asked the engine for something and want the
    /// answer before drawing — a restored queue, a queue mutation to confirm.
    /// The mirror is observable, so the arrival is a thing to be woken by
    /// rather than looked for. The deadline is one sleep for the whole wait,
    /// and only ever gives up.
    func waitUntil(
        _ deadline: ContinuousClock.Instant,
        _ settled: @escaping @MainActor () -> Bool
    ) async {
        while !settled(), ContinuousClock.now < deadline {
            await nextChange(before: deadline)
        }
    }

    /// Resumes on the next change to anything held here, or at `deadline`.
    ///
    /// Resumed from a task rather than from the change handler itself: the
    /// handler runs *before* the mutation it is announcing, so a caller told
    /// there and then would read the value it was waiting to see change.
    ///
    /// Whichever arrives first resumes; the `Once` is what makes the other one
    /// harmless, since observation is registered for one change and a handler
    /// that lost the race still fires. A change ends the sleep, rather than
    /// leaving one task per change asleep until the deadline.
    private func nextChange(before deadline: ContinuousClock.Instant) async {
        await withCheckedContinuation { (continuation: CheckedContinuation<Void, Never>) in
            let once = Once()
            let sleep = Task { @MainActor in
                try? await Task.sleep(until: deadline, clock: .continuous)
                if once.take() { continuation.resume() }
            }
            withObservationTracking {
                _ = playback
                _ = playhead
                _ = queue
                _ = lock
                _ = transfers
                _ = figures
                _ = libraryVersion
                _ = tasks
            } onChange: {
                Task { @MainActor in
                    if once.take() {
                        sleep.cancel()
                        continuation.resume()
                    }
                }
            }
        }
    }
}

/// One-shot latch. Everything that touches it is on the main actor, so it is
/// a Bool and a method rather than anything cleverer.
@MainActor
private final class Once {
    private var spent = false

    func take() -> Bool {
        guard !spent else { return false }
        spent = true
        return true
    }
}

extension TransferState {
    var isSettled: Bool { self == .done || self == .failed }
}

extension View {
    /// Run `action` when this view appears, when `id` changes, and again
    /// whenever the library's rows change.
    ///
    /// For everything asked for on demand rather than mirrored: a record's
    /// tracks, a playlist's rows, the library's counts. The page that draws a
    /// thing is the thing that reloads it, so there is no model holding a rule
    /// about which pages to refresh — and no page that rule can miss.
    func reloading<ID: Equatable>(
        on id: ID,
        _ action: @escaping () async -> Void
    ) -> some View {
        modifier(ReloadOnLibraryChange(id: id, action: action))
    }
}

private struct ReloadOnLibraryChange<ID: Equatable>: ViewModifier {
    let id: ID
    let action: () async -> Void

    @Environment(EngineMirror.self) private var mirror

    func body(content: Content) -> some View {
        content.task(id: Key(id: id, version: mirror.libraryVersion)) { await action() }
    }

    private struct Key: Equatable {
        let id: ID
        let version: UInt64
    }
}

/// What koan is doing on its own, as one value: the only thing that reads
/// either draws a row for each, and would be invalidated by both.
struct EngineTasks: Equatable {
    /// The startup scan or the watched folders finding something.
    let scanning: Bool
    /// The automatic sync with a server.
    let syncing: Bool
}

/// Where the playhead was, and whether it is still moving.
///
/// The engine publishes one of these when a client's own reckoning would go
/// wrong, so everything that shows a position derives it from here rather than
/// waiting to be told a number. Nothing in koan ticks to keep a position up to
/// date; the anchor is what makes that possible.
struct Playhead: Equatable {
    let positionMs: UInt64
    let playing: Bool
    /// When this arrived. Local, because it is compared only with `Date.now`.
    let at: Date
    /// The seeks the player in view had answered when it said this
    /// (`KoanEngine.seeks`). Nil from a device that does not say.
    let seek: UInt64?

    /// Where the playhead is at `date`, by this anchor's reckoning.
    func at(_ date: Date = .now) -> UInt64 {
        guard playing else { return positionMs }
        return positionMs + UInt64(max(0, date.timeIntervalSince(at)) * 1000)
    }

    /// The same, capped at a track's length — a prediction runs past the end
    /// of a track for as long as it takes the engine to say the next one has
    /// started.
    func at(_ date: Date = .now, within durationMs: UInt64) -> UInt64 {
        durationMs > 0 ? min(at(date), durationMs) : at(date)
    }
}
