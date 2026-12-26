package cc.blit.koan.ui.downloads

import android.text.format.Formatter
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import cc.blit.koan.art.Art
import cc.blit.koan.engine.attempt
import cc.blit.koan.ffi.OwedDownloads
import cc.blit.koan.ffi.Transfer
import cc.blit.koan.ffi.TransferState
import cc.blit.koan.ffi.WaitingDownload
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.library.AlbumRoute
import cc.blit.koan.ui.library.Named
import cc.blit.koan.ui.library.PageBar
import cc.blit.koan.ui.library.Shelf
import cc.blit.koan.ui.library.ShelfRoute
import cc.blit.koan.ui.library.Sleeve
import cc.blit.koan.ui.library.albumName
import cc.blit.koan.ui.library.artistCredit
import cc.blit.koan.ui.library.count
import cc.blit.koan.ui.navigation.LocalNavigator
import cc.blit.koan.ui.navigation.nonce
import cc.blit.koan.ui.playlists.CollectionRow
import cc.blit.koan.ui.playlists.ConfirmDialog
import cc.blit.koan.ui.playlists.KoanBar
import cc.blit.koan.ui.theme.KoanButton
import cc.blit.koan.ui.theme.KoanButtonKind
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMenu
import cc.blit.koan.ui.theme.KoanMenuItem
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType
import cc.blit.koan.ui.theme.KoanUnavailable
import cc.blit.koan.ui.theme.LocalKoanTokens
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.serialization.Serializable

/** What is arriving from the server, and what just did. */
@Serializable
data class DownloadsRoute(val nonce: String = nonce()) : NavKey

fun EntryProviderScope<NavKey>.downloadsEntries() {
    entry<DownloadsRoute> { DownloadsPage() }
}

/** The waiting downloads listed, at most: the rest are counted. */
private const val WAITING_SHOWN = 200u

/** A line of the page: a transfer, or a track waiting its turn with its size as estimated. */
data class DownloadLine(val transfer: Transfer, val waiting: Boolean = false, val estimate: ULong? = null)

private val TransferState.settled get() = this == TransferState.DONE || this == TransferState.FAILED

/**
 * In the order things happen: what is arriving, what waits its turn, then what
 * finished or failed. A waiting track a transfer has taken since it was read is
 * the transfer's line alone.
 */
fun downloadLines(transfers: List<Transfer>, waiting: List<WaitingDownload>): List<DownloadLine> {
    val taken = transfers.map { it.trackId }.toSet()
    val (settled, running) = transfers.partition { it.state.settled }
    return running.map { DownloadLine(it) } +
        waiting.filter { it.transfer.trackId !in taken }.map { DownloadLine(it.transfer, waiting = true, it.estimatedBytes) } +
        settled.map { DownloadLine(it) }
}

/** How long `left` bytes take at `rate` a second, roughly: "40 s", "12 min", "1 h 20 min". `null` while nothing arrives. */
fun eta(left: ULong, rate: ULong): String? {
    if (rate == 0uL) return null
    val secs = (left + rate - 1uL) / rate
    val minutes = secs % 3600uL / 60uL
    return when {
        secs < 60uL -> "$secs s"
        secs < 3600uL -> "${(secs + 59uL) / 60uL} min"
        minutes == 0uL -> "${secs / 3600uL} h"
        else -> "${secs / 3600uL} h $minutes min"
    }
}

/**
 * What is arriving from the server, what waits its turn, and what just
 * finished or failed, with the cache they fill against its limit. The first
 * place to look when something is not playing: a transfer that has stopped
 * moving says so, and a failure keeps its reason. Controlling another device,
 * its transfers alone: the cache and the queue read here are this one's.
 */
