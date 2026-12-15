package cc.blit.koan.ui.library

import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import cc.blit.koan.KoanApp
import cc.blit.koan.ffi.Album
import cc.blit.koan.ffi.CreditPart
import cc.blit.koan.ffi.KoanEngine
import cc.blit.koan.ffi.Placement
import cc.blit.koan.ffi.Track
import cc.blit.koan.ffi.TrackSet
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.navigation.LocalNavigator
import cc.blit.koan.ui.navigation.Navigator
import cc.blit.koan.ui.navigation.Tab
import cc.blit.koan.ui.nowplaying.LocalShowTrackInfo
import cc.blit.koan.ui.playlists.AddToPlaylistSheet
import cc.blit.koan.ui.theme.KoanDivider
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMenu
import cc.blit.koan.ui.theme.KoanMenuItem

/**
 * Anything that can go in the queue. Tracks, records and artists differ only
 * in how many tracks they come to, so they share one menu; the tracks are
 * read when an action is chosen, since an artist can be thousands of them.
 */
sealed interface Playable {
    val name: String

    data class OfTrack(val track: Track) : Playable {
        override val name get() = track.title
    }

    data class OfAlbum(val album: Album) : Playable {
        override val name get() = album.title
    }

    data class OfArtist(val id: Long, override val name: String) : Playable

    suspend fun trackIds(engine: KoanEngine): List<Long> = when (this) {
        is OfTrack -> listOf(track.id)
        is OfAlbum -> engine.trackIds(album.id, null)
        is OfArtist -> engine.trackIds(null, id)
    }

    /** What it names, for the engine to read on its command lane. */
    val source: TrackSet get() = when (this) {
        is OfTrack -> TrackSet.Tracks(listOf(track.id))
        is OfAlbum -> TrackSet.Album(album.id)
        is OfArtist -> TrackSet.Artist(id)
    }
}

/** Replace the queue with `playable`, in order or shuffled. */
fun KoanApp.play(playable: Playable, shuffled: Boolean = false) =
    player.playNow(playable.name, listOf(playable.source), shuffled)

/**
 * The long-press menu for a playable thing, anchored where it is placed.
 * Play, Play Next, Add to Queue and Shuffle; the heart; fetching or removing
 * downloads; the record and artist it belongs to; then whatever the page
 * adds for it in `more`.
 */
