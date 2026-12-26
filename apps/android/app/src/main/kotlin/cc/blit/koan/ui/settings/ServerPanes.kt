package cc.blit.koan.ui.settings

import android.text.format.DateUtils
import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material3.AlertDialog
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import cc.blit.koan.ffi.ConnectionInfo
import cc.blit.koan.ffi.SyncPhase
import cc.blit.koan.ffi.SyncProgress
import cc.blit.koan.ffi.sizeInBytes
import cc.blit.koan.ui.downloads.UsageBar
import cc.blit.koan.ui.downloads.cacheUsage
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.playlists.ConfirmDialog
import cc.blit.koan.ui.theme.KoanButton
import cc.blit.koan.ui.theme.KoanButtonKind
import cc.blit.koan.ui.theme.KoanField
import cc.blit.koan.ui.theme.KoanFormRow
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanSlider
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType
import java.util.Locale
import kotlin.math.roundToInt

/** The server signed in to, syncing it, signing out, and what it offers. */
@Composable
fun ServerPane(model: SettingsModel) {
    val app = koanApp()
    val account = accountModel()
    val state by model.state.collectAsStateWithLifecycle()
    val connection by app.mirror.connection.collectAsStateWithLifecycle()
    val tasks by app.mirror.tasks.collectAsStateWithLifecycle()
    val progress by app.mirror.sync.collectAsStateWithLifecycle()
    var signingOut by remember { mutableStateOf(false) }
    val s = state.settings ?: return SettingsPage(Pane.Server.title, state) {}

    SettingsPage(Pane.Server.title, state) {
        if (!s.remoteSignedIn) {
            line("Not signed in.", KoanTone.Muted)
            return@SettingsPage
        }
        header("Signed in")
        item {
            // The address is what another device or app asks for.
            ValueRow("Server", s.remoteUrl) { CopyButton("Server", s.remoteUrl) }
        }
        item { ValueRow("User", s.remoteUsername) }
        item { ValueRow("Tracks", "%,d".format(s.remoteTracks.toLong())) }
        item { ValueRow("Last synced", s.remoteLastSync?.let(::ago) ?: "Never") }
        progress?.let { p -> item { ValueRow("Syncing", describe(p)) } }
        if (connection?.signInRefused == true) {
            line("Your server refused kōan's sign-in. Sign out and sign in again.", KoanTone.Bad)
        }
        item {
            ButtonRow {
                // Only syncs wait on each other. Signing out is a config write,
                // and greying it out while a sync runs strands you on a server
                // you are trying to leave.
                KoanButton(
                    "Sync",
                    model::syncNow,
                    kind = KoanButtonKind.Bordered,
                    enabled = SettingsModel.REMOTE !in state.running && !tasks.syncing,
                )
                KoanButton("Sign out", { signingOut = true }, kind = KoanButtonKind.Bordered, destructive = true)
            }
        }

        // Offline is from a server, so it lives with the server.
        item { SwitchRow("Work offline", connection?.offlineManual == true, onChange = model::setOffline) }
        footer(
            "Shows only what is on this phone. It turns on by itself when your server cannot be reached, and off " +
                "again when it can.",
        )

        header("Automatic sync")
        item { SwitchRow("Keep the library in sync", s.autoSync) { on -> model.edit { it.copy(autoSync = on) } } }
        if (s.autoSync) {
            item {
                ChoiceRow(
                    "Every",
                    s.autoSyncIntervalMins,
                    listOf(
                        "Startup only" to 0uL,
                        "15 minutes" to 15uL,
                        "Hour" to 60uL,
                        "6 hours" to 360uL,
                        "Day" to 1440uL,
                    ),
                ) { mins -> model.edit { it.copy(autoSyncIntervalMins = mins) } }
            }
        }
        footer("Each sync asks the server only for what changed since the last.")

        header("Covers")
        item {
            SwitchRow("Fetch every record's cover ahead", s.preloadCovers) { on ->
                model.edit { it.copy(preloadCovers = on) }
            }
        }
        footer(
            "Covers are fetched in the background, after what is on screen, so browsing never waits for one. They " +
                "are kept with the downloads and count against the same limit. Turning this off removes nothing " +
                "already fetched.",
        )

        serverOffers(connection)
    }

    if (signingOut) {
        AlertDialog(
            onDismissRequest = { signingOut = false },
            title = { KoanText("Sign out of ${host(s.remoteUrl)}?", role = KoanType.TitleSmall) },
            text = {
                KoanText("Its tracks, favourites, history, playlists and downloads are removed from this device. Signing in again brings them back.")
            },
            confirmButton = {
                Column(horizontalAlignment = Alignment.End) {
                    KoanButton("Sign out", {
                        signingOut = false
                        model.signOut(then = account::signedOut)
                    }, destructive = true)
                    KoanButton("Cancel", { signingOut = false })
                }
            },
        )
    }
}

