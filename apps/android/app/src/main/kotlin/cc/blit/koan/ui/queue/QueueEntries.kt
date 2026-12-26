package cc.blit.koan.ui.queue

import android.content.Context
import android.os.SystemClock
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.interaction.DragInteraction
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.SwipeToDismissBox
import androidx.compose.material3.SwipeToDismissBoxDefaults
import androidx.compose.material3.SwipeToDismissBoxState
import androidx.compose.material3.SwipeToDismissBoxValue
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.RectangleShape
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.core.content.edit
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.navigation3.runtime.EntryProviderScope
import androidx.navigation3.runtime.NavKey
import cc.blit.koan.R
import cc.blit.koan.art.ArtSize
import cc.blit.koan.engine.attempt
import cc.blit.koan.ffi.EntryStatus
import cc.blit.koan.ffi.PlayState
import cc.blit.koan.ffi.QueueItem
import cc.blit.koan.ffi.QueueLock
import cc.blit.koan.ffi.TrackSet
import cc.blit.koan.ui.downloads.CachedCopies
import cc.blit.koan.ui.downloads.RemoveCachedDialog
import cc.blit.koan.ui.downloads.SaveChoices
import cc.blit.koan.ui.downloads.Saved
import cc.blit.koan.ui.downloads.saved
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.library.AlbumRoute
import cc.blit.koan.ui.library.BarItem
import cc.blit.koan.ui.library.Cover
import cc.blit.koan.ui.library.GoToArtists
import cc.blit.koan.ui.library.Heart
import cc.blit.koan.ui.library.NameLine
import cc.blit.koan.ui.library.PlayingBars
import cc.blit.koan.ui.library.SavedMark
import cc.blit.koan.ui.library.SelectionBarFrame
import cc.blit.koan.ui.library.albumName
import cc.blit.koan.ui.library.artistCredit
import cc.blit.koan.ui.library.availability
import cc.blit.koan.ui.library.creditedArtists
import cc.blit.koan.ui.library.favourite
import cc.blit.koan.ui.library.favourites
import cc.blit.koan.ui.library.share
import cc.blit.koan.ui.library.text
import cc.blit.koan.ui.navigation.LocalNavigator
import cc.blit.koan.ui.navigation.Tab
import cc.blit.koan.ui.nowplaying.LocalShowTrackInfo
import cc.blit.koan.ui.nowplaying.art
import cc.blit.koan.ui.playlists.AddToPlaylistSheet
import cc.blit.koan.ui.theme.KoanButton
import cc.blit.koan.ui.theme.KoanButtonKind
import cc.blit.koan.ui.theme.KoanDivider
import cc.blit.koan.ui.theme.KoanEdge
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIconToggle
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMenu
import cc.blit.koan.ui.theme.KoanMenuItem
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanSurface
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType
import cc.blit.koan.ui.theme.KoanUnavailable
import cc.blit.koan.ui.theme.LocalKoanTokens
import cc.blit.koan.ui.theme.koanRule
import cc.blit.koan.ui.theme.koanSurface
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.withContext
import sh.calvin.reorderable.ReorderableCollectionItemScope
import sh.calvin.reorderable.ReorderableItem
import sh.calvin.reorderable.rememberReorderableLazyListState

fun EntryProviderScope<NavKey>.queueEntries() {
    entry<Tab.Queue> { QueuePage() }
}

/**
 * The queue, grouped under record headings as contiguous runs (see
 * `QueueRow.build`), or one row per track.
 *
 * A tap plays a row; a long press opens its menu, which acts on the queue
 * (Play jumps to the row, Remove takes it out) as well as the track or the
 * run; Select in the header starts picking rows to act on together;
 * a swipe removes, with Undo through the engine's undo stack; the handle drags
 * a row, or a heading and its whole run, to a new place. Every edit goes to
 * the engine by queue item id, and the list redraws from what it sends back.
 */
