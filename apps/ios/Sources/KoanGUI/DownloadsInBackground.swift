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
/// It is asked for when the person asks for downloads, in front, as Apple
/// means these tasks to start: the number of downloads asked for rising
/// while the app is active, which only a Download tap does (tracks fetched
/// to play are not asked for, and put up no activity). It runs on whether
/// they stay or leave, until nothing is left to arrive. Leaving with
/// downloads still to fetch and no task running asks again, the fallback
/// for a task that ended or was never allowed.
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
    /// The downloads asked for, as last read: `nil` until the first read,
    /// which only sets where a rise is counted from.
    private var asked: UInt32?
    /// A request is with the system and has not begun or been refused.
    private var pending = false

    /// The running task; the tracks finished when it began and since; when
    /// it last moved, and how far.
    private var task: BGContinuedProcessingTask?
    private var finishedBefore: Set<Int64> = []
    private var arrived: Set<Int64> = []
    private var movedAt = ContinuousClock.now
    private var movedTo: Int64 = -1
    private var watchdog: Task<Void, Never>?
    private var held = UIBackgroundTaskIdentifier.invalid

    /// What can still arrive: waiting its turn, or claimed by a worker.
    /// Failed downloads wait for a retry and are not counted.
    private var remaining: UInt32 { waiting + UInt32(claimed.count) }

    init(engine: KoanEngine) {
        self.engine = engine
        let center = NotificationCenter.default
        observers.append(center.addObserver(
            forName: UIApplication.willResignActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.leaving() } })
        observers.append(center.addObserver(
            forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
        ) { [weak self] _ in MainActor.assumeIsolated { self?.releaseHeld() } })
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
                finished = Set(transfers.filter { $0.state == .done }.map(\.trackId))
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
            // More asked for than before, with the app in front: the person
            // just tapped Download.
            let rose = self.asked.map { $0 < owed.owed } ?? false
            self.asked = owed.owed
            if rose, UIApplication.shared.applicationState == .active {
                self.start(leaving: false)
            }
            self.report()
        }
    }

    // MARK: Starting

    /// The fallback: leaving with downloads still to fetch and no task.
    private func leaving() {
        start(leaving: true)
    }

    /// Ask the system for a task, unless one is running or asked for. When
    /// leaving and refused, the half-minute any app gets instead.
    private func start(leaving: Bool) {
        guard remaining > 0, !outOfReach, task == nil, !pending else { return }
        let identifier = Self.prefix + UUID().uuidString
        let request = BGContinuedProcessingTaskRequest(
            identifier: identifier,
            title: "Downloading music",
            subtitle: subtitle()
        )
        // Now or not at all: a task queued behind others would start after
        // the app is already suspended.
        request.strategy = .fail
        pending = true
        let registered = BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier, using: .main
        ) { [weak self] task in
            guard let task = task as? BGContinuedProcessingTask else {
                task.setTaskCompleted(success: false)
                return
            }
            MainActor.assumeIsolated {
                self?.pending = false
                guard let self else {
                    task.setTaskCompleted(success: false)
                    return
                }
                self.began(task)
            }
        }
        guard registered else {
            pending = false
            engine.logNote(message: "downloads: background task not registered")
            if leaving { hold() }
            return
        }
        do {
            try BGTaskScheduler.shared.submit(request)
            // Accepted, it begins at once (`.fail`); one that never does is
            // not waited on for ever.
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(10))
                guard let self, self.task == nil else { return }
                self.pending = false
            }
        } catch {
            pending = false
            engine.logNote(message: "downloads: background task refused: \(error)")
            if leaving { hold() }
        }
    }

    private func began(_ task: BGContinuedProcessingTask) {
        self.task = task
        finishedBefore = finished
        arrived = []
        movedAt = .now
        movedTo = -1
        releaseHeld()
        // The person stopped it from the Live Activity, or the system needed
        // the time back. The downloads stay owed.
        task.expirationHandler = { [weak self] in
            Task { @MainActor in self?.ended(success: false) }
        }
        // Nothing arriving for a while ends it: the server out of reach, or
        // nothing left that will move.
        watchdog = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .seconds(15))
                guard let self, !Task.isCancelled else { return }
                if ContinuousClock.now - self.movedAt > Self.patience {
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
        if remaining == 0 {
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
        task.progress.totalUnitCount = total
        task.progress.completedUnitCount = min(done, total - 1)
        task.updateTitle(
            outOfReach ? "Waiting for your server" : "Downloading music",
            subtitle: subtitle()
        )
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