/** What the server said it is when koan signed in, and what that turns on. */
private fun LazyListScope.serverOffers(c: ConnectionInfo?) {
    header("What the server offers")
    if (c == null || (c.serverKind == null && !c.openSubsonic)) {
        line("Not reached yet", KoanTone.Muted)
    } else {
        val name = when (val kind = c.serverKind) {
            "koan" -> "kōan"
            null -> "Subsonic"
            else -> kind.replaceFirstChar { it.uppercase() }
        }
        item { ValueRow("Server", listOfNotNull(name, c.serverVersion).joinToString(" ")) }
        item { ValueRow("OpenSubsonic", if (c.openSubsonic) "Yes" else "No") }
        item {
            ValueRow(
                "Your devices",
                when {
                    !c.devices -> "Not offered"
                    c.linked -> "Connected"
                    else -> "Offered, not connected"
                },
            )
        }
        c.extensions.forEach { e ->
            item("extension-${e.name}") {
                Row(inset.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                    KoanText(e.name, role = KoanType.Meta)
                    KoanText(e.versions.joinToString(", ") { "v$it" }, role = KoanType.Meta, tone = KoanTone.Muted)
                }
            }
        }
    }
    footer(
        "Asked when kōan signs in and whenever its link to the server reconnects. Features beyond Subsonic are used " +
            "only where the server lists them.",
    )
}

/** The whole queue, as the core has it. */
private const val AHEAD_ALL = UInt.MAX_VALUE

/** What none set means. */
private const val AHEAD_DEFAULT = 250u

/** The slider's stops, with a number set elsewhere among them. */
fun aheadStops(set: UInt?): List<UInt> =
    (listOf(0u, 1u, 2u, 3u, 5u, 10u, 25u, 50u, 100u, AHEAD_DEFAULT, AHEAD_ALL) + listOfNotNull(set)).distinct().sorted()

fun aheadLabel(n: UInt) = when (n) {
    0u -> "Playing track only"
    1u -> "1 track"
    AHEAD_ALL -> "Whole queue"
    else -> "$n tracks"
}

/** How far ahead of the playing track to download: a slider over the stops, written when let go. */
@Composable
private fun AheadRow(set: UInt?, onChange: (UInt) -> Unit) {
    val stops = remember(set) { aheadStops(set) }
    val at = stops.indexOf(set ?: AHEAD_DEFAULT)
    var dragging by remember(set) { mutableStateOf<Int?>(null) }
    val label = aheadLabel(stops[dragging ?: at])
    Column(inset.padding(vertical = KoanSpace.s)) {
        KoanText("Download ahead: $label", appText = true)
        KoanSlider(
            value = (dragging ?: at).toFloat(),
            onValueChange = { dragging = it.roundToInt().coerceIn(stops.indices) },
            onValueChangeFinished = { dragging?.let { if (it == at) dragging = null else onChange(stops[it]) } },
            modifier = Modifier.fillMaxWidth().semantics {
                contentDescription = "Download ahead"
                stateDescription = label
            },
            range = 0f..stops.lastIndex.toFloat(),
            steps = stops.size - 2,
        )
    }
}

