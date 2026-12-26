package cc.blit.koan.ui.downloads

import androidx.compose.runtime.Composable
import cc.blit.koan.engine.EngineMirror
import cc.blit.koan.ffi.KoanEngine
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.playlists.ConfirmDialog
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMenuItem

/**
 * Saving for offline, unsaving, and throwing cached copies away. Saving
 * fetches what is not here and keeps what is, out of the cache's reach;
 * removing passes over what is not here, and unsaves what it removes.
 */
object Downloads {
    fun save(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { downloadToCache(it) } }

    fun unsave(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { unpinDownloads(it) } }

    fun remove(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { clearDownloads(it) } }
}

/** The cached copies a menu asked to remove: of one track or several, `name` being what to call them. */
data class CachedCopies(val name: String?, val single: Boolean, val trackIds: suspend KoanEngine.() -> List<Long>)

/** Asks before cached copies go. */
@Composable
fun RemoveCachedDialog(copies: CachedCopies, onDismiss: () -> Unit) {
    val mirror = koanApp().mirror
    ConfirmDialog(
        if (copies.single) "Remove cached file?" else "Remove cached files?",
        if (copies.single) {
            "The copy of “${copies.name}” on this device is deleted, and it is unofflined if it was offlined. It stays on the " +
                "server and is cached again when played."
        } else {
            "The copies of ${copies.name?.let { "“$it”" } ?: "these tracks"} cached on this device are deleted, and any of it " +
                "offlined is unofflined. They stay on the server and are cached again when played."
        },
        "Remove",
        onDismiss,
    ) { Downloads.remove(mirror, copies.trackIds) }
}

/**
 * A menu's save and cache items: Save while some of it is not saved, Unsave
 * while some is (`choices`), and Remove Cached Files. Removing is offered to
 * one track (`onDisk`) only when its file is on the device, and to a record,
 * a playlist or a selection (`onDisk = null`), which is usually partly there,
 * always.
 *
 * `trackIds` is resolved against the engine when an item is picked; `dismiss`
 * closes the menu. Removing is asked about first, by the page (`onRemove`),
 * since the question outlives the menu.
 */
@Composable
fun DownloadMenuItems(
    onDisk: Boolean?,
    choices: SaveChoices,
    dismiss: () -> Unit,
    onRemove: () -> Unit,
    trackIds: suspend KoanEngine.() -> List<Long>,
) {
    val mirror = koanApp().mirror
    if (choices.save) {
        KoanMenuItem(if (onDisk == null) "Offline All" else "Offline", KoanIcons.saved) {
            dismiss()
            Downloads.save(mirror, trackIds)
        }
    }
    if (choices.unsave) {
        KoanMenuItem("Unoffline", KoanIcons.savedPending) {
            dismiss()
            Downloads.unsave(mirror, trackIds)
        }
    }
    if (onDisk != false) {
        KoanMenuItem(if (onDisk == null) "Remove Cached Files…" else "Remove Cached File…", KoanIcons.clear) {
            dismiss()
            onRemove()
        }
    }
}
