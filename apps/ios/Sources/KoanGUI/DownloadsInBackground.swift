import BackgroundTasks
import KoanFFI
import UIKit

/// Keeps downloads the person asked for going once the app leaves the screen,
/// and shows how far they have got there.
///
/// iOS suspends an app soon after it leaves unless it is playing, so a record
/// asked for and left to arrive would otherwise stop with the first track.
/// This asks for a continued processing task (iOS 26): the system keeps the
/// app running while the task reports progress, and draws that progress in a
/// Live Activity of its own on the Lock Screen and in the Dynamic Island,
/// where the person can also stop it.
///
/// It is asked for in front, as Apple means these tasks to start: whenever
/// the app is active with downloads the person asked for still to arrive
/// and no task running, checked as the downloads move and as the app comes
/// forward. Only a Download tap asks for downloads: tracks fetched to play
/// put up no activity. It runs on whether they stay or leave, until nothing
/// is left to arrive. One the person stops from the activity stays stopped
/// until they ask for more. Leaving with anything still to fetch holds the
/// half-minute any app gets, and asks for a task if none is running.
///
/// The task only keeps the process awake; the engine's download queue does
/// the fetching, as it does in front. Stopping it, or the system ending it,
/// cancels nothing: what is owed stays owed in the database and carries on
/// when the app is next in front. Where the system will not run a task, a
/// plain background task buys the half-minute it gives instead.
@MainActor
final class DownloadsInBackground {
    /// Registered and submitted afresh each time, under this prefix; the
    /// Info.plist permits `cc.blit.koan.downloads.*`.
    private static let prefix = "cc.blit.koan.downloads."
    /// How long the task may go without a byte arriving before it gives up:
    /// the server out of reach, or nothing left that will move. A task
    /// making no progress is the first the system ends anyway.
    private static let patience: Duration = .seconds(45)

    private let engine: KoanEngine
    private var observers: [NSObjectProtocol] = []

    /// What the stream last said: tracks waiting their turn, transfers
    /// claimed or running, and those finished.
    private var waiting: UInt32 = 0
    private var claimed: Set<Int64> = []
    private var finished: Set<Int64> = []
    /// The running transfers' shares, 0–1, by track.
    private var running: [Int64: Double] = [:]
    private var runningIds: Set<Int64> = []
    private var current: Transfer?
    private var outOfReach = false
    private var waitingRead: Task<Void, Never>?
    /// The downloads the person asked for still to arrive, as last read.
    private var owed: UInt32 = 0
    /// The request with the system that has not begun: a task that begins
    /// for any other is late, and is let go.
    private var requested: String?
    /// The task was stopped (from its activity, or by the system, which
    /// does not say which) with this many owed, lowered as they arrive: none
    /// starts again until more are asked for.
    private var stoppedAt: UInt32?
    /// The watchdog ended a task that was not moving: none starts again
    /// until a track arrives.
    private var stalled = false

    /// The running task; the tracks finished when it began and since; when
    /// it last moved, and how far.
    private var task: BGContinuedProcessingTask?
    private var finishedBefore: Set<Int64> = []
    private var arrived: Set<Int64> = []
    private var movedAt = ContinuousClock.now
    private var movedTo: Int64 = -1
    private var watchdog: Task<Void, Never>?
    private var held = UIBackgroundTaskIdentifier.invalid
    /// What the task's activity last showed, and when its progress was last
    /// set: each is updated only when it changed, the progress at most once
    /// a second, since every update is drawn again on the Lock Screen and
    /// the figures behind it arrive several times a second.
    private var shownTitle: (title: String, subtitle: String)?
    private var shownArrived = -1
    private var progressAt = ContinuousClock.now

    /// What can still arrive: waiting its turn, or claimed by a worker.
    /// Failed downloads wait for a retry and are not counted.
    private var remaining: UInt32 { waiting + UInt32(claimed.count) }