/** Downloads kept on this phone, and how many run at once. */
@Composable
fun DownloadsPane(model: SettingsModel) {
    val app = koanApp()
    val context = LocalContext.current
    val state by model.state.collectAsStateWithLifecycle()
    val cacheBytes by app.mirror.cacheBytes.collectAsStateWithLifecycle()
    // The limit as typed, committed whole: "5" on the way to "50" is not a
    // limit anyone set.
    var draft by rememberSaveable { mutableStateOf<String?>(null) }
    // "Up to a limit" chosen and no limit typed yet: nothing is written, and
    // nothing deleted, until there is a number.
    var choosingLimit by rememberSaveable { mutableStateOf(false) }
    // A change to the cache that deletes files, waiting to be confirmed.
    var pendingLimit by rememberSaveable { mutableStateOf<String?>(null) }
    var removing by rememberSaveable { mutableStateOf<Removing?>(null) }
    val usage = cacheUsage()
    val s = state.settings ?: return SettingsPage(Pane.Downloads.title, state) {}
    // Read as the core reads it: none set is no limit, a limit of nothing no cache.
    val limitBytes = s.cacheLimit.takeIf { it.isNotBlank() }?.let { sizeInBytes(it) }
    val saved = when {
        s.cacheLimit.isBlank() -> Keeping.Unlimited
        limitBytes == 0uL -> Keeping.Off
        else -> Keeping.Limited
    }
    // A limit being typed counts as one.
    val keeping = if (choosingLimit) Keeping.Limited else saved
    val setLimit = { limit: String ->
        choosingLimit = false
        pendingLimit = null
        if (limit != s.cacheLimit) model.edit { it.copy(cacheLimit = limit) }
    }
    val limitGb = limitBytes?.takeIf { it > 0uL }?.let { gigabytes(it.toDouble() / GIB) }.orEmpty()
    val commit = {
        draft?.trim()?.replace(',', '.')?.takeIf { it.isNotEmpty() }?.let { typed ->
            val gb = typed.toDoubleOrNull()
            // Two places, as the limit is written: less would round to no cache.
            if (gb == null || !gb.isFinite() || gb < 0.01) {
                model.report("A limit is a number of gigabytes, such as 50.")
            } else {
                val limit = gigabytes(gb) + "GB"
                // Asked only when the limit comes down past what is stored.
                val bytes = (sizeInBytes(limit) ?: 0uL).toLong()
                val current = limitBytes?.takeIf { saved != Keeping.Unlimited }?.toLong()
                if (bytes < cacheBytes && (current == null || bytes < current)) {
                    pendingLimit = limit
                } else {
                    setLimit(limit)
                }
            }
        }
        draft = null
    }
    val note = listOfNotNull(
        "Nothing plays gaplessly, and each track waits for its download before it starts."
            .takeIf { s.downloadAhead == 0u },
        when (saved) {
            Keeping.Off -> "Tracks are deleted once played. What you offlined stays."
            Keeping.Limited -> "Past the limit, the tracks played longest ago are deleted first. What you offlined stays."
            Keeping.Unlimited -> null
        },
    ).joinToString(" ")

    SettingsPage(Pane.Downloads.title, state) {
        usage?.let { u ->
            header("On this device")
            item { UsageBar(u, inset.padding(vertical = KoanSpace.s)) }
        }
        header("Downloads")
        item {
            KoanFormRow("Parallel", inset) {
                Row(horizontalArrangement = Arrangement.spacedBy(KoanSpace.m), verticalAlignment = Alignment.CenterVertically) {
                    val n = s.downloadWorkers.toInt()
                    KoanButton(
                        "Fewer",
                        { model.edit { it.copy(downloadWorkers = (n - 1).coerceAtLeast(1).toUInt()) } },
                        kind = KoanButtonKind.Icon,
                        icon = KoanIcons.subtract,
                        enabled = n > 1,
                    )
                    KoanText("$n", role = KoanType.Control)
                    KoanButton(
                        "More",
                        { model.edit { it.copy(downloadWorkers = (n + 1).coerceAtMost(16).toUInt()) } },
                        kind = KoanButtonKind.Icon,
                        icon = KoanIcons.add,
                        enabled = n < 16,
                    )
                }
            }
        }
        item { AheadRow(s.downloadAhead) { n -> model.edit { it.copy(downloadAhead = n) } } }
        item {
            ChoiceRow(
                "Keep downloads",
                keeping,
                listOf("Up to a limit" to Keeping.Limited, "Without limit" to Keeping.Unlimited, "Only what plays next" to Keeping.Off),
            ) { k ->
                draft = null
                // Back from a limit not yet typed, to what is already set.
                choosingLimit = k == Keeping.Limited && saved != Keeping.Limited
                if (k != saved) {
                    when (k) {
                        Keeping.Limited -> {}
                        Keeping.Unlimited -> setLimit("")
                        // Nothing to delete, nothing to ask.
                        Keeping.Off -> if (cacheBytes > 0) pendingLimit = "0" else setLimit("0")
                    }
                }
            }
        }
        if (keeping == Keeping.Limited) {
            item {
                KoanFormRow("Limit in GB", inset) {
                    KoanField(
                        draft ?: limitGb,
                        { draft = it },
                        Modifier.fillMaxWidth().onFocusChanged { if (!it.isFocused) commit() },
                        placeholder = "50",
                        keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Decimal, imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { commit() }),
                    )
                }
            }
        }
        if (note.isNotEmpty()) footer(note)

        header("Remove")
        item {
            ValueRow("Cached files", Formatter.formatShortFileSize(context, (usage?.fetched ?: 0uL).toLong())) {
                KoanButton(
                    "Remove",
                    { removing = Removing.Cached },
                    kind = KoanButtonKind.Bordered,
                    enabled = SettingsModel.DOWNLOADS !in state.running && (usage?.fetched ?: 0uL) > 0uL,
                    destructive = true,
                )
            }
        }
        item {
            ValueRow("Everything", Formatter.formatShortFileSize(context, cacheBytes)) {
                KoanButton(
                    "Remove",
                    { removing = Removing.Everything },
                    kind = KoanButtonKind.Bordered,
                    enabled = SettingsModel.DOWNLOADS !in state.running && cacheBytes > 0,
                    destructive = true,
                )
            }
        }
        footer("Cached files are what played and was kept to play again; what you offlined stays. Everything removes offlined files too, and unofflines them.")

        header("What the marks mean")
        MarkKey.forEach { (icon, words) ->
            item {
                Row(
                    inset.padding(vertical = KoanSpace.xs),
                    horizontalArrangement = Arrangement.spacedBy(KoanSpace.m),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    KoanIcon(icon, null, color = KoanTheme.color(KoanTone.Muted))
                    KoanText(words)
                }
            }
        }
    }

    removing?.let { what ->
        ConfirmDialog(
            if (what == Removing.Cached) "Remove cached files?" else "Remove everything?",
            if (what == Removing.Cached) {
                "Every file cached to play is deleted from this device. What you offlined stays."
            } else {
                "Every downloaded file is deleted from this device, and what you offlined is unofflined. The tracks stay in the library and download again when played."
            },
            "Remove",
            onDismiss = { removing = null },
        ) {
            removing = null
            if (what == Removing.Cached) model.clearUnsaved(context) else model.clearCache(context)
        }
    }

    pendingLimit?.let { limit ->
        ConfirmDialog(
            if (limit == "0") "Keep only what plays next?" else "Lower the limit to $limit?",
            if (limit == "0") {
                "Tracks cached to play that are not in the queue ahead are deleted now. What you offlined stays."
            } else {
                "Cached files over the limit are deleted now, the tracks played longest ago first. What you offlined stays."
            },
            "Delete downloads",
            onDismiss = { pendingLimit = null },
        ) { setLimit(limit) }
    }
}

