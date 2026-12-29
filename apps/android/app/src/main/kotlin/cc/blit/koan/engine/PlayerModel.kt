package cc.blit.koan.engine

import cc.blit.koan.ffi.KoanEngine
import cc.blit.koan.ffi.Placement
import cc.blit.koan.ffi.Track
import cc.blit.koan.ffi.TrackSet
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withTimeoutOrNull

/**
 * What the app does to the player. State is read from `EngineMirror`; this
 * only sends. Each call returns at once and reaches the engine in the order
 * made: koan-ffi sends transport and queue commands down one lane.
 */
class PlayerModel(private val mirror: EngineMirror) {
    private val _resolving = MutableStateFlow<String?>(null)

    /**
     * What a play still finding its tracks is for, from the tap until the
     * engine holds the new queue: Now Playing, the mini player and the button
     * tapped name it, loading, at once, rather than the paused track it is
     * about to replace. Play and pause are ignored meanwhile, so that track
     * cannot be resumed under it.
     */
    val resolving: StateFlow<String?> = _resolving.asStateFlow()

    /**
     * Replace the queue with what `sources` name, called `name` until it
     * lands: a record, an artist or a playlist, whose tracks are a database
     * read away. The engine reads them on its command lane, so the command
     * takes its place in line now. Shuffled, or in order.
     */
    fun playNow(name: String, sources: List<TrackSet>, shuffled: Boolean = false) {
        _resolving.value = name
        mirror.launch {
            try {
                queue(sources, Placement.Replace(0u, shuffled))
            } finally {
                _resolving.value = null
            }
        }
    }

    /** Put what `sources` name in the queue at `placement`, read by the engine on its command lane. */
    fun queue(sources: List<TrackSet>, placement: Placement) = mirror.launch { queue(sources, placement) }

    fun play(queueItemId: String) = mirror.launch { play(queueItemId) }

    /** Replace the queue with `trackIds` and play from `startAt`, in order or shuffled. */
    fun playTracks(trackIds: List<Long>, startAt: Int = 0, shuffled: Boolean = false) =
        mirror.launch { replaceQueue(trackIds, startAt.toUInt(), shuffled) }

    /**
     * Replace the queue with a listing's `tracks` and play from `startAt`.
     * Named by uid where every one has a uid: a row id a page holds can name
     * another track once a sync has deleted its own.
     */
    fun playList(tracks: List<Track>, startAt: Int) = mirror.launch {
        val uids = tracks.mapNotNull { it.uid }
        if (uids.size == tracks.size) {
            playUids(uids, startAt.toUInt())
        } else {
            replaceQueue(tracks.map { it.id }, startAt.toUInt(), false)
        }
    }

    fun enqueue(trackIds: List<Long>) = mirror.launch { addToQueue(trackIds) }

    /** After the playing track, as the engine finds it, or at the end when nothing plays. */
    fun playNext(trackIds: List<Long>) = queue(listOf(TrackSet.Tracks(trackIds)), Placement.Next)

    fun remove(queueItemIds: List<String>) = mirror.launch { removeFromQueue(queueItemIds) }

    fun togglePlayPause() {
        if (_resolving.value == null) mirror.launch { togglePlayPause() }
    }

    fun pause() = mirror.launch { pause() }

    fun resume() {
        if (_resolving.value == null) mirror.launch { resume() }
    }

    fun next() = mirror.launch { next() }

    fun previous() = mirror.launch { previous() }

    /** `done` runs once the command has been sent, with true, or has failed to be. */
    fun seek(positionMs: Long, done: (sent: Boolean) -> Unit = {}) = mirror.launch {
        var sent = false
        try {
            seek(positionMs.coerceAtLeast(0).toULong())
            sent = true
        } finally {
            done(sent)
        }
    }

    fun setShuffle(on: Boolean) = mirror.launch { setShuffle(on) }

    /** Rebuild the output where playback is: after the route or an output setting changed. */
    fun restartOutput() = mirror.launch { restartOutput() }

    /** The queue version last written whole, so the queue is rewritten only when it is what changed. */
    @Volatile private var savedQueueVersion = -1L

    /**
     * Bring back the last session's queue without playing it, then keep it
     * saved: every second while the music plays, so a killed process costs a
     * second, and at each pause or stop. A queue the size of a library is
     * only rewritten when it changed; otherwise only the position is.
     */
    fun followSession() = mirror.launch {
        val restored = attempt { restoreSession() }.getOrDefault(0u)
        // The player thread applies the restored rows; saving before they
        // arrive would write the empty queue over the one just read.
        if (restored > 0u) withTimeoutOrNull(500) { mirror.queue.first { it.items.size >= restored.toInt() } }
        savedQueueVersion = mirror.queue.value.version
        mirror.playhead.map { it.playing }.distinctUntilChanged().drop(1).collectLatest { playing ->
            if (playing) {
                while (true) {
                    delay(1_000)
                    save()
                }
            } else {
                save()
            }
        }
    }

    /** The app is leaving the screen: the session here, and the queue on the server when this device keeps it there. */
    fun saveOnLeaving() = mirror.launch {
        attempt { saveSession() }.onSuccess { savedQueueVersion = mirror.queue.value.version }
        saveServerQueueNow()
    }

    private suspend fun KoanEngine.save() {
        val version = mirror.queue.value.version
        attempt {
            if (version != savedQueueVersion) {
                saveSession()
                savedQueueVersion = version
            } else if (mirror.nowPlaying.value != null) {
                savePosition()
            }
        }
    }
}
