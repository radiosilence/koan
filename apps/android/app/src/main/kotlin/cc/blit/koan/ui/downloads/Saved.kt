package cc.blit.koan.ui.downloads

import androidx.compose.runtime.Composable
import cc.blit.koan.KoanApp
import cc.blit.koan.engine.EngineMirror
import cc.blit.koan.engine.attempt
import cc.blit.koan.ffi.SavedShare
import cc.blit.koan.ui.koanApp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

/**
 * What is saved to this device, as the marks and the Save and Unsave items
 * read it: each saved track, and how much of each record and artist is saved.
 * Saving is the person's intent; whether the file has arrived is the row's
 * `onDisk`. Read again whenever the library moves, which every save and
 * unsave does.
 */
class Saved(private val mirror: EngineMirror) {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)

    /** One read of the marks: the tracks, and each record's and artist's share. */
    data class Marks(
        val tracks: Set<Long> = emptySet(),
        val albums: Map<Long, SavedShare> = emptyMap(),
        val artists: Map<Long, SavedShare> = emptyMap(),
    )

    private val _marks = MutableStateFlow(Marks())
    val marks: StateFlow<Marks> = _marks.asStateFlow()

    init {
        scope.launch {
            mirror.library.collect {
                attempt {
                    val read = mirror.engine().savedMarks()
                    _marks.value = Marks(
                        tracks = read.tracks.toSet(),
                        albums = read.albums.associateBy { it.id },
                        artists = read.artists.associateBy { it.id },
                    )
                }
            }
        }
    }

    companion object {
        private var held: Saved? = null

        /** One per process, beside the engine it reads. */
        fun of(app: KoanApp): Saved = synchronized(this) {
            held ?: Saved(app.mirror).also { held = it }
        }
    }
}

@Composable
fun saved() = Saved.of(koanApp())

/** Which of Save and Unsave a menu offers. */
data class SaveChoices(val save: Boolean, val unsave: Boolean) {
    companion object {
        /** Both, for a list whose tracks are not known until it is picked. */
        val Both = SaveChoices(save = true, unsave = true)

        /** A record's or an artist's: save while any of it is not saved, unsave while any is. */
        fun of(share: SavedShare?) = share?.let { SaveChoices(save = (it.saved < it.of), unsave = (it.saved > 0u)) } ?: SaveChoices(save = true, unsave = false)

        /** Tracks known by id: save while any is not saved, unsave while any is. */
        fun of(trackIds: Collection<Long>, saved: Set<Long>) =
            SaveChoices(trackIds.any { it !in saved }, trackIds.any { it in saved })
    }
}
