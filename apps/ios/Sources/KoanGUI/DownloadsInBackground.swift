import BackgroundTasks
import KoanFFI
import UIKit

/// Keeps downloads the person asked for going once the app leaves the screen,
/// and shows how far they have got there.
///
/// iOS suspends an app soon after it leaves unless it is playing, so a record
/// asked for and left to arrive would otherwise stop with the first track. On
/// leaving with downloads owed, this asks for a continued processing task
/// (iOS 26): the system keeps the app running while the task reports
/// progress, and draws that progress in a Live Activity of its own on the
/// Lock Screen and in the Dynamic Island, where the person can also stop it.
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
    /// How long the server may be out of reach before the task gives up:
    /// a task making no progress is the first the system ends anyway.
    private static let patience: Duration = .seconds(45)

    private let engine: KoanEngine
    private var observers: [NSObjectProtocol] = []

    /// What the stream last said.
    private var owed: UInt32 = 0
    /// The running transfers' shares, 0–1, by track.
    private var running: [Int64: Double] = [:]
    private var runningIds: Set<Int64> = []
    private var current: Transfer?
    private var outOfReach = false
    private var owedRead: Task<Void, Never>?

    /// The running task, and how many tracks have arrived since it began.
    private var task: BGContinuedProcessingTask?
    private var arrived: UInt32 = 0
    private var stalled: Task<Void, Never>?
    private var held = UIBackgroundTaskIdentifier.invalid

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
                running = running.filter { runningIds.contains($0.key) }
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
        if moved { readOwed() }
        report()
    }

    /// How many downloads are owed, read again whenever the transfers move:
    /// a transfer settling is a track arriving, or one more taken off the
    /// queue's waiting list.
    private func readOwed() {
        owedRead?.cancel()
        let engine = engine
        owedRead = Task { [weak self] in
            guard let owed = try? await engine.owedDownloads(limit: 0) else { return }
            guard !Task.isCancelled, let self else { return }
            if self.task != nil, owed.owed < self.owed {
                self.arrived += self.owed - owed.owed
            }
            self.owed = owed.owed
            self.report()
        }
    }

    // MARK: Leaving

    private func leaving() {
        guard owed > 0, task == nil else { return }
        let identifier = Self.prefix + UUID().uuidString
        let request = BGContinuedProcessingTaskRequest(
            identifier: identifier,
            title: "Downloading music",
            subtitle: subtitle()
        )
        // Now or not at all: a task queued behind others would start after
        // the app is already suspended.
        request.strategy = .fail
        let registered = BGTaskScheduler.shared.register(
            forTaskWithIdentifier: identifier, using: .main
        ) { [weak self] task in
            guard let task = task as? BGContinuedProcessingTask else {
                task.setTaskCompleted(success: false)
                return
            }
            MainActor.assumeIsolated {
                guard let self else {
                    task.setTaskCompleted(success: false)
                    return
                }
                self.began(task)
            }
        }
        guard registered else {
            engine.logNote(message: "downloads: background task not registered")
            hold()
            return
        }
        do {
            try BGTaskScheduler.shared.submit(request)
        } catch {
            engine.logNote(message: "downloads: background task refused: \(error)")
            hold()
        }
    }

    private func began(_ task: BGContinuedProcessingTask) {
        self.task = task
        arrived = 0
        releaseHeld()
        // The person stopped it from the Live Activity, or the system needed
        // the time back. The downloads stay owed.
        task.expirationHandler = { [weak self] in
            Task { @MainActor in self?.ended(success: false) }
        }
        report()
    }

    private func ended(success: Bool) {
        stalled?.cancel()
        stalled = nil
        guard let task else { return }
        self.task = nil
        task.setTaskCompleted(success: success)
    }

    /// Progress in hundredths of a track: what has arrived since the task
    /// began, the running ones by their share, out of that and what is owed.
    private func report() {
        if owed == 0 { releaseHeld() }
        guard let task else { return }
        if owed == 0 {
            task.progress.completedUnitCount = task.progress.totalUnitCount
            ended(success: true)
            return
        }
        let total = Int64(arrived + owed) * 100
        let partial = running.values.reduce(0, +)
        let done = Int64(arrived) * 100 + Int64(partial * 100)
        task.progress.totalUnitCount = total
        task.progress.completedUnitCount = min(done, total - 1)
        task.updateTitle(
            outOfReach ? "Waiting for your server" : "Downloading music",
            subtitle: subtitle()
        )
        if outOfReach {
            if stalled == nil {
                stalled = Task { [weak self] in
                    try? await Task.sleep(for: Self.patience)
                    guard !Task.isCancelled else { return }
                    self?.ended(success: false)
                }
            }
        } else {
            stalled?.cancel()
            stalled = nil
        }
    }

    /// "3 of 422 · RSHD — Machine Girl".
    private func subtitle() -> String {
        let count = "\(arrived) of \(arrived + owed)"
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