@Composable
private fun QueuePage() {
    val app = koanApp()
    val mirror = app.mirror
    val queue by mirror.queue.collectAsStateWithLifecycle()
    val now by mirror.nowPlaying.collectAsStateWithLifecycle()
    val lock by mirror.lock.collectAsStateWithLifecycle()
    val prefs = LocalContext.current.getSharedPreferences("queue", Context.MODE_PRIVATE)
    var grouped by remember { mutableStateOf(prefs.getBoolean("grouped", true)) }
    val cache = remember { QueueRows() }
    val built = remember(queue, grouped) { cache.of(queue.items, grouped) }

    // The rows as a drag has them, from its start until the engine sends the
    // queue back moved: a new version, not a patch to a row's status. A heading
    // carries its run, whose rows leave the list while it moves.
    var dragged by remember { mutableStateOf<List<QueueRow>?>(null) }
    LaunchedEffect(queue.version) { dragged = null }
    val rows = dragged ?: built
    fun lifted(row: QueueRow): List<QueueRow> {
        if (row !is QueueRow.Album) return built
        val run = row.itemIds.toSet()
        return built.filterNot { it is QueueRow.Track && it.item.queueItemId in run }
    }

    var selection by rememberSaveable { mutableStateOf(emptySet<String>()) }
    var saving by remember { mutableStateOf(false) }
    if (saving) AddToPlaylistSheet(listOf(TrackSet.Tracks(queue.items.mapNotNull { it.trackId }))) { saving = false }
    // Held here rather than in a row's menu, which is gone once it closes.
    var adding by remember { mutableStateOf<List<Long>?>(null) }
    adding?.let { ids -> AddToPlaylistSheet(listOf(TrackSet.Tracks(ids))) { adding = null } }
    var uncaching by remember { mutableStateOf<CachedCopies?>(null) }
    uncaching?.let { RemoveCachedDialog(it) { uncaching = null } }
    var selecting by rememberSaveable { mutableStateOf(false) }
    fun stopSelecting() {
        selecting = false
        selection = emptySet()
    }
    BackHandler(selecting) { stopSelecting() }
    // Pruned only once the queue has arrived, and saved with the pick: a page
    // that never saw rows keeps its pick for them, and one that did ends
    // selecting when the queue empties, so select mode never outlives it.
    var loaded by rememberSaveable { mutableStateOf(false) }
    // Pruned when the rows' keys change, not on every patch to a row's status.
    val keys = remember(built) { built.mapTo(HashSet()) { it.key } }
    LaunchedEffect(keys) {
        if (keys.isNotEmpty()) {
            loaded = true
            selection = selection.filterTo(mutableSetOf()) { it in keys }
        } else if (loaded) {
            stopSelecting()
        }
    }

    // What the last removal took, offered back for a few seconds.
    var removed by remember { mutableStateOf<Removal?>(null) }
    // Over the foot of the list, or above the selection bar while there is one.
    val undoBar: @Composable (Modifier) -> Unit = { modifier ->
        removed?.let { removal ->
            UndoBar(removal, modifier, onTimeout = { if (removed === removal) removed = null }) {
                removed = null
                mirror.launch { undo(null) }
            }
        }
    }
    fun remove(ids: List<String>, what: String) {
        app.player.remove(ids)
        removed = Removal(what)
    }

    // Following: the playing row kept in view as it moves on, until the
    // listener scrolls the list themselves.
    val list = rememberLazyListState()
    var following by remember { mutableStateOf(false) }
    val current = now?.queueItemId
    val devices by mirror.devices.collectAsStateWithLifecycle()
    // Never another device's queue, nor one shuffle play is picking its own
    // way through.
    val canShuffle = devices.target == null && now?.shuffle != true && now?.queueShufflable == true
    LaunchedEffect(list) {
        list.interactionSource.interactions.collect { if (it is DragInteraction.Start) following = false }
    }
    LaunchedEffect(following, current, built) {
        if (!following || current == null) return@LaunchedEffect
        val index = built.indexOfFirst { it.key == current }
        if (index >= 0) list.animateScrollToItem(index, -list.layoutInfo.viewportSize.height / 3)
    }
    LaunchedEffect(current == null) { if (current == null) following = false }

    val haptics = LocalHapticFeedback.current
    val reorder = rememberReorderableLazyListState(list) { from, to ->
        val drawn = (dragged ?: built).toMutableList()
        val a = drawn.indexOfFirst { it.key == from.key }
        val b = drawn.indexOfFirst { it.key == to.key }
        if (a >= 0 && b >= 0) {
            drawn.add(b, drawn.removeAt(a))
            dragged = drawn
            haptics.performHapticFeedback(HapticFeedbackType.SegmentFrequentTick)
        }
    }
    fun drop(row: QueueRow) {
        val drawn = dragged ?: return
        val moving = row.itemIds.toSet()
        val target = moveTarget(drawn, row.key, moving, queue.items)
        // Let go where it started: nothing to send, and nothing will come back.
        if (target == null || target == moveTarget(lifted(row), row.key, moving, queue.items)) {
            dragged = null
            return
        }
        mirror.launch {
            // A move comes back as the queue whole under a new version, which
            // ends the drag. One refused sends nothing: then the rows go back
            // to the engine's order here, on the main thread.
            val failure = attempt { moveInQueue(row.itemIds, target.first, target.second) }.exceptionOrNull() ?: return@launch
            withContext(Dispatchers.Main) { if (dragged === drawn) dragged = null }
            throw failure
        }
    }

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            Header(
                queue.items,
                lock,
                grouped,
                setGrouped = {
                    grouped = it
                    prefs.edit { putBoolean("grouped", it) }
                },
                following = following,
                follow = { following = !following },
                canFollow = current != null,
                selecting = selecting,
                select = { if (selecting) stopSelecting() else selecting = true },
                save = { saving = true },
                clear = { mirror.launch { clearQueue() } },
                canShuffle = canShuffle,
                shuffle = { mirror.launch { shuffleQueue() } },
                undoShuffles = now?.undoShuffles ?: 0u,
                undo = { mirror.launch { undo(null) } },
            )
            if (queue.items.isEmpty()) {
                KoanUnavailable("Queue is empty", KoanIcons.queueSection, "Find something to play from the library.")
                return@Column
            }
            val playing = now?.state == PlayState.PLAYING
            LazyColumn(Modifier.weight(1f), state = list) {
                items(rows, key = { it.key }) { row ->
                    ReorderableItem(reorder, key = row.key) { isDragging ->
                        val picked = row.key in selection
                        var menu by remember { mutableStateOf(false) }
                        Swipeable(enabled = !selecting && !isDragging, onRemove = { remove(row.itemIds, row.label) }) { swiping ->
                            // A lifted row stands on `surface` rather than a shadow; one being
                            // swiped on `bg`, over what the swipe uncovers. Otherwise on the wash.
                            val ground = when {
                                isDragging || picked -> Modifier.koanSurface(KoanSurface.Surface)
                                swiping -> Modifier.koanSurface()
                                else -> Modifier
                            }
                            Box(ground.systemGround(isDragging || picked)) {
                                RowContent(
                                    row,
                                    grouped,
                                    playing,
                                    selecting,
                                    picked,
                                    tap = {
                                        if (selecting) {
                                            selection = if (picked) selection - row.key else selection + row.key
                                        } else {
                                            row.itemIds.firstOrNull()?.let(app.player::play)
                                        }
                                    },
                                    press = {
                                        haptics.performHapticFeedback(HapticFeedbackType.LongPress)
                                        menu = true
                                    },
                                    onDrag = { dragged = lifted(row) },
                                    onDrop = { drop(row) },
                                )
                                if (menu) QueueMenu(row, onDismiss = { menu = false }, remove = { remove(row.itemIds, row.label) }, addToPlaylist = { adding = it }, uncache = { uncaching = it })
                            }
                        }
                    }
                }
            }
            if (selecting) {
                undoBar(Modifier)
                val rows = remember(selection, built) { built.filter { it.key in selection } }
                val ids = remember(rows) { rows.flatMap { it.itemIds }.distinct() }
                SelectionBar(
                    rows,
                    ids,
                    done = ::stopSelecting,
                    // Already queued, so play next is a move to just after what is playing.
                    playNext = current?.let { playing ->
                        val moving = ids.filter { it != playing }
                        if (moving.isEmpty()) null else { { mirror.launch { moveInQueue(moving, playing, true) } } }
                    },
                    remove = { remove(ids, count(ids.size, "track")) },
                )
            }
        }
        if (!selecting) undoBar(Modifier.align(Alignment.BottomCenter))
    }
}

