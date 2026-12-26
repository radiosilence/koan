import ActivityKit
import KoanFFI
import UIKit

/// Starts, updates and ends the lock screen's Live Activity as this phone
/// starts and stops controlling another device, or playing to a renderer. See
/// `RemoteActivity`.
///
/// A device's is updated from here while the app runs, and by the server's
/// pushes once iOS has suspended it; the push token goes up the link for that.
/// It lasts exactly as long as the phone controls the device, which the engine
/// keeps on disk: an app iOS suspended or killed comes back controlling the
/// same one, and takes up the activity it left rather than starting a second.
///
/// A renderer's is updated from here alone, as the app runs for as long as the
/// renderer plays. It lasts while the renderer is the output and something is
/// loaded, and goes when the app does.
@MainActor
final class RemoteActivityController {
    /// What an activity is about, and what it would show.
    private struct Subject {
        let attributes: RemoteActivity
        let state: RemoteActivity.ContentState
    }

    private let engine: KoanEngine
    private var activity: Activity<RemoteActivity>?
    private var following: [Task<Void, Never>] = []
    private var shown: RemoteActivity.ContentState?
    /// When what is shown goes stale.
    private var staleAt: Date?
    /// The last change sent to an activity, which waits for the one before.
    private var sending: Task<Void, Never>?
    /// What the person swept the activity of off the lock screen. It stays
    /// off until something else is to be shown.
    private var dismissed: String?
    /// The sleeve as the activity carries it, and which record it is of.
    private var sleeve: (album: Int64, data: Data?)?
    private var observers: [NSObjectProtocol] = []

    private var devices: [DeviceInfo] = []
    private var devicesAt = Date.now
    private var target: String?

    private var output: RendererOutput?
    private var nowPlaying: NowPlaying?
    private var positionMs: UInt64 = 0
    private var positionAt = Date.now
    /// The volume last asked of the renderer, and when: what a second tap
    /// steps from while the first is on its way.
    private var asked: (volume: UInt8, at: Date)?
    /// What buttons are waiting to see: see `until`.
    private var awaited: [UUID: (seen: () -> Bool, waiting: CheckedContinuation<Void, Never>)] = [:]