@Composable
private fun DownloadsPage() {
    val app = koanApp()
    val transfers by app.mirror.transfers.collectAsStateWithLifecycle()
    val devices by app.mirror.devices.collectAsStateWithLifecycle()
    val queue by app.mirror.queue.collectAsStateWithLifecycle()
    val now by app.mirror.nowPlaying.collectAsStateWithLifecycle()
    val connection by app.mirror.connection.collectAsStateWithLifecycle()
    val scope = rememberCoroutineScope()
    val controlled = devices.target != null
    var asked by remember { mutableIntStateOf(0) }
    // Cancelled from the waiting list: hidden until a read leaves them out,
    // since one taken straight after can still come before the cancel is done.
    var cancelled by remember { mutableStateOf(emptySet<Long>()) }
    var clearing by remember { mutableStateOf(false) }
    var clearingFinished by remember { mutableStateOf(false) }
    var cancelling by remember { mutableStateOf<DownloadLine?>(null) }
    var uncaching by remember { mutableStateOf<CachedCopies?>(null) }
    // Read again as the transfers move, the queue is edited or another track
    // plays, any of which reorders what waits.
    val read by produceState<OwedDownloads?>(null, transfers, controlled, queue.version, now?.entry?.queueItemId, asked) {
        val next = if (controlled) null else attempt { app.mirror.engine().owedDownloads(WAITING_SHOWN) }.getOrNull() ?: value
        if (next != null && next !== value) cancelled = cancelled intersect next.waiting.map { it.transfer.trackId }.toSet()
        value = next
    }
    val owed = read.takeIf { !controlled }
    val lines = remember(transfers, owed, cancelled) {
        downloadLines(transfers, owed?.waiting.orEmpty().filter { it.transfer.trackId !in cancelled })
    }
    val settled = transfers.count { it.state.settled }
    val outOfReach = !controlled && connection?.outOfReach == true

    Column {
        PageBar("Downloads") {
            if (settled > 0 && !controlled) KoanButton("Clear Finished", { clearingFinished = true }, kind = KoanButtonKind.Text)
        }
        LazyColumn {
            item(key = "coming") {
                Coming(transfers, owed, outOfReach, Modifier.padding(horizontal = LocalKoanTokens.current.gutter, vertical = KoanSpace.s))
            }
            if (!controlled) item(key = "cache") { CacheUsage(onRemoveAll = { clearing = true }) }
            if (lines.isEmpty()) {
                item(key = "empty") {
                    KoanUnavailable(
                        "Nothing downloading",
                        KoanIcons.downloads,
                        "Tracks fetched from your server appear here while they arrive.",
                        Modifier.height(240.dp),
                    )
                }
            }
            items(lines, key = { it.transfer.trackId }) { line ->
                TransferRow(
                    line,
                    controlled,
                    outOfReach,
                    onCancel = { cancelling = line },
                    onRemove = { uncaching = CachedCopies(line.transfer.title, single = true) { listOf(line.transfer.trackId) } },
                    Modifier.animateItem(),
                )
            }
        }
    }

    if (clearing) {
        ConfirmDialog(
            "Remove Cached Files?",
            "Every file cached to play is deleted from this device. What you offlined stays. The tracks stay in the library and download again when played.",
            "Remove",
            onDismiss = { clearing = false },
        ) { app.mirror.launch { clearUnsavedDownloads() } }
    }
    if (clearingFinished) {
        ConfirmDialog(
            "Clear finished?",
            "${count(settled.toLong(), "finished or failed download")} ${if (settled == 1) "leaves" else "leave"} this list. " +
                "Downloaded files stay on this device; downloads running carry on.",
            "Clear",
            onDismiss = { clearingFinished = false },
            destructive = false,
        ) { app.mirror.launch { clearSettledDownloads() } }
    }
    uncaching?.let { RemoveCachedDialog(it) { uncaching = null } }
    cancelling?.let { line ->
        ConfirmDialog(
            "Cancel download?",
            "“${line.transfer.title}” stops downloading. " + if (line.waiting) {
                "It leaves this list; asking for it again downloads it."
            } else {
                "It stays here as cancelled, and the queue skips it, until it is retried."
            },
            "Cancel download",
            onDismiss = { cancelling = null },
            destructive = false,
            dismiss = "Keep",
        ) {
            scope.launch {
                val id = line.transfer.trackId
                if (attempt { app.mirror.engine().cancelDownloads(listOf(id)) }.isFailure) return@launch
                if (line.waiting) cancelled = cancelled + id
                // No transfer settles to say a waiting one has gone.
                asked += 1
            }
        }
    }
}