/** The platform look's ground for a lifted or picked row; the theme's is `koanSurface`. */
@Composable
private fun Modifier.systemGround(raised: Boolean) =
    if (!KoanTheme.isOn && raised) background(MaterialTheme.colorScheme.secondaryContainer) else this

/**
 * A row that a swipe removes. Its state is remembered, not saved: a list
 * keeps saved state by key, and a row put back by Undo has the same key, so a
 * saved state would come back dismissed and remove the row again at once.
 */
@Composable
internal fun Swipeable(enabled: Boolean, onRemove: () -> Unit, content: @Composable (swiping: Boolean) -> Unit) {
    val threshold = SwipeToDismissBoxDefaults.positionalThreshold
    val state = remember { SwipeToDismissBoxState(SwipeToDismissBoxValue.Settled, threshold) }
    SwipeToDismissBox(
        state,
        backgroundContent = {
            if (state.dismissDirection == SwipeToDismissBoxValue.Settled) return@SwipeToDismissBox
            Box(
                Modifier.fillMaxSize().background(KoanTheme.color(KoanTone.Bad)).padding(horizontal = KoanSpace.xl),
                contentAlignment = if (state.dismissDirection == SwipeToDismissBoxValue.StartToEnd) Alignment.CenterStart else Alignment.CenterEnd,
            ) {
                KoanIcon(KoanIcons.remove, "Remove", color = KoanTheme.colors.bg)
            }
        },
        gesturesEnabled = enabled,
        onDismiss = { onRemove() },
    ) { content(state.dismissDirection != SwipeToDismissBoxValue.Settled) }
}

