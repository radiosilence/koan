package cc.blit.koan.ui.library

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import cc.blit.koan.engine.EngineMirror
import cc.blit.koan.ffi.Track
import cc.blit.koan.ffi.Transfer
import cc.blit.koan.ffi.TransferState
import cc.blit.koan.ui.downloads.saved
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanTone
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.stateIn

/** Where a track's bytes are, as one mark. */
enum class Availability {
    /** A file of the library's own, not on the server. */
    Local,

    /** On the server, and cached here to play: the cache may evict it. */
    Kept,

    /** On the server only: it downloads when it plays. */
    ServerOnly,

    /** Saved to this device, and here: never evicted until unsaved. */
    Saved,

    /** Saved, and waiting to arrive. */
    SavedPending,

    /** Saved, not here, and the server out of reach. */
    SavedAway,

    /** Waiting its turn to download. */
    Queued,

    /** Arriving. */
    Downloading,

    /** The download failed. */
    Failed,

    /** Nowhere this device can reach. */
    None,
}

/**
 * What a track row shows: the download store's word on a transfer while
 * there is one, otherwise the library row's. The library row learns a
 * download finished only when the library is read again, so a settled
 * transfer says kept in the meantime. A saved track draws a disk where an
 * unsaved one draws a cloud: solid once here, empty while owed, dotted while
 * owed and the server is out of reach.
 */
fun availability(
    onServer: Boolean,
    onDisk: Boolean,
    transfer: TransferState?,
    saved: Boolean = false,
    outOfReach: Boolean = false,
): Availability {
    fun here() = if (saved) Availability.Saved else Availability.Kept
    fun owed() = when {
        !saved -> Availability.ServerOnly
        outOfReach -> Availability.SavedAway
        else -> Availability.SavedPending
    }
    return when (transfer) {
        TransferState.RUNNING -> Availability.Downloading
        TransferState.DONE -> if (onServer) here() else Availability.Local
        TransferState.QUEUED -> if (saved) owed() else Availability.Queued
        TransferState.FAILED -> Availability.Failed
        null -> when {
            onServer && onDisk -> here()
            onServer -> owed()
            onDisk -> Availability.Local
            else -> Availability.None
        }
    }
}

/** The marks of the saved and cached states, shared by the library's rows and the queue's. */
@Composable
fun SavedMark(availability: Availability, size: androidx.compose.ui.unit.TextUnit = 12.sp) {
    val muted = KoanTheme.color(KoanTone.Muted)
    when (availability) {
        Availability.Saved -> KoanIcon(KoanIcons.saved, "Offlined to this device", size = size, color = KoanTheme.color(KoanTone.Ink))
        Availability.SavedPending -> KoanIcon(KoanIcons.savedPending, "Offlined, on its way", size = size, color = muted)
        Availability.SavedAway -> KoanIcon(KoanIcons.savedAway, "Offlined, waiting for the server", size = size, color = KoanTheme.color(KoanTone.Rule))
        Availability.Kept -> KoanIcon(KoanIcons.cloudKept, "Cached to play", size = size, color = muted)
        Availability.ServerOnly -> KoanIcon(KoanIcons.cloud, "On your server, downloads on play", size = size, color = muted)
        Availability.Local -> KoanIcon(KoanIcons.onDevice, "Local file", size = size, color = muted)
        else -> Unit
    }
}

/** The download store by track, one map for every row on screen, kept only while a row draws it. */
private object TransfersByTrack {
    private var held: StateFlow<Map<Long, Transfer>>? = null

    fun of(mirror: EngineMirror): StateFlow<Map<Long, Transfer>> = synchronized(this) {
        held ?: mirror.transfers
            .map { all -> all.associateBy { it.trackId } }
            .stateIn(CoroutineScope(SupervisorJob() + Dispatchers.Default), SharingStarted.WhileSubscribed(5_000), emptyMap())
            .also { held = it }
    }
}

/**
 * Where a track's bytes are, in one fixed slot: a cloud for the server, filled
 * once it is cached here; a disk for a saved track, filled once it is here;
 * a ring filling as it arrives; a warning when it could not be fetched; the
 * device mark for a local file.
 *
 * Each row follows its own track's transfer, so a transfer changing state
 * recomposes its row and no other, and only a running transfer reads the byte
 * counts, which move many times a second.
 */
@Composable
fun TrackAvailability(track: Track, modifier: Modifier = Modifier) {
    val mirror = koanApp().mirror
    val transfers = TransfersByTrack.of(mirror)
    val transfer by remember(track.id, transfers) {
        transfers.map { it[track.id] }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(null)
    val marks = saved().marks
    val isSaved by remember(track.id, marks) {
        marks.map { track.id in it.tracks }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(false)
    val outOfReach by remember(mirror) {
        mirror.connection.map { it?.outOfReach == true }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(false)
    Box(modifier.size(18.dp), contentAlignment = Alignment.Center) {
        when (val mark = availability(track.onServer, track.onDisk, transfer?.state, isSaved, outOfReach)) {
            Availability.Downloading -> DownloadRing(track.id, mirror)
            Availability.Queued -> KoanIcon(KoanIcons.downloads, "Queued for download", size = 12.sp, color = KoanTheme.color(KoanTone.Accent))
            Availability.Failed ->
                KoanIcon(KoanIcons.warningFilled, transfer?.failureReason ?: "Couldn't be fetched", size = 12.sp, color = KoanTheme.color(KoanTone.Bad))
            else -> SavedMark(mark)
        }
    }
}

/** A ring that fills as the bytes land, or spins when the server gave no length. */
@Composable
private fun DownloadRing(trackId: Long, mirror: EngineMirror) {
    val progress by remember(trackId) {
        mirror.figures.map { all -> all.firstOrNull { it.trackId == trackId }?.progress }.distinctUntilChanged()
    }.collectAsStateWithLifecycle(null)
    val colour = KoanTheme.look.accent
    val fraction = progress
    if (fraction != null) {
        CircularProgressIndicator(progress = { fraction.toFloat().coerceAtLeast(0.02f) }, Modifier.size(12.dp), color = colour, strokeWidth = 1.5.dp)
    } else {
        CircularProgressIndicator(Modifier.size(12.dp), color = colour, strokeWidth = 1.5.dp)
    }
}