/** What is still to come: how many are queued, their bytes and how long they take, and whether the cache keeps them all. */
@Composable
private fun Coming(transfers: List<Transfer>, owed: OwedDownloads?, outOfReach: Boolean, modifier: Modifier) {
    val app = koanApp()
    val context = LocalContext.current
    val figures by app.mirror.figures.collectAsStateWithLifecycle()
    val usage = cacheUsage()
    val size = { bytes: ULong -> Formatter.formatShortFileSize(context, bytes.toLong()) }
    val unsettled = transfers.filter { !it.state.settled }
    val running = unsettled.filter { it.state == TransferState.RUNNING }.map { it.trackId }.toSet()
    val moving = figures.filter { it.trackId in running }
    val bytes = (owed?.waitingBytes ?: 0uL) + moving.sumOf { it.totalBytes - minOf(it.bytesWritten, it.totalBytes) }
    val rate = moving.sumOf { it.bytesPerSecond }
    val queued = (owed?.waitingCount?.toInt() ?: 0) + unsettled.size
    if (queued == 0) return
    val limit = usage?.limit?.takeIf { it > 0uL }
    val used = usage?.let { it.pinned + it.fetched + it.artwork } ?: 0uL
    Column(modifier, verticalArrangement = Arrangement.spacedBy(KoanSpace.xs)) {
        KoanText(if (outOfReach) "$queued queued, waiting for your server" else "$queued queued", role = KoanType.Control, tone = KoanTone.Muted)
        if (bytes > 0uL) KoanText("~${size(bytes)} to come", role = KoanType.Control, tone = KoanTone.Muted)
        eta(bytes, rate)?.takeIf { bytes > 0uL }?.let { KoanText("$it left at ${size(rate)}/s", role = KoanType.Control, tone = KoanTone.Muted) }
        if (owed != null && limit != null && used + bytes > limit) {
            KoanText("More than the cache keeps", role = KoanType.Control, tone = KoanTone.Bad, appText = true)
        }
    }
}

/** What the cache holds, by kind and against the limit, and the ways to what is saved and what is here. */
@Composable
private fun CacheUsage(onRemoveAll: () -> Unit) {
    val nav = LocalNavigator.current
    val usage = cacheUsage()

    Column(
        Modifier.padding(horizontal = LocalKoanTokens.current.gutter, vertical = KoanSpace.s),
        verticalArrangement = Arrangement.spacedBy(KoanSpace.s),
    ) {
        usage?.let { UsageBar(it) }
        KoanButton(
            "Remove Cached Files",
            onRemoveAll,
            kind = KoanButtonKind.Compact,
            enabled = (usage?.fetched ?: 0uL) > 0uL,
            destructive = true,
        )
    }
    CollectionRow(
        "Offlined",
        "What you keep on this device",
        appText = true,
        onClick = { nav.push(ShelfRoute(Shelf.Saved)) },
        leading = { KoanIcon(KoanIcons.saved, null) },
        trailing = { KoanIcon(KoanIcons.disclosure, null, color = KoanTheme.color(KoanTone.Muted)) },
    )
    CollectionRow(
        "Downloaded",
        "What plays here without your server",
        appText = true,
        onClick = { nav.push(ShelfRoute(Shelf.Downloaded)) },
        leading = { KoanIcon(KoanIcons.onDevice, null) },
        trailing = { KoanIcon(KoanIcons.disclosure, null, color = KoanTheme.color(KoanTone.Muted)) },
    )
}