@Composable
private fun ReorderableCollectionItemScope.RowContent(
    row: QueueRow,
    grouped: Boolean,
    playing: Boolean,
    selecting: Boolean,
    picked: Boolean,
    tap: () -> Unit,
    press: () -> Unit,
    onDrag: () -> Unit,
    onDrop: () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth()
            .combinedClickable(remember { MutableInteractionSource() }, indication = null, onClick = tap, onLongClick = press)
            .semantics { selected = picked }
            .padding(start = KoanSpace.l),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (selecting) {
            KoanIcon(
                if (picked) KoanIcons.picked else KoanIcons.unpicked,
                null,
                Modifier.padding(end = KoanSpace.s),
                color = KoanTheme.color(if (picked) KoanTone.Accent else KoanTone.Muted),
            )
        }
        Box(Modifier.weight(1f)) {
            when (row) {
                is QueueRow.Album -> AlbumHeading(row.group, linked = !selecting)
                is QueueRow.Single -> TrackRow(row.item, playing, sleeve = true, showArtist = true, linked = !selecting)
                is QueueRow.Track -> TrackRow(
                    row.item,
                    playing,
                    linked = !selecting,
                    // Ungrouped there is no heading above to say what record this is.
                    sleeve = !grouped,
                    showArtist = !grouped || row.item.creditDiffers,
                )
            }
        }
        KoanButton({}, Modifier.draggableHandle(onDragStarted = { onDrag() }, onDragStopped = onDrop), kind = KoanButtonKind.Icon) {
            Icon(painterResource(R.drawable.ic_drag), "Reorder", tint = KoanTheme.color(KoanTone.Muted))
        }
    }
}

@Composable
private fun sleeveShape(radius: Int) = if (KoanTheme.isOn) RectangleShape else RoundedCornerShape(radius.dp)

@Composable
private fun AlbumHeading(group: QueueGroup, linked: Boolean) {
    Row(Modifier.padding(vertical = KoanSpace.s), verticalAlignment = Alignment.CenterVertically) {
        val sleeve = Modifier.size(52.dp).clip(sleeveShape(5))
        Cover(group.items.first().art(ArtSize.Thumb), sleeve)
        Spacer(Modifier.width(KoanSpace.m))
        Column {
            val first = group.items.first()
            NameLine(listOf(albumName(group.album, first.albumId)), role = KoanType.Body, tone = KoanTone.Strong, linked = linked, maxLines = 2)
            NameLine(listOf(artistCredit(first.albumArtistCredit)), linked = linked)
            KoanText(group.detail, role = KoanType.Fine, tone = KoanTone.Muted, maxLines = 1)
        }
    }
}