    init(engine: KoanEngine) {
        self.engine = engine
        let center = NotificationCenter.default
        observers.append(center.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.leaving() } })
        observers.append(center.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.releaseHeld()
                self?.startIfWanted()
            }
        })
        let stream = engine.observeTransfers()
        Task { [weak self] in
            while let batch = await stream.next() {
                guard let self else { return }
                self.take(batch)
            }
        }
    }

    // MARK: Following the downloads

    private func take(_ batch: [StateSlice]) {
        var moved = false
        for slice in batch {
            switch slice {
            case .transfers(let transfers):
                current = transfers.first { $0.state == .running }
                runningIds = Set(transfers.filter { $0.state == .running }.map(\.trackId))
                claimed = Set(
                    transfers.filter { $0.state == .running || $0.state == .queued }.map(\.trackId)
                )
                let done = Set(transfers.filter { $0.state == .done }.map(\.trackId))
                if !done.subtracting(finished).isEmpty { stalled = false }
                finished = done
                running = running.filter { runningIds.contains($0.key) }
                if task != nil { arrived.formUnion(finished.subtracting(finishedBefore)) }
                moved = true
            case .figures(let figures):
                running = Dictionary(
                    figures.filter { runningIds.contains($0.trackId) }
                        .map { ($0.trackId, $0.progress ?? 0) },
                    uniquingKeysWith: { a, _ in a }
                )
            case .connection(let connection):
                outOfReach = connection.outOfReach
            default:
                break
            }
        }
        if moved { readWaiting() }
        report()
    }

    /// How many tracks wait their turn, read again whenever the transfers
    /// move: a worker taking one moves them.
    private func readWaiting() {
        waitingRead?.cancel()
        let engine = engine
        waitingRead = Task { [weak self] in
            guard let owed = try? await engine.owedDownloads(limit: 0) else { return }
            guard !Task.isCancelled, let self else { return }
            self.waiting = owed.waitingCount
            self.owed = owed.owed
            if let stopped = self.stoppedAt {
                // Lowered as they arrive, so that asking for more after some
                // have is still more.
                self.stoppedAt = owed.owed > stopped || owed.owed == 0
                    ? nil : min(stopped, owed.owed)
            }
            self.startIfWanted()
            self.report()
        }
    }

    // MARK: Starting

    /// Leaving: the half-minute any app gets while anything is still to
    /// fetch and no task keeps it running (released when one begins), and a
    /// task if the person's downloads want one.
    private func leaving() {
        if remaining > 0, task == nil { hold() }
        start()
    }

    /// In front, with the person's downloads still to arrive: a task, if
    /// none is running.
    private func startIfWanted() {
        guard UIApplication.shared.applicationState == .active else { return }
        start()
    }

    /// Ask the system for a task, unless one is running or asked for, the
    /// person's downloads want none, or they stopped the last one.
    private func start() {
        guard owed > 0, remaining > 0, !outOfReach, stoppedAt == nil, !stalled,
              task == nil, requested == nil
        else { return }
        let identifier = Self.prefix + UUID().uuidString
        let request = BGContinuedProcessingTaskRequest(
            identifier: identifier,
            title: "Downloading music",
            subtitle: subtitle()
        )
        // Now or not at all: a task queued behind others would start after
        // the app is already suspended.
        request.strategy = .fail
        requested = identifier
        let registered = BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier, using: .main
        ) { [weak self] task in
            MainActor.assumeIsolated {
                guard let self, let continued = task as? BGContinuedProcessingTask,
                      self.requested == identifier, self.task == nil
                else {
                    // Not ours to run: of another type, or late for a request
                    // given up on.
                    if self?.requested == identifier { self?.requested = nil }
                    task.setTaskCompleted(success: false)
                    return
                }
                self.requested = nil
                self.began(continued)
            }
        }
        guard registered else {
            requested = nil
            engine.logNote(message: "downloads: background task not registered")
            return
        }
        do {
            try BGTaskScheduler.shared.submit(request)
            // Accepted, it begins at once (`.fail`); one that never does is
            // given up on, and a late start is let go.
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(10))
                guard let self, self.requested == identifier else { return }
                self.requested = nil
                BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
            }
        } catch {
            requested = nil
            engine.logNote(message: "downloads: background task refused: \(error)")
        }
    }

    private func began(_ task: BGContinuedProcessingTask) {
        self.task = task
        finishedBefore = finished
        arrived = []
        shownTitle = nil
        shownArrived = -1
        movedAt = .now
        movedTo = -1
        releaseHeld()
        // The person stopped it from the Live Activity, or the system needed
        // the time back. The downloads stay owed; no task starts again until
        // more are asked for.
        task.expirationHandler = { [weak self] in
            Task { @MainActor in
                guard let self else { return }
                self.stoppedAt = self.owed
                self.ended(success: false)
            }
        }
        // Nothing arriving for a while ends it: the server out of reach, or
        // nothing left that will move.
        watchdog = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard let self, !Task.isCancelled else { return }
                if ContinuousClock.now - self.movedAt > Self.patience {
                    self.stalled = true
                    self.ended(success: false)
                    return
                }
            }
        }
        report()
    }

    private func ended(success: Bool) {
        watchdog?.cancel()
        watchdog = nil
        guard let task else { return }
        self.task = nil
        task.setTaskCompleted(success: success)
    }

    /// Progress in hundredths of a track: the tracks arrived since the task
    /// began and the running ones by their share, out of those and what can
    /// still arrive.
    private func report() {
        if remaining == 0 { releaseHeld() }
        guard let task else { return }
        // Done once the person's downloads are all here, whatever is still
        // fetched to play.
        if remaining == 0 || owed == 0 {
            task.progress.completedUnitCount = task.progress.totalUnitCount
            ended(success: true)
            return
        }
        let total = Int64(arrived.count + Int(remaining)) * 100
        let partial = running.values.reduce(0, +)
        let done = Int64(arrived.count) * 100 + Int64(partial * 100)
        if done > movedTo {
            movedTo = done
            movedAt = .now
        }
        let now = ContinuousClock.now
        if total != task.progress.totalUnitCount || arrived.count != shownArrived
            || now - progressAt >= .seconds(1)
        {
            progressAt = now
            shownArrived = arrived.count
            task.progress.totalUnitCount = total
            task.progress.completedUnitCount = min(done, total - 1)
        }
        let title = outOfReach ? "Waiting for your server" : "Downloading music"
        let subtitle = subtitle()
        if shownTitle?.title != title || shownTitle?.subtitle != subtitle {
            shownTitle = (title, subtitle)
            task.updateTitle(title, subtitle: subtitle)
        }
    }

    /// "3 of 422 · RSHD — Machine Girl".
    private func subtitle() -> String {
        let count = "\(arrived.count) of \(arrived.count + Int(remaining))"
        guard let current else { return count }
        return "\(count) · \(current.title) — \(current.artist)"
    }

    // MARK: Without a task

    /// The half-minute or so iOS gives any app that asks, so the transfers
    /// running now can land.
    private func hold() {
        guard held == .invalid else { return }
        held = UIApplication.shared.beginBackgroundTask(withName: "koan downloads") { [weak self] in
            MainActor.assumeIsolated { self?.releaseHeld() }
        }
    }

    private func releaseHeld() {
        guard held != .invalid else { return }
        UIApplication.shared.endBackgroundTask(held)
        held = .invalid
    }
}
