import Foundation
import KoanFFI
import Observation

/// The settings window's copy of the configuration.
///
/// Read once when the window opens and written when a field is committed, not
/// on every keystroke — `config.toml` is shared with the CLI and the TUI, and
/// rewriting it while someone types a URL means a half-typed value is briefly
/// the live configuration for anything reading it.
///
/// Reloaded when the window regains focus, so a change made in the TUI shows up
/// rather than being silently overwritten by whatever this window last saw.
@MainActor
@Observable
final class SettingsModel {
    private let engine: KoanEngine
    private let activity: ActivityModel
    private let art: CoverArtCache?

    private(set) var settings: Settings
    private(set) var lastError: String?
    /// What the last thing done here came to. Gone after a few seconds, as
    /// the app's other notices are; an error stays until the next action.
    private(set) var lastResult: String? {
        didSet {
            dismissal?.cancel()
            guard let shown = lastResult else { return }
            dismissal = Task { [weak self] in
                guard (try? await Task.sleep(for: .seconds(6))) != nil else { return }
                if self?.lastResult == shown { self?.lastResult = nil }
            }
        }
    }
    @ObservationIgnored private var dismissal: Task<Void, Never>?

    /// Typed here rather than in `settings`, because it never comes back out of
    /// the engine — the credential store is write-only from this side.
    var password = ""
    /// Whether `password` holds an API key made in the web UI rather than the
    /// account's password: one that can be revoked on its own, and the only
    /// thing worth typing on a device with no keyboard.
    var withApiKey = false
    /// The second factor of an account with two-step sign-in, asked for once
    /// the server has said it wants one (`wantsCode`).
    var code = ""
    var wantsCode = false

    /// This Mac is serving its own library. Its account's password is then
    /// reset from Share this Mac, as its host, rather than changed here.
    var sharesThisMac: Bool {
        false
    }

    /// The account whose server Settings administers: the one signed in to,
    /// or, while this Mac shares its library, the account it shares it under.
    var serverAccount: String? {
        return settings.remoteSignedIn ? settings.remoteUsername : nil
    }

    init(engine: KoanEngine, activity: ActivityModel, art: CoverArtCache?) async {
        self.engine = engine
        self.activity = activity
        self.art = art
        self.settings = await engine.settings()
    }

    func reload() {
        Task { settings = await engine.settings() }
    }

    /// Let `account` on this server control this device, or stop. The list
    /// arrives through the engine's connection slice once the server has it.
    func shareDevice(with account: String, allow: Bool) throws {
        try engine.shareDevice(grantee: account, allow: allow)
    }

    /// Hang up a device connected to this one on the network. Refusing it as
    /// well keeps its address from connecting again.
    func endConnection(_ connection: ConnectedInfo, refuse: Bool) {
        if refuse, let addr = connection.addr, !settings.devicesRefused.contains(addr) {
            edit { $0.devicesRefused.append(addr) }
        }
        if let key = connection.key {
            engine.endConnection(key: key)
        }
    }

    /// Let a disconnected device back in.
    func allowHeld(_ held: HeldInfo) {
        engine.allowHeld(addr: held.addr)
    }

    // MARK: - Play queue on the server

    /// What the server holds, asked before keeping the queue there: that
    /// replaces this device's queue with it.
    func serverQueue() async -> ServerQueue? {
        do {
            return try await engine.serverQueue()
        } catch {
            lastError = Self.describe(error)
            return nil
        }
    }

    func setServerQueue(_ on: Bool) async {
        do {
            try await engine.setServerQueue(on: on)
            lastError = nil
        } catch {
            lastError = Self.describe(error)
        }
        settings = await engine.settings()
    }

    // MARK: - Editing

    /// Mutate a field and write the result. Every control commits through here,
    /// so there is one place that decides when the file is touched.
    func edit(_ change: (inout Settings) -> Void) {
        var next = settings
        change(&next)
        settings = next
        commit()
    }

    private func commit() {
        Task {
            do {
                try await engine.updateSettings(s: settings)
                lastError = nil
            } catch {
                lastError = Self.describe(error)
            }
        }
    }

    // MARK: - Folders

    /// Add folders to scan, ignoring any already listed.
    func addFolders(_ paths: [String]) {
        edit { s in
            for path in paths where !s.libraryFolders.contains(where: { $0.path == path }) {
                // Count comes back from the engine on the next read; the scan
                // this kicks off is what fills it in.
                s.libraryFolders.append(LibraryFolder(path: path, tracks: 0))
            }
        }
        scan()
    }

    /// Stop scanning a folder, and optionally forget what it put in the library.
    ///
    /// Keeping the rows leaves records on screen whose files koan will never
    /// look at again; forgetting them is what makes "remove every folder and
    /// sign out" end at an empty library, which is what people expect of it.
    func removeFolder(_ path: String, forgetTracks: Bool) {
        edit { $0.libraryFolders.removeAll { $0.path == path } }
        guard forgetTracks else { return }
        let engine = self.engine
        Task {
            let result = await activity.run(
                "Forgetting \(URL(fileURLWithPath: path).lastPathComponent)",
                uses: [.localTracks]
            ) {
                try await engine.forgetFolder(path: path)
            }
            switch result {
            case .success(let n): lastResult = "Forgot \(n.formatted(.number)) tracks"
            case .failure(let e): lastError = Self.describe(e)
            }
            reload()
        }
    }

    // MARK: - Actions

    func scan(force: Bool = false) {
        let engine = self.engine
        Task {
            let result = await activity.runReporting(
                force ? "Rescanning every file" : "Scanning library",
                uses: .localLibrary
            ) { progress in
                try await engine.scanReporting(force: force, reporter: progress)
            }
            switch result {
            case .success(let s):
                lastResult = "\(s.added) added · \(s.updated) updated · \(s.removed) removed"
            case .failure(let e):
                lastError = Self.describe(e)
            }
            reload()
        }
    }

