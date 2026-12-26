package cc.blit.koan.ui.library

import cc.blit.koan.engine.EngineMirror
import cc.blit.koan.engine.attempt
import cc.blit.koan.ffi.AlbumInfo
import cc.blit.koan.ffi.ArtistInfo
import cc.blit.koan.ffi.Gathered
import java.time.Duration
import kotlin.time.Duration.Companion.minutes
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** The engine's calls about one artist or record: `I` is the text its page opens with. */
class Gathers<I : Any>(
    /** What this device holds; never the network. */
    val held: suspend () -> I?,
    /** The cache while fresh, otherwise the server or metamuse. */
    val fetch: suspend () -> I?,
    /** Looked up again whatever is held. */
    val refresh: suspend () -> I?,
    /** Whether there is anything in it for the page. */
    val says: (I) -> Boolean,
    val mark: suspend () -> Long,
    val gathered: suspend () -> Gathered,
    val moved: suspend (seen: Long, atMost: Duration) -> Unit,
)

fun artistGathers(mirror: EngineMirror, id: Long) = Gathers<ArtistInfo>(
    held = { mirror.engine().artistInfo(id) },
    fetch = { mirror.engine().fetchArtistInfo(id) },
    refresh = { mirror.engine().refreshArtistInfo(id) },
    says = { it.bio != null || it.hasImage },
    mark = { mirror.engine().artistGatheredMark(id) },
    gathered = { mirror.engine().artistGathered(id) },
    moved = { seen, atMost -> mirror.engine().artistGatheredMoved(id, seen, atMost) },
)

fun albumGathers(mirror: EngineMirror, id: Long) = Gathers<AlbumInfo>(
    held = { mirror.engine().albumInfo(id) },
    fetch = { mirror.engine().fetchAlbumInfo(id) },
    refresh = { mirror.engine().refreshAlbumInfo(id) },
    says = { it.about != null },
    mark = { mirror.engine().albumGatheredMark(id) },
    gathered = { mirror.engine().albumGathered(id) },
    moved = { seen, atMost -> mirror.engine().albumGatheredMoved(id, seen, atMost) },
)

/** What came of asking for a page's text to be looked up again. */
enum class LookAgain { Idle, Looking, Failed }

data class AboutState<I>(
    val info: I? = null,
    /** The first lookup is under way, with nothing held to show meanwhile. */
    val looking: Boolean = false,
    val again: LookAgain = LookAgain.Idle,
    /** Reviews, pictures and controversies, as far as they are known. */
    val found: Gathered? = null,
)

/**
 * What is written about an artist or a record. What is held shows at once; the
 * lookup runs once per visit. Reviews, pictures and controversies are asked
 * for beside it, and again as the server gathers more, for as long as it looks.
 * All of it is extra to the page, so a failure leaves it out.
 */
class About<I : Any>(private val scope: CoroutineScope, private val from: Gathers<I>) {
    private val _state = MutableStateFlow(AboutState<I>())
    val state: StateFlow<AboutState<I>> = _state.asStateFlow()

    private var gathering: Job? = null

    init {
        scope.launch {
            val held = attempt { from.held() }.getOrNull()
            _state.update { it.copy(info = held ?: it.info, looking = held == null) }
            attempt { from.fetch() }.fold(
                { fetched -> _state.update { it.copy(info = fetched ?: it.info, looking = false) } },
                { _state.update { it.copy(looking = false, again = LookAgain.Failed) } },
            )
        }
        gather()
    }

    fun lookAgain() {
        if (_state.value.again == LookAgain.Looking) return
        _state.update { it.copy(again = LookAgain.Looking) }
        scope.launch {
            attempt { from.refresh() }.fold(
                { found ->
                    _state.update { it.copy(info = found ?: it.info, again = LookAgain.Idle) }
                    gather()
                },
                { _state.update { it.copy(again = LookAgain.Failed) } },
            )
        }
    }

    private fun gather() {
        gathering?.cancel()
        gathering = scope.launch {
            withTimeoutOrNull(PATIENCE) {
                while (true) {
                    // Nothing is asked for a page left open behind another app.
                    _state.subscriptionCount.first { it > 0 }
                    val seen = attempt { from.mark() }.getOrNull() ?: return@withTimeoutOrNull
                    val found = attempt { from.gathered() }.getOrNull() ?: return@withTimeoutOrNull
                    // The text comes with the rest.
                    val info = attempt { from.held() }.getOrNull()?.takeIf(from.says)
                    _state.update { it.copy(found = found, info = info ?: it.info) }
                    if (found.complete) return@withTimeoutOrNull
                    from.moved(seen, PAUSE)
                }
            }
        }
    }

    private companion object {
        /** How long a page whose answer was not complete goes on asking. */
        val PATIENCE = 2.minutes

        /** The longest between two asks where nothing says there is more. */
        val PAUSE: Duration = Duration.ofSeconds(5)
    }
}