@Composable
private fun TrackRow(item: QueueItem, playing: Boolean, sleeve: Boolean, showArtist: Boolean, linked: Boolean) {
    val tokens = LocalKoanTokens.current
    val played = item.status == EntryStatus.PLAYED
    val current = item.status == EntryStatus.PLAYING
    Row(
        Modifier.heightIn(min = if (sleeve) 60.dp else 48.dp).padding(vertical = if (sleeve) 6.dp else 0.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.width(20.dp), contentAlignment = Alignment.CenterEnd) { StatusMark(item, playing) }
        Spacer(Modifier.width(if (sleeve) 10.dp else 6.dp))
        if (sleeve) {
            val shape = Modifier.size(tokens.thumb).clip(sleeveShape(4))
            Cover(item.art(ArtSize.Thumb), shape.alpha(if (played) 0.5f else 1f))
        } else {
            KoanText(item.trackNumber?.toString() ?: "", Modifier.width(22.dp), role = KoanType.Fine, tone = KoanTone.Muted)
        }
        Spacer(Modifier.width(10.dp))
        Column(Modifier.weight(1f)) {
            KoanText(
                item.title,
                tone = when {
                    current -> KoanTone.Accent
                    played -> KoanTone.Muted
                    else -> KoanTone.Ink
                },
                maxLines = 1,
            )
            if (showArtist && item.artistCredit.text.isNotEmpty()) {
                NameLine(
                    listOfNotNull(
                        artistCredit(item.artistCredit),
                        albumName(item.album, item.albumId, item.trackId).takeIf { sleeve },
                    ),
                    role = KoanType.Fine,
                    linked = linked,
                    dense = true,
                )
            }
        }
        Availability(item)
        item.durationMs?.let {
            KoanText(duration(it.toLong()), Modifier.padding(start = KoanSpace.s), role = KoanType.Fine, tone = KoanTone.Muted)
        }
    }
}

/** What the queue is doing about this track: playing, done, waiting, failed. Arrival is `Availability`'s. */
@Composable
private fun StatusMark(item: QueueItem, playing: Boolean) {
    val size = 12.sp
    // Still to come but held up, the server out of reach: said, not left a
    // silent wait.
    val heldUp = item.failureReason.takeIf { item.status != EntryStatus.FAILED && item.status != EntryStatus.PLAYING }
    if (heldUp != null) {
        return KoanIcon(KoanIcons.warningFilled, heldUp, size = size, color = KoanTheme.color(KoanTone.Bad))
    }
    when (item.status) {
        EntryStatus.PLAYING -> PlayingBars(
            playing,
            Modifier.semantics { contentDescription = if (playing) "Playing" else "Paused" },
            size = 12.dp,
            color = KoanTheme.color(if (playing) KoanTone.Accent else KoanTone.Muted),
        )
        EntryStatus.PLAYED -> KoanIcon(KoanIcons.check, "Played", size = size, color = KoanTheme.color(KoanTone.Muted))
        EntryStatus.PRIORITY_PENDING ->
            KoanIcon(KoanIcons.downloads, "Queued for download", size = size, color = KoanTheme.color(KoanTone.Accent))
        EntryStatus.FAILED ->
            KoanIcon(KoanIcons.warningFilled, item.failureReason ?: "Couldn't be fetched", size = size, color = KoanTheme.color(KoanTone.Bad))
        EntryStatus.QUEUED -> KoanIcon(KoanIcons.pending, null, size = size, color = KoanTheme.color(KoanTone.Rule))
        EntryStatus.DOWNLOADING -> Unit
    }
}

/**
 * Where the track's bytes are: arriving, with how far along; saved, as a
 * disk filled once here; or, unsaved, only on the server. Its own slot, since a track can be playing and still arriving.
 * Only a downloading row reads the transfer figures, which move many times a
 * second.
 */
