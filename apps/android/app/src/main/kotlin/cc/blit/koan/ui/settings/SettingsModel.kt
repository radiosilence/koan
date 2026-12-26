package cc.blit.koan.ui.settings

import android.text.format.Formatter
import androidx.lifecycle.ViewModel
import androidx.lifecycle.viewModelScope
import cc.blit.koan.engine.describe
import cc.blit.koan.ffi.ConnectedInfo
import cc.blit.koan.ffi.HeldInfo
import cc.blit.koan.ffi.KoanEngineInterface
import cc.blit.koan.ffi.KoanException
import cc.blit.koan.ffi.Metamuse
import cc.blit.koan.ffi.ScrobblingConnection
import cc.blit.koan.ffi.ServerQueue
import cc.blit.koan.ffi.Settings
import cc.blit.koan.ui.ActivityModel
import cc.blit.koan.ui.Read
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/** The ListenBrainz connection as far as it is known: asked once per page. */
sealed interface Scrobbling {
    data object Checking : Scrobbling

    /** The server could not say, so neither state is shown. */
    data object Unknown : Scrobbling

    data class Known(val connection: ScrobblingConnection?) : Scrobbling
}

data class SettingsState(
    /** `null` until the engine has answered. */
    val settings: Settings? = null,
    /** What the last thing done here came to. Gone after a few seconds. */
    val result: String? = null,
    /** Why the last thing done here failed. Stays until the next action. */
    val error: String? = null,
    /** Things running, by what they hold, so a second sync waits for the first. */
    val running: Set<String> = emptySet(),
    val scrobbling: Scrobbling = Scrobbling.Checking,
    /** Where what is written about the music comes from. */
    val metamuse: Read<Metamuse> = Read.Reading,
    /** What the server holds, while asking before it replaces this device's queue. */
    val replacingQueue: ServerQueue? = null,
)

/**
 * Settings' copy of the configuration, the counterpart of the Apple apps'
 * `SettingsModel.swift`.
 *
 * Read when the page opens and again when the app returns to the front, and
 * written whole through `KoanEngine.updateSettings` as each control changes:
 * the engine routes each key to the file that owns it.
 */