@Composable
private fun TransferRow(
    line: DownloadLine,
    controlled: Boolean,
    outOfReach: Boolean,
    onCancel: () -> Unit,
    onRemove: () -> Unit,
    modifier: Modifier,
) {
    val transfer = line.transfer
    val app = koanApp()
    val context = LocalContext.current
    val nav = LocalNavigator.current
    val running = !transfer.state.settled
    // Only this transfer's figure, so a row redraws at its own rate and a settled one not at all.
    val figure by remember(transfer.trackId, running) {
        app.mirror.figures.map { all -> if (running) all.firstOrNull { it.trackId == transfer.trackId } else null }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(null)
    var menu by remember { mutableStateOf(false) }
    val size = { bytes: ULong -> Formatter.formatShortFileSize(context, bytes.toLong()) }

    val names = when (transfer.state) {
        TransferState.FAILED -> listOf(Named(transfer.failureReason ?: "Couldn't be fetched"))
        else -> buildList {
            add(artistCredit(transfer.artistCredit))
            add(albumName(transfer.album, transfer.albumId, transfer.trackId))
            when (transfer.state) {
                TransferState.QUEUED -> {
                    add(Named(if (outOfReach) "waiting for your server" else "waiting"))
                    line.estimate?.let { add(Named("~${size(it)}")) }
                }
                TransferState.DONE -> add(Named("downloaded"))
                else -> {
                    val f = figure
                    // A rate of nothing is a stall, and saying so is the point of the row.
                    add(Named(if (f != null && f.bytesPerSecond > 0u) "${size(f.bytesPerSecond)}/s" else "stalled"))
                    if (f != null && f.totalBytes > 0u) add(Named("${size(f.bytesWritten)} of ${size(f.totalBytes)}"))
                }
            }
        }
    }
    // Whole once it has landed, whatever the last figure said; empty while the length is unknown.
    val fraction = if (transfer.state == TransferState.DONE) 1f else figure?.progress?.toFloat() ?: 0f

    Box(modifier) {
        CollectionRow(
            transfer.title,
            null,
            names = names,
            detailTone = if (transfer.state == TransferState.FAILED) KoanTone.Bad else KoanTone.Muted,
            onClick = transfer.albumId?.let { id -> { nav.push(AlbumRoute(id)) } },
            onLongClick = { menu = true },
            leading = { Sleeve(transfer.albumId?.let { Art.album(it) } ?: Art.track(transfer.trackId)) },
            below = if (line.waiting) null else ({ KoanBar(fraction, Modifier.padding(top = KoanSpace.xs)) }),
            trailing = {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    KoanText(
                        when (transfer.state) {
                            TransferState.DONE -> "done"
                            TransferState.FAILED -> "failed"
                            TransferState.QUEUED -> ""
                            TransferState.RUNNING -> figure?.progress?.let { "${(it * 100).toInt()}%" }.orEmpty()
                        },
                        role = KoanType.Meta,
                        tone = KoanTone.Muted,
                        appText = true,
                    )
                    if (!controlled) {
                        when (transfer.state) {
                            TransferState.FAILED -> KoanButton(
                                "Retry",
                                { app.mirror.launch { retryDownloads(listOf(transfer.trackId)) } },
                                kind = KoanButtonKind.Icon,
                                icon = KoanIcons.rescan,
                            )
                            TransferState.DONE -> KoanButton("Remove cached file", onRemove, kind = KoanButtonKind.Icon, icon = KoanIcons.clear)
                            else -> KoanButton("Cancel download", onCancel, kind = KoanButtonKind.Icon, icon = KoanIcons.close)
                        }
                    }
                }
            },
        )
        KoanMenu(expanded = menu, onDismissRequest = { menu = false }) {
            transfer.albumId?.let { albumId ->
                KoanMenuItem("Show in Library", KoanIcons.album) { menu = false; nav.push(AlbumRoute(albumId, transfer.trackId)) }
            }
            if (transfer.state == TransferState.DONE && !controlled) {
                // Read here, in the menu, so a save elsewhere recomposes no closed rows.
                val marks by saved().marks.collectAsStateWithLifecycle()
                val choices = SaveChoices.of(listOf(transfer.trackId), marks.tracks)
                DownloadMenuItems(onDisk = true, choices = choices, dismiss = { menu = false }, onRemove = onRemove) { listOf(transfer.trackId) }
            }
        }
    }
}