@Composable
private fun Availability(item: QueueItem) {
    val trackId = item.trackId
    when {
        item.status == EntryStatus.DOWNLOADING && trackId != null -> {
            val figures by koanApp().mirror.figures.collectAsStateWithLifecycle()
            val progress = figures.firstOrNull { it.trackId == trackId }?.progress
            val colour = KoanTheme.look.accent
            Box(Modifier.size(24.dp), contentAlignment = Alignment.Center) {
                if (progress != null) {
                    CircularProgressIndicator(progress = { progress.toFloat() }, Modifier.size(14.dp), color = colour, strokeWidth = 2.dp)
                } else {
                    CircularProgressIndicator(Modifier.size(14.dp), color = colour, strokeWidth = 2.dp)
                }
            }
        }
        item.onServer && trackId != null -> {
            // A saved track's disk; an unsaved one's cloud while it is only on the server.
            val app = koanApp()
            val isSaved by remember(trackId) {
                Saved.of(app).marks.map { trackId in it.tracks }.distinctUntilChanged()
            }.collectAsStateWithLifecycle(false)
            val outOfReach by remember {
                app.mirror.connection.map { it?.outOfReach == true }.distinctUntilChanged()
            }.collectAsStateWithLifecycle(false)
            if (isSaved || !item.onDisk) SavedMark(availability(item.onServer, item.onDisk, null, isSaved, outOfReach))
        }
    }
}

@Composable
private fun Header(
    items: List<QueueItem>,
    lock: QueueLock?,
    grouped: Boolean,
    setGrouped: (Boolean) -> Unit,
    following: Boolean,
    follow: () -> Unit,
    canFollow: Boolean,
    selecting: Boolean,
    select: () -> Unit,
    save: () -> Unit,
    clear: () -> Unit,
    canShuffle: Boolean,
    shuffle: () -> Unit,
    undoShuffles: UInt,
    undo: () -> Unit,
) {
    Row(Modifier.fillMaxWidth().padding(start = KoanSpace.l, top = KoanSpace.s, bottom = KoanSpace.xs), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            // What the queue still is, when it came from a playlist or a record and has not been edited since.
            // Otherwise no title: the tab beneath already says "queue".
            when (lock) {
                is QueueLock.Playlist -> KoanText(lock.playlist.name, role = KoanType.Body, tone = KoanTone.Strong, maxLines = 1)
                is QueueLock.Album -> NameLine(listOf(albumName(lock.album.title, lock.album.id)), role = KoanType.Body, tone = KoanTone.Strong)
                null -> Unit
            }
            val total = items.sumOf { it.durationMs?.toLong() ?: 0 }
            KoanText(count(items.size, "track") + if (total > 0) " · ${duration(total)}" else "", role = KoanType.Fine, tone = KoanTone.Muted)
        }
        KoanButton(follow, kind = KoanButtonKind.Icon, enabled = canFollow) {
            KoanIcon(
                KoanIcons.jumpToPlaying,
                if (following) "Stop following what's playing" else "Jump to what's playing",
                color = KoanTheme.color(if (following) KoanTone.Accent else KoanTone.Ink),
            )
        }
        ShuffleUndoButton(undoShuffles, undo)
        KoanButton("Shuffle the rest of the queue", shuffle, kind = KoanButtonKind.Icon, icon = KoanIcons.reshuffle, enabled = canShuffle)
        KoanIconToggle(KoanIcons.album, "Group by album", grouped, setGrouped)
        KoanButton(if (selecting) "Done" else "Select", select, kind = KoanButtonKind.Icon, icon = if (selecting) KoanIcons.selecting else KoanIcons.select, enabled = items.isNotEmpty())
        var menu by remember { mutableStateOf(false) }
        Box {
            KoanButton("More", { menu = true }, kind = KoanButtonKind.Icon, icon = KoanIcons.more)
            KoanMenu(menu, onDismissRequest = { menu = false }) {
                KoanMenuItem("Save as Playlist…", KoanIcons.playlist, enabled = items.isNotEmpty()) {
                    menu = false
                    save()
                }
                KoanDivider()
                KoanMenuItem("Clear Queue", KoanIcons.clear, destructive = true, enabled = items.isNotEmpty()) {
                    menu = false
                    clear()
                }
            }
        }
    }
}

/**
 * What to do with the rows picked, at the foot of the queue, as the library's
 * bar is. The rows are queued already, so there is no Play or Add to Queue;
 * Play Next needs something playing to go after and something else to move
 * (`playNext` is null without them); Remove asks nothing first, since the Undo bar can take it back. A
 * heading picked hearts its records, as one does in the library.
 */