class SettingsModel(
    private val engine: suspend () -> KoanEngineInterface,
    private val activity: ActivityModel,
) : ViewModel() {
    private val _state = MutableStateFlow(SettingsState())
    val state: StateFlow<SettingsState> = _state.asStateFlow()

    private var dismissal: Job? = null

    init {
        reload()
    }

    fun reload() {
        viewModelScope.launch {
            val settings = engine().settings()
            _state.update { it.copy(settings = settings) }
        }
    }

    /** Change a field and write the result. Every control commits through here. */
    fun edit(change: (Settings) -> Settings) {
        val current = _state.value.settings ?: return
        val next = change(current)
        _state.update { it.copy(settings = next) }
        viewModelScope.launch {
            try {
                engine().updateSettings(next)
                _state.update { it.copy(error = null) }
            } catch (e: KoanException) {
                failed(e)
            }
        }
    }

    /** Say why something typed was not taken. */
    fun report(message: String) = _state.update { it.copy(error = message, result = null) }

    // -- Server ----------------------------------------------------------

    fun syncNow() = run(holds = REMOTE) {
        val s = activity.run(ActivityModel.SYNCING, followsSync = true) { syncRemote() }
        // "0 tracks across 0 albums" reads as a failure, and is what an
        // unchanged library answers.
        if (s.tracks == 0u && s.favouritesImported == 0u) {
            "Already up to date"
        } else {
            "${s.tracks.toLong().formatted()} tracks across ${s.albums.toLong().formatted()} albums"
        }
    }

    /** Signs out and forgets everything held for the server; the next sign-in pulls it again. */
    fun signOut(then: () -> Unit) {
        viewModelScope.launch {
            try {
                activity.run("Signing out") { engine().signOutRemote() }
            } catch (e: KoanException) {
                failed(e)
                reload()
                return@launch
            }
            then()
        }
    }

    /** Delete every download, saved or not: what was saved is unsaved with it. */
    fun clearCache(context: android.content.Context) = run(holds = DOWNLOADS) {
        val c = activity.run("Removing all downloads") { clearDownloadCache() }
        "Freed ${Formatter.formatShortFileSize(context, c.bytes.toLong())} across ${c.files} files"
    }

    /** Delete what was cached to play, keeping what was saved. */
    fun clearUnsaved(context: android.content.Context) = run(holds = DOWNLOADS) {
        val c = activity.run("Removing cached files") { clearUnsavedDownloads() }
        "Freed ${Formatter.formatShortFileSize(context, c.bytes.toLong())} across ${c.files} files"
    }

    fun setOffline(on: Boolean) {
        viewModelScope.launch { engine().setOffline(on) }
    }

    /** Change the signed-in account's password. This device stays signed in. */
    fun changePassword(current: String, new: String, then: (Boolean) -> Unit) {
        viewModelScope.launch {
            try {
                engine().changeOwnPassword(current, new)
                done("Password changed. Your other devices will have to sign in again.")
                then(true)
            } catch (e: KoanException) {
                failed(e)
                then(false)
            }
        }
    }

    /** Keep this device's queue on the server: asked first when the server already holds one. */
    fun setServerQueue(on: Boolean) {
        viewModelScope.launch {
            val engine = engine()
            try {
                if (on) {
                    val saved = engine.serverQueue()
                    if (saved.savedTracks > 0u) {
                        _state.update { it.copy(replacingQueue = saved) }
                        return@launch
                    }
                }
                engine.setServerQueue(on)
                _state.update { it.copy(error = null) }
            } catch (e: KoanException) {
                failed(e)
            }
            reload()
        }
    }

    fun confirmServerQueue(replace: Boolean) {
        _state.update { it.copy(replacingQueue = null) }
        if (!replace) return
        viewModelScope.launch {
            try {
                engine().setServerQueue(true)
            } catch (e: KoanException) {
                failed(e)
            }
            reload()
        }
    }

    // -- Devices ---------------------------------------------------------

    /** Let `account` on this server control this device, or stop. */
    fun shareDevice(account: String, allow: Boolean) {
        viewModelScope.launch {
            try {
                engine().shareDevice(account.trim(), allow)
            } catch (e: KoanException) {
                failed(e)
            }
        }
    }

    /** Hang up a device connected on the network; refusing it keeps its address out too. */
    fun endConnection(connection: ConnectedInfo, refuse: Boolean) {
        val addr = connection.addr
        if (refuse && addr != null) {
            edit { s -> if (addr in s.devicesRefused) s else s.copy(devicesRefused = s.devicesRefused + addr) }
        }
        connection.key?.let { key -> viewModelScope.launch { engine().endConnection(key) } }
    }

    fun allowHeld(held: HeldInfo) {
        viewModelScope.launch { engine().allowHeld(held.addr) }
    }

    // -- Scrobbling ------------------------------------------------------

    fun loadScrobbling() {
        viewModelScope.launch {
            try {
                val c = engine().scrobblingStatus()
                _state.update { it.copy(scrobbling = Scrobbling.Known(c)) }
            } catch (e: KoanException) {
                _state.update { it.copy(scrobbling = Scrobbling.Unknown) }
                failed(e)
            }
        }
    }

    fun connectScrobbling(token: String, then: () -> Unit) = run(holds = SCROBBLING) {
        val c = connectScrobbling(token.trim())
        _state.update { it.copy(scrobbling = Scrobbling.Known(c)) }
        then()
        null
    }

    fun disconnectScrobbling() = run(holds = SCROBBLING) {
        disconnectScrobbling()
        _state.update { it.copy(scrobbling = Scrobbling.Known(null)) }
        null
    }

    // -- Metamuse --------------------------------------------------------

    fun loadMetamuse() {
        viewModelScope.launch {
            try {
                val held = engine().metamuse()
                _state.update { it.copy(metamuse = Read.Done(held)) }
            } catch (e: KoanException) {
                _state.update { it.copy(metamuse = Read.Failed(e.describe())) }
                failed(e)
            }
        }
    }

    /** Look artists and records up at the metamuse at `url`; an empty one stops. `then` runs once it is set. */
    fun setMetamuse(url: String, key: String, then: () -> Unit) = run(holds = METAMUSE) {
        setMetamuse(url, key)
        val held = metamuse()
        _state.update { it.copy(metamuse = Read.Done(held)) }
        then()
        null
    }

    // -- Running ---------------------------------------------------------

    fun isRunning(holds: String) = holds in _state.value.running

    /** Run `block` unless something holding the same thing is; say what it came to. */
    private fun run(holds: String, block: suspend KoanEngineInterface.() -> String?) {
        if (holds in _state.value.running) return
        _state.update { it.copy(running = it.running + holds, error = null) }
        viewModelScope.launch {
            try {
                engine().block()?.let(::done)
            } catch (e: KoanException) {
                failed(e)
            } finally {
                _state.update { it.copy(running = it.running - holds) }
                reload()
            }
        }
    }

    private fun done(result: String) {
        _state.update { it.copy(result = result, error = null) }
        dismissal?.cancel()
        dismissal = viewModelScope.launch {
            delay(6_000)
            _state.update { if (it.result == result) it.copy(result = null) else it }
        }
    }

    private fun failed(e: KoanException) = _state.update { it.copy(error = e.describe(), result = null) }

    companion object {
        const val REMOTE = "remote"
        const val DOWNLOADS = "downloads"
        const val SCROBBLING = "scrobbling"
        const val METAMUSE = "metamuse"
    }
}

private fun Long.formatted() = "%,d".format(this)