    init(engine: KoanEngine) {
        self.engine = engine
        Task { [weak self] in
            await RemoteActivityCommands.shared.set(.init(
                device: { device, command in
                    try await engine.commandDevice(id: device, command: command)
                },
                renderer: { [weak self] action in try await self?.perform(action) }
            ))
        }
        for left in Activity<RemoteActivity>.activities {
            // A renderer's is of a run of the app that is over.
            if activity == nil, left.attributes.isRenderer != true {
                activity = left
                follow(left)
            } else {
                let id = left.id
                Task.detached { await Self.running(id)?.end(nil, dismissalPolicy: .immediate) }
            }
        }
        let stream = engine.observeActivity()
        Task { [weak self] in
            while let batch = await stream.next() {
                guard let self else { return }
                for slice in batch { self.take(slice) }
                self.refresh()
                for (id, wait) in self.awaited where wait.seen() { self.stopWaiting(id) }
            }
        }
        let centre = NotificationCenter.default
        observers = [
            // iOS lets an activity begin only with the app in front.
            centre.addObserver(
                forName: UIApplication.didBecomeActiveNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.refresh() }
            },
            centre.addObserver(
                forName: UIApplication.willTerminateNotification, object: nil, queue: .main
            ) { [weak self] _ in
                MainActor.assumeIsolated { self?.endForGood() }
            },
        ]
    }

    private func take(_ slice: StateSlice) {
        switch slice {
        case .devices(let devices, let target, _):
            self.devices = devices
            devicesAt = .now
            self.target = target
        case .renderers(_, let output, _):
            self.output = output
        case .playback(let nowPlaying):
            self.nowPlaying = nowPlaying
        case .playhead(let positionMs, _, _, _):
            self.positionMs = positionMs
            positionAt = .now
        default:
            break
        }
    }

    /// The device being controlled, or else the renderer this phone plays to:
    /// what the app itself shows as playing. Nil for neither.
    private func subject() -> Subject? {
        if let target {
            guard let device = devices.first(where: { $0.id == target }) else { return nil }
            return Subject(
                attributes: RemoteActivity(deviceId: target),
                state: RemoteActivity.ContentState(
                    device: device.name,
                    linked: device.awake,
                    title: device.title,
                    artist: Self.names(device.artistCredit),
                    album: device.album,
                    playing: device.state == .playing,
                    positionMs: device.positionMs,
                    durationMs: device.durationMs,
                    at: devicesAt.timeIntervalSince1970,
                    art: thumbnail(for: device.albumId)
                )
            )
        }
        guard let output, let nowPlaying, let entry = nowPlaying.entry else { return nil }
        return Subject(
            attributes: RemoteActivity(deviceId: output.udn, isRenderer: true),
            state: RemoteActivity.ContentState(
                device: output.name,
                linked: true,
                title: entry.title,
                artist: Self.names(entry.artistCredit),
                album: entry.album,
                playing: nowPlaying.state == .playing,
                positionMs: positionMs,
                durationMs: nowPlaying.durationMs,
                at: positionAt.timeIntervalSince1970,
                art: thumbnail(for: entry.albumId),
                volume: output.volume
            )
        )
    }

    private static func names(_ credit: [CreditPart]) -> String? {
        credit.isEmpty ? nil : credit.map(\.text).joined()
    }

    private func refresh() {
        guard let subject = subject() else {
            // A device being controlled and not listed yet may still be.
            if target == nil {
                end()
                dismissed = nil
            }
            return
        }
        let (state, id) = (subject.state, subject.attributes.deviceId)
        if dismissed != id { dismissed = nil }
        if let activity, activity.attributes.deviceId == id {
            let stale = staleAt.map { $0 <= .now } ?? false
            guard stale || !Self.looksTheSame(state, shown) else { return }
            shown = state
            let content = Self.content(subject)
            staleAt = content.staleDate
            let running = activity.id
            send { await Self.running(running)?.update(content) }
        } else {
            end()
            start(subject)
        }
    }

    /// How long a paused renderer's activity is good for. The app is suspended
    /// meanwhile, and iOS may end it without a word.
    private static let pausedFor: TimeInterval = 30 * 60

    /// A renderer's activity goes stale once its track should have ended with
    /// no word of the next, or it has been paused for long: the app may have
    /// gone without ending it. A device's is the server's to keep.
    private static func content(_ subject: Subject) -> ActivityContent<RemoteActivity.ContentState> {
        let state = subject.state
        let stale: Date? = if subject.attributes.isRenderer != true {
            nil
        } else if !state.playing {
            .now.addingTimeInterval(pausedFor)
        } else if state.durationMs > 0 {
            state.ends.addingTimeInterval(60)
        } else {
            nil
        }
        return ActivityContent(state: state, staleDate: stale)
    }

    private func send(_ change: @escaping @Sendable () async -> Void) {
        let before = sending
        sending = Task.detached {
            await before?.value
            await change()
        }
    }

    /// Whether `state` would show what `shown` already does. The device list
    /// is sent again for reasons of its own (another device moving, a reach
    /// changing), and each arrival stamps `at` afresh and reckons the playhead
    /// again, so the states themselves never compare equal while something
    /// plays: every resend would be an update of the activity, which iOS
    /// rations and the widget draws again. A playing track is judged by when
    /// it started, to the second, which is what its progress is drawn from.
    private static func looksTheSame(
        _ state: RemoteActivity.ContentState, _ shown: RemoteActivity.ContentState?
    ) -> Bool {
        guard let shown else { return false }
        guard state.device == shown.device, state.linked == shown.linked,
              state.title == shown.title, state.artist == shown.artist,
              state.album == shown.album, state.playing == shown.playing,
              state.durationMs == shown.durationMs, state.art == shown.art,
              state.volume == shown.volume
        else { return false }
        if state.playing {
            return abs(state.started.timeIntervalSince(shown.started)) < 1
        }
        return state.positionMs / 1000 == shown.positionMs / 1000
    }

    /// The record's sleeve at a size the activity can carry, once it has been
    /// fetched. The fetch itself runs off to one side and refreshes when done.
    /// Each record is fetched once: one without art, or whose fetch failed,
    /// stays without a sleeve rather than being asked for again.
    private func thumbnail(for album: Int64?) -> Data? {
        guard let album else { return nil }
        if let sleeve, sleeve.album == album { return sleeve.data }
        sleeve = (album, nil)
        let engine = engine
        Task {
            guard let art = try? await engine.albumCoverArt(albumId: album, size: 144),
                  let small = await Task.detached(operation: { Self.jpeg(art.data) }).value,
                  sleeve?.album == album
            else { return }
            sleeve = (album, small)
            refresh()
        }
        return nil
    }

    /// Small enough for the 4 KB Apple allows an activity's state.
    private nonisolated static func jpeg(_ data: Data) -> Data? {
        guard let image = UIImage(data: data) else { return nil }
        let side: CGFloat = 96
        let format = UIGraphicsImageRendererFormat()
        format.scale = 1
        let renderer = UIGraphicsImageRenderer(size: CGSize(width: side, height: side), format: format)
        let small = renderer.image { _ in
            image.draw(in: CGRect(x: 0, y: 0, width: side, height: side))
        }
        return [0.6, 0.45, 0.3].lazy
            .compactMap { small.jpegData(compressionQuality: $0) }
            .first { $0.count <= 1900 }
    }

    private func start(_ subject: Subject) {
        guard dismissed != subject.attributes.deviceId,
              UIApplication.shared.applicationState != .background,
              ActivityAuthorizationInfo().areActivitiesEnabled
        else { return }
        let content = Self.content(subject)
        do {
            let started = try Activity.request(
                attributes: subject.attributes,
                content: content,
                pushType: subject.attributes.isRenderer == true ? nil : .token
            )
            activity = started
            shown = subject.state
            staleAt = content.staleDate
            follow(started)
        } catch {
            engine.logNote(message: "live activity refused: \(error)")
        }
    }

    /// Hand a device's push tokens to the link as iOS issues them, and hear
    /// when the activity goes: iOS ends one after eight hours, and the person
    /// can sweep it away.
    private func follow(_ activity: Activity<RemoteActivity>) {
        let (engine, id, device) = (engine, activity.id, activity.attributes.deviceId)
        following = [
            Task { [weak self] in
                for await state in activity.activityStateUpdates {
                    guard state == .ended || state == .dismissed else { continue }
                    self?.gone(id, dismissed: state == .dismissed)
                    return
                }
            },
        ]
        guard activity.attributes.isRenderer != true else { return }
        following.append(Task {
            for await data in activity.pushTokenUpdates {
                let token = data.map { String(format: "%02x", $0) }.joined()
                engine.setLiveActivity(token: token, device: device, sandbox: PushDelegate.sandbox)
            }
        })
    }

    /// The activity went without this ending it. One iOS ended is begun again
    /// when the app is next in front.
    private func gone(_ id: String, dismissed swept: Bool) {
        guard let activity, activity.id == id else { return }
        if swept { dismissed = activity.attributes.deviceId }
        forget()
    }

    /// Let go of the activity, with nothing more to be sent to it.
    private func forget() {
        for task in following { task.cancel() }
        following = []
        if activity?.attributes.isRenderer != true {
            engine.setLiveActivity(token: nil, device: nil, sandbox: false)
        }
        activity = nil
        shown = nil
        staleAt = nil
    }

    private func end() {
        guard let id = activity?.id else { return }
        forget()
        send { await Self.running(id)?.end(nil, dismissalPolicy: .immediate) }
    }

    /// The app is quitting, and a renderer's activity with it. A device's
    /// stays: the server keeps it, and the next run takes it up. Waited for,
    /// since the process ends when this returns.
    private func endForGood() {
        guard let activity, activity.attributes.isRenderer == true else { return }
        let id = activity.id
        let ended = DispatchSemaphore(value: 0)
        Task.detached {
            await Self.running(id)?.end(nil, dismissalPolicy: .immediate)
            ended.signal()
        }
        _ = ended.wait(timeout: .now() + 1)
    }

    /// The activity with this id, found where it is used. An `Activity` is not
    /// `Sendable`, so the one held here cannot be handed to a task; its id can.
    private nonisolated static func running(_ id: String) -> Activity<RemoteActivity>? {
        Activity<RemoteActivity>.activities.first { $0.id == id }
    }

    // MARK: The renderer's buttons

    /// How far a tap moves the volume.
    private static let step: UInt8 = 5

    /// How long an app a button has just launched takes to find the renderer
    /// it last played to, at most.
    private static let finding: Duration = .seconds(10)

    /// iOS may suspend the app the moment a button's intent returns, so each
    /// is held until what it asked for has happened and the activity shows it.
    private func perform(_ action: RemoteAction) async throws {
        // With no renderer the music would come out of the phone.
        await until(Self.finding) { self.output != nil }
        // While another device is controlled, these commands would go to it.
        guard target == nil, let output else { return }
        switch action {
        case .previous: try await skip { try await engine.previous() }
        case .next: try await skip { try await engine.next() }
        case .pause:
            try await engine.pause()
            await until(.seconds(5)) { self.nowPlaying?.state != .playing }
        case .resume:
            // Playing, the silent output that keeps the app running has
            // started.
            try await engine.resume()
            await until(.seconds(15)) { self.nowPlaying?.state == .playing }
        case .quieter: try await turn(output) { $0 > Self.step ? $0 - Self.step : 0 }
        case .louder: try await turn(output) { min($0 + Self.step, 100) }
        }
        await sending?.value
    }

    /// Until another entry is current, or the same one is back at its start.
    private func skip(_ command: () async throws -> Void) async throws {
        let (item, asked) = (nowPlaying?.queueItemId, Date.now)
        try await command()
        await until(.seconds(5)) {
            self.nowPlaying?.queueItemId != item || (self.positionAt > asked && self.positionMs < 1000)
        }
    }

    private func turn(_ output: RendererOutput, _ to: (UInt8) -> UInt8) async throws {
        guard let heard = output.volume else { return }
        let from = if let asked, asked.at.timeIntervalSinceNow > -2 { asked.volume } else { heard }
        let volume = to(from)
        asked = (volume, .now)
        try await engine.setOutputVolume(volume: volume)
        await until(.seconds(5)) { self.output?.volume == volume }
    }

    /// Wait for the engine's state to be as `seen` has it, for `limit` at most.
    private func until(_ limit: Duration, _ seen: @escaping () -> Bool) async {
        guard !seen() else { return }
        let id = UUID()
        let late = Task {
            try await Task.sleep(for: limit)
            stopWaiting(id)
        }
        await withCheckedContinuation { awaited[id] = (seen, $0) }
        late.cancel()
    }

    private func stopWaiting(_ id: UUID) {
        awaited.removeValue(forKey: id)?.waiting.resume()
    }
}