@Composable
private fun SelectionBar(rows: List<QueueRow>, ids: List<String>, done: () -> Unit, playNext: (() -> Unit)?, remove: () -> Unit) {
    val store = favourites()
    val trackIds = remember(rows) { rows.flatMap { row -> row.items.mapNotNull { it.trackId } }.distinct() }
    val hearts = remember(rows) {
        rows.flatMap { row ->
            if (row is QueueRow.Album) row.albumIds.map { Heart.Album to it } else listOfNotNull(row.items.first().trackId?.let { Heart.Track to it })
        }
    }
    var adding by remember { mutableStateOf(false) }
    val any = ids.isNotEmpty()
    fun then(action: () -> Unit) {
        action()
        done()
    }
    SelectionBarFrame(ids.size, done) {
        BarItem("Play Next", "next", KoanIcons.playNext, playNext != null) { playNext?.let(::then) }
        BarItem("Add to Playlist", "playlist", KoanIcons.playlist, trackIds.isNotEmpty()) { adding = true }
        BarItem("Favourite", "favourite", KoanIcons.favourite, hearts.isNotEmpty()) { then { favourite(store, hearts) } }
        BarItem("Remove", "remove", KoanIcons.remove, any, destructive = true) { then(remove) }
    }
    if (adding) AddToPlaylistSheet(listOf(TrackSet.Tracks(trackIds)), onAdded = done) { adding = false }
}

/**
 * A row's long-press menu. A track's: Play jumps to it, Remove takes it out,
 * then what the library offers for the track itself. A heading's acts on its
 * run, which may be only part of the record.
 */
@Composable
private fun QueueMenu(
    row: QueueRow,
    onDismiss: () -> Unit,
    remove: () -> Unit,
    addToPlaylist: (List<Long>) -> Unit,
    uncache: (CachedCopies) -> Unit,
) {
    val app = koanApp()
    val nav = LocalNavigator.current
    val heading = row is QueueRow.Album
    val trackIds = row.items.mapNotNull { it.trackId }
    val first = row.items.first()
    fun act(block: () -> Unit) {
        onDismiss()
        block()
    }
    KoanMenu(true, onDismissRequest = onDismiss) {
        KoanMenuItem("Play", KoanIcons.play) { act { app.player.play(first.queueItemId) } }
        KoanMenuItem(if (heading) "Remove Album" else "Remove", KoanIcons.remove, destructive = true) { act(remove) }
        if (trackIds.isNotEmpty()) TrackItems(row, trackIds, act = ::act, addToPlaylist = addToPlaylist, uncache = uncache)
        val albumId = first.albumId
        val trackId = first.trackId.takeIf { !heading }
        val credit = if (heading) first.albumArtistCredit else first.artistCredit
        val artistId = if (heading) first.albumArtistId else first.artistId
        if (albumId != null || artistId != null || creditedArtists(credit).isNotEmpty() || trackId != null) KoanDivider()
        if (albumId != null) {
            KoanMenuItem("Go to Album", KoanIcons.album) { act { nav.push(AlbumRoute(albumId, trackId)) } }
        }
        GoToArtists(credit, artistId, onDismiss)
        if (trackId != null) {
            val showInfo = LocalShowTrackInfo.current
            KoanMenuItem("Info…", KoanIcons.info) { act { showInfo(trackId) } }
        }
    }
}