    func signIn(url: String, username: String) {
        let engine = self.engine
        let password = self.password
        let withKey = self.withApiKey
        let typedCode = wantsCode && !self.code.isEmpty ? self.code : nil
        self.code = ""
        Task {
            let result = await activity.run("Signing in") {
                if withKey {
                    try await engine.signInRemoteWithKey(url: url, username: username, apiKey: password)
                } else {
                    try await engine.signInRemote(url: url, username: username, password: password, code: typedCode)
                }
            }
            switch result {
            case .success:
                self.password = ""
                wantsCode = false
                lastError = nil
                lastResult = "Signed in to \(url)"
            case .failure(let e):
                if case KoanError.NeedsSecondFactor = e { wantsCode = true }
                lastError = Self.describe(e)
                reload()
                return
            }
            reload()
            let synced = await activity.run(
                "Loading the library", uses: [.remoteTracks], followsSync: true
            ) {
                try await engine.loadRemoteLibrary()
            }
            if case .failure(let e) = synced {
                lastError = "Signed in, but the library did not load: \(Self.describe(e))"
            }
            reload()
        }
    }

    /// Signs out and forgets everything held for the server: its library, the
    /// account's favourites, history and playlists, and the downloads, which
    /// the next sign-in pulls again. Local files stay.
    func signOut() {
        let engine = self.engine
        Task {
            // Local rows too: it takes the server off the ones that were on
            // both, so a scan writing them would be writing the same rows.
            let result = await activity.run(
                "Signing out",
                uses: [.remoteTracks, .localTracks]
            ) {
                try await engine.signOutRemote()
            }
            switch result {
            case .success:
                lastResult = "Signed out"
                lastError = nil
                NotificationCenter.default.post(name: .koanSignedOut, object: nil)
            case .failure(let e):
                lastError = Self.describe(e)
            }
            reload()
        }
    }

    func syncNow() {
        let engine = self.engine
        Task {
            let result = await activity.run(
                "Syncing with server",
                uses: [.remoteTracks],
                followsSync: true
            ) {
                try await engine.syncRemote()
            }
            switch result {
            case .success(let s):
                // "0 tracks across 0 albums" reads as a failure, and is what
                // an empty server answers.
                lastResult = s.tracks == 0 && s.favouritesImported == 0
                    ? "Already up to date"
                    : "\(s.tracks.formatted(.number)) tracks across \(s.albums.formatted(.number)) albums"
            case .failure(let e):
                lastError = Self.describe(e)
            }
            reload()
        }
    }

    /// What the cache holds, by kind, against its limit; nil when it cannot
    /// be read.
    func cacheUsage() async -> CacheUsage? {
        try? await engine.cacheUsage()
    }

    /// Remove every download, saved or not: what was saved is unsaved with it.
    func clearCache() {
        clear("Removing all downloads") { try await $0.clearDownloadCache() }
    }

    /// Remove what was cached to play, keeping what was saved.
    func clearUnsaved() {
        clear("Removing cached files") { try await $0.clearUnsavedDownloads() }
    }

    private func clear(_ what: String, _ call: @escaping @Sendable (KoanEngine) async throws -> CacheCleared) {
        let engine = self.engine
        Task {
            let result = await activity.run(what, uses: [.downloads]) {
                try await call(engine)
            }
            switch result {
            case .success(let c):
                lastResult = "Freed \(Format.bytes(Int64(c.bytes))) across \(c.files) files"
            case .failure(let e):
                lastError = Self.describe(e)
            }
            reload()
        }
    }

    func rebuildIndex() {
        let engine = self.engine
        Task {
            let result = await activity.run("Clearing the library index", uses: .wholeLibrary) {
                try await engine.rebuildIndex()
            }
            switch result {
            case .success(let s):
                // Artwork is cached by album, track and artist id, and the
                // rebuilt library hands those ids out again from 1.
                art?.purge()
                lastResult = "Removed \(s.tracks) tracks — scan or sync to rebuild"
            case .failure(let e):
                lastError = Self.describe(e)
            }
            reload()
        }
    }

    /// Change the signed-in account's password. This device stays signed in;
    /// the account's others have to sign in again.
    func changePassword(current: String, new: String) async -> Bool {
        do {
            try await engine.changeOwnPassword(current: current, password: new)
            lastError = nil
            lastResult = "Password changed. Your other devices will have to sign in again."
            return true
        } catch {
            lastError = Self.describe(error)
            return false
        }
    }

    /// Engine errors carry a message worth reading; Swift's default rendering
    /// of them does not.
    func report(_ message: String) {
        lastError = message
    }

    /// What something done outside this model came to, shown where this
    /// model's own results are.
    func done(_ message: String) {
        lastError = nil
        lastResult = message
    }

    static func describe(_ error: Error) -> String {
        switch error {
        case let KoanError.BadArgument(message): message
        case let KoanError.Database(message): message
        case let KoanError.NotFound(message): message
        case let KoanError.Audio(message): message
        case let KoanError.Player(message): message
        case let KoanError.Remote(message): message
        case let KoanError.Refused(message): message
        case let KoanError.NeedsSecondFactor(message): message
        default: error.localizedDescription
        }
    }
}

extension Notification.Name {
    /// Posted once a sign-out has gone through: what a television, whose
    /// signed-out state is a page of its own, waits on to show it.
    static let koanSignedOut = Notification.Name("koanSignedOut")
    /// Posted once a sign-in from outside Settings has gone through, an invite
    /// opened by a link or a code: Settings shows the account it now holds.
    static let koanSignedIn = Notification.Name("koanSignedIn")
}