@Composable
fun PlayableMenu(playable: Playable, expanded: Boolean, more: @Composable ColumnScope.() -> Unit = {}, onDismiss: () -> Unit) {
    val app = koanApp()
    val nav = LocalNavigator.current
    val signedIn = app.mirror.connection.collectAsStateWithLifecycle().value != null
    val store = favourites()
    val favouriteTracks by store.tracks.collectAsStateWithLifecycle()
    val favouriteAlbums by store.albums.collectAsStateWithLifecycle()
    val favouriteArtists by store.artists.collectAsStateWithLifecycle()
    fun act(block: suspend KoanEngine.(List<Long>) -> Unit) {
        onDismiss()
        app.mirror.launch {
            val ids = playable.trackIds(this)
            if (ids.isNotEmpty()) block(ids)
        }
    }
    var adding by remember { mutableStateOf(false) }
    if (adding) AddToPlaylistSheet(listOf(playable.source)) { adding = false }
    Box {
        KoanMenu(expanded = expanded, onDismissRequest = onDismiss) {
            KoanMenuItem("Play", KoanIcons.play) { onDismiss(); app.play(playable) }
            KoanMenuItem("Play Next", KoanIcons.playNext) { onDismiss(); app.player.queue(listOf(playable.source), Placement.Next) }
            KoanMenuItem("Add to Queue", KoanIcons.queue) { onDismiss(); app.player.queue(listOf(playable.source), Placement.Append) }
            if (playable !is Playable.OfTrack) KoanMenuItem("Shuffle", KoanIcons.shuffle) { onDismiss(); app.play(playable, shuffled = true) }
            KoanMenuItem("Add to Playlist…", KoanIcons.playlist) { onDismiss(); adding = true }
            KoanDivider()
            when (playable) {
                is Playable.OfTrack -> {
                    val on = playable.track.id in favouriteTracks
                    KoanMenuItem(if (on) "Remove Favourite" else "Favourite Track", if (on) KoanIcons.favourited else KoanIcons.favourite) { onDismiss(); store.toggleTrack(playable.track.id) }
                }
                is Playable.OfAlbum -> {
                    val on = playable.album.id in favouriteAlbums
                    KoanMenuItem(if (on) "Remove Favourite" else "Favourite Album", if (on) KoanIcons.favourited else KoanIcons.favourite) { onDismiss(); store.toggleAlbum(playable.album.id) }
                }
                is Playable.OfArtist -> {
                    val on = playable.id in favouriteArtists
                    KoanMenuItem(if (on) "Remove Favourite" else "Favourite Artist", if (on) KoanIcons.favourited else KoanIcons.favourite) { onDismiss(); store.toggleArtist(playable.id) }
                }
            }
            if (signedIn) KoanMenuItem("Share", KoanIcons.share) { onDismiss(); app.share(playable) }
            // Pinning applies whether the file is here or not: one downloaded
            // to play is pinned where it is, and never evicted until unpinned.
            // A track knows whether its file is here, so removing is offered
            // only then; a record or an artist is usually part of the way.
            if (playable is Playable.OfTrack) {
                KoanMenuItem("Pin to Device", KoanIcons.downloads) { act { ids -> downloadToCache(ids) } }
                KoanMenuItem("Unpin", KoanIcons.downloads) { act { ids -> unpinDownloads(ids) } }
                if (playable.track.onDisk) {
                    KoanMenuItem("Remove Download", KoanIcons.clear) { act { ids -> clearDownloads(ids) } }
                }
            } else {
                KoanMenuItem("Pin All to Device", KoanIcons.downloads) { act { ids -> downloadToCache(ids) } }
                KoanMenuItem("Unpin", KoanIcons.downloads) { act { ids -> unpinDownloads(ids) } }
                KoanMenuItem("Remove Downloads", KoanIcons.clear) { act { ids -> clearDownloads(ids) } }
            }
            val albumId = when (playable) {
                is Playable.OfTrack -> playable.track.albumId
                is Playable.OfAlbum -> playable.album.id
                is Playable.OfArtist -> null
            }
            val artistId = when (playable) {
                is Playable.OfTrack -> playable.track.artistId
                is Playable.OfAlbum -> playable.album.artistId
                is Playable.OfArtist -> null
            }
            val credit = when (playable) {
                is Playable.OfTrack -> playable.track.artistCredit
                is Playable.OfAlbum -> playable.album.artistCredit
                is Playable.OfArtist -> emptyList()
            }
            if (albumId != null || artistId != null || creditedArtists(credit).isNotEmpty() || playable is Playable.OfTrack) KoanDivider()
            if (albumId != null && playable !is Playable.OfAlbum) {
                KoanMenuItem("Go to Album", KoanIcons.album) { onDismiss(); nav.push(AlbumRoute(albumId, (playable as? Playable.OfTrack)?.track?.id)) }
            }
            GoToArtists(credit, artistId, onDismiss)
            if (playable is Playable.OfTrack) {
                val showInfo = LocalShowTrackInfo.current
                KoanMenuItem("Info…", KoanIcons.info) { onDismiss(); showInfo(playable.track.id) }
            }
            more()
        }
    }
}

/**
 * "Go to Artist" for each artist a credit links, each named when there are
 * more than one. A credit the engine has not split goes to `id`.
 */
@Composable
fun GoToArtists(credit: List<CreditPart>, id: Long?, onDismiss: () -> Unit) {
    val nav = LocalNavigator.current
    val linked = creditedArtists(credit).ifEmpty { listOfNotNull(id?.let { CreditPart("", it) }) }
    linked.forEach { part ->
        KoanMenuItem(if (linked.size == 1) "Go to Artist" else "Go to ", KoanIcons.artist, name = if (linked.size == 1) "" else part.text) {
            onDismiss()
            nav.push(ArtistRoute(part.artistId!!))
        }
    }
}

/** Play `trackIds` from `index`, then show the queue, as a list gathered from all over does. */
fun KoanApp.playFrom(trackIds: List<Long>, index: Int, nav: Navigator) {
    player.playTracks(trackIds, index)
    nav.select(Tab.Queue)
}
