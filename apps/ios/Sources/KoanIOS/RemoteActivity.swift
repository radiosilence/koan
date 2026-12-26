import ActivityKit
import AppIntents
import Foundation

/// The lock screen's view of music playing somewhere other than this phone: on
/// another device it is controlling, or on the UPnP renderer it plays to.
///
/// iOS gives the system's Now Playing controls only to the app producing the
/// audio, which a phone controlling another device is not. A Live Activity is
/// what iOS offers instead: the server pushes it each change the device
/// reports, so it stays right with the app suspended, and its buttons run
/// `RemoteControlIntent` without opening the app. A phone playing to a
/// renderer has the Now Playing controls while no other app plays, and they
/// have no volume for the renderer; the activity does, and the app, which runs
/// as long as the renderer plays, updates it.
///
/// Compiled into both the app and the widget extension that draws it.
struct RemoteActivity: ActivityAttributes {
    /// What the server sends as `content-state`; see `push::ActivityState`.
    /// Servers of any age send it, so a field added here is optional.
    struct ContentState: Codable, Hashable {
        var device: String
        var linked: Bool
        var title: String?
        var artist: String?
        var album: String?
        var playing: Bool
        var positionMs: UInt64
        var durationMs: UInt64
        /// When `positionMs` was true, in Unix seconds.
        var at: Double
        /// The sleeve, a small JPEG; base64 in the server's pushes.
        var art: Data?
        /// 0–100, for a renderer whose volume can be set from here.
        var volume: UInt8?

        /// When the track started, had it played without a pause since.
        var started: Date {
            Date(timeIntervalSince1970: at - Double(positionMs) / 1000)
        }

        var ends: Date {
            started.addingTimeInterval(Double(durationMs) / 1000)
        }
    }

    /// The device shown, which the buttons command; the renderer's UDN when it
    /// is one.
    var deviceId: String
    /// It is a renderer this phone plays to, so the buttons command this
    /// phone. Nil in an activity begun by a version that showed only devices.
    var isRenderer: Bool?
}

/// What a button asks for.
enum RemoteAction: String {
    case previous, pause, resume, next
    /// A step of the renderer's volume.
    case quieter, louder
}

/// A button on the Live Activity: one link command to the device it shows.
/// Runs in the app's process, which iOS wakes for it.
struct RemoteControlIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Control the device kōan is playing on"
    static let isDiscoverable = false

    @Parameter(title: "Device") var device: String
    /// The link command, as the link carries it: `{"type":"pause"}`.
    @Parameter(title: "Command") var command: String

    init() {}

    init(device: String, action: RemoteAction) {
        self.device = device
        command = #"{"type":"\#(action.rawValue)"}"#
    }

    func perform() async throws -> some IntentResult {
        try await RemoteActivityCommands.shared.handlers().device(device, command)
        return .result()
    }
}

/// A button on the Live Activity of a renderer this phone plays to. An
/// `AudioPlaybackIntent` because the app may be suspended, with the renderer
/// paused, and has to start its audio session again to go on.
struct RendererControlIntent: AudioPlaybackIntent, LiveActivityIntent {
    static let title: LocalizedStringResource = "Control the speaker kōan is playing to"
    static let isDiscoverable = false

    /// A `RemoteAction`.
    @Parameter(title: "Action") var action: String

    init() {}

    init(action: RemoteAction) {
        self.action = action.rawValue
    }

    func perform() async throws -> some IntentResult {
        if let action = RemoteAction(rawValue: action) {
            try await RemoteActivityCommands.shared.handlers().renderer(action)
        }
        return .result()
    }
}

/// Where the intents' commands go. The app hands it the engine once it has
/// one; an intent that woke the app before then waits for it.
actor RemoteActivityCommands {
    static let shared = RemoteActivityCommands()

    struct Handlers: Sendable {
        /// A link command for another device.
        var device: @Sendable (_ id: String, _ command: String) async throws -> Void
        /// An action on this phone's own playback, or its renderer's volume.
        var renderer: @Sendable (RemoteAction) async throws -> Void
    }

    private var set: Handlers?
    private var waiting: [CheckedContinuation<Handlers, Never>] = []

    func set(_ handlers: Handlers) {
        set = handlers
        for w in waiting { w.resume(returning: handlers) }
        waiting = []
    }

    func handlers() async -> Handlers {
        if let set { return set }
        return await withCheckedContinuation { waiting.append($0) }
    }
}