/** What a row's menu offers for the library tracks behind it: playlists, hearts, sharing, downloads. */
@Composable
private fun TrackItems(
    row: QueueRow,
    trackIds: List<Long>,
    act: (() -> Unit) -> Unit,
    addToPlaylist: (List<Long>) -> Unit,
    uncache: (CachedCopies) -> Unit,
) {
    val app = koanApp()
    val signedIn = app.mirror.connection.collectAsStateWithLifecycle().value != null
    val store = favourites()
    val hearted by store.tracks.collectAsStateWithLifecycle()
    val heartedAlbums by store.albums.collectAsStateWithLifecycle()
    val heading = row is QueueRow.Album
    val first = row.items.first()
    KoanDivider()
    KoanMenuItem("Add to Playlist…", KoanIcons.playlist) { act { addToPlaylist(trackIds) } }
    KoanDivider()
    val trackId = first.trackId.takeIf { !heading }
    if (trackId != null) {
        val on = trackId in hearted
        KoanMenuItem(if (on) "Remove Favourite" else "Favourite Track", if (on) KoanIcons.favourited else KoanIcons.favourite) {
            act { store.toggleTrack(trackId) }
        }
    }
    // A run is grouped by its tags, so it can hold more than one edition: each is hearted.
    val albumIds = (row as? QueueRow.Album)?.albumIds.orEmpty()
    if (albumIds.isNotEmpty()) {
        val on = albumIds.all { it in heartedAlbums }
        KoanMenuItem(if (on) "Remove Favourite" else "Favourite Album", if (on) KoanIcons.favourited else KoanIcons.favourite) {
            act { favourite(store, albumIds.map { Heart.Album to it }) }
        }
    }
    if (signedIn) {
        val (title, name) = if (heading) "Share Album" to (row as QueueRow.Album).group.album else "Share" to first.title
        KoanMenuItem(title, KoanIcons.share) { act { app.share(name) { trackIds } } }
    }
    // Saving applies on disk or not: Save while some of it is not saved,
    // Unsave while some is. A track knows whether its file is here, so
    // removing is offered only then; a run is usually part of the way there.
    val marks by saved().marks.collectAsStateWithLifecycle()
    val ids = trackId?.let { listOf(it) } ?: trackIds
    val choices = SaveChoices.of(ids, marks.tracks)
    if (choices.save) {
        KoanMenuItem(if (trackId != null) "Offline" else "Offline All", KoanIcons.saved) { act { app.mirror.launch { downloadToCache(ids) } } }
    }
    if (choices.unsave) {
        KoanMenuItem("Unoffline", KoanIcons.savedPending) { act { app.mirror.launch { unpinDownloads(ids) } } }
    }
    if (trackId == null || first.onDisk) {
        KoanMenuItem(if (trackId != null) "Remove Cached File…" else "Remove Cached Files…", KoanIcons.clear) {
            val name = if (trackId != null) first.title else (row as? QueueRow.Album)?.group?.album
            act { uncache(CachedCopies(name, single = trackId != null) { ids }) }
        }
    }
}

/**
 * Undo beside the dice while the list's last edits are shuffles, taking them
 * back one at a time. Hidden from a tap until the count answers, so a second
 * tap cannot reach past the last shuffle to whatever edit came before; back
 * after a few seconds if it never does.
 */
@Composable
fun ShuffleUndoButton(shuffles: UInt, undo: () -> Unit) {
    var tappedAt by remember { mutableStateOf<UInt?>(null) }
    LaunchedEffect(shuffles) { tappedAt = null }
    // An undo that failed never moves the count: offer it again.
    LaunchedEffect(tappedAt) {
        if (tappedAt != null) {
            delay(3_000)
            tappedAt = null
        }
    }
    if (shuffles > 0u && tappedAt != shuffles) {
        KoanButton("Undo shuffle", { tappedAt = shuffles; undo() }, kind = KoanButtonKind.Icon, icon = KoanIcons.undo)
    }
}

/**
 * One removal, by identity, so a second one restarts the bar's time. It
 * carries when it happened, so a bar drawn again elsewhere (selecting starts
 * or ends) keeps the time it had left.
 */
class Removal(val what: String, val at: Long = SystemClock.uptimeMillis())

/**
 * "Removed X · Undo" along the foot of the queue for a few seconds after a
 * removal, taking it back through the engine's undo stack. Square on
 * `surface` with a top rule in the theme, no shadow.
 */
@Composable
fun UndoBar(removal: Removal, modifier: Modifier = Modifier, onTimeout: () -> Unit, onUndo: () -> Unit) {
    LaunchedEffect(removal) {
        delay(5_000 - (SystemClock.uptimeMillis() - removal.at))
        onTimeout()
    }
    Row(
        modifier.fillMaxWidth().koanSurface(KoanSurface.Surface).systemGround(true).koanRule(KoanEdge.Top)
            .padding(start = KoanSpace.l, end = KoanSpace.xs),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        KoanText("Removed ${removal.what}", Modifier.weight(1f), role = KoanType.Meta, maxLines = 1)
        KoanButton("Undo", onUndo)
    }
}