/** How much of what is downloaded to play the cache keeps. */
private enum class Keeping { Limited, Unlimited, Off }

/** Which of the two removals is waiting to be confirmed. */
private enum class Removing { Cached, Everything }

/** Each mark a track row can show, and what it says. */
private val MarkKey = listOf(
    KoanIcons.cloud to "On your server: it downloads when it plays.",
    KoanIcons.cloudKept to "Cached to play: it goes when the cache needs the room.",
    KoanIcons.savedPending to "Offlined: on its way to this device.",
    KoanIcons.saved to "Offlined, and here: it stays until you unoffline it.",
    KoanIcons.savedAway to "Offlined, not here yet, and the server out of reach.",
    KoanIcons.onDevice to "A file of your own on this device.",
)

private const val GIB = 1024.0 * 1024 * 1024

/** Gigabytes to two places at most, as the limit is shown and written. */
private fun gigabytes(gb: Double) = "%.2f".format(Locale.ROOT, gb).trimEnd('0').trimEnd('.')

internal fun describe(p: SyncProgress): String {
    val what = when (p.phase) {
        SyncPhase.ALBUMS -> "records"
        SyncPhase.TRACKS -> "tracks"
        SyncPhase.ARTISTS -> "artists"
        SyncPhase.FINISHING -> return "Finishing"
    }
    val done = "%,d".format(p.done.toLong())
    return p.total?.let { "$done of ${"%,d".format(it.toLong())} $what" } ?: "$done $what"
}

/** "5 minutes ago", from Unix seconds. */
internal fun ago(seconds: Long, now: Long = System.currentTimeMillis()): String {
    if (now - seconds * 1000 < DateUtils.MINUTE_IN_MILLIS) return "Just now"
    return DateUtils.getRelativeTimeSpanString(seconds * 1000, now, DateUtils.MINUTE_IN_MILLIS).toString()
}
