package cc.blit.koan.ui.downloads

import androidx.compose.runtime.Composable
import cc.blit.koan.engine.EngineMirror
import cc.blit.koan.ffi.KoanEngine
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMenuItem

/**
 * Pinning for offline, unpinning, and throwing the copies away. Pinning
 * fetches what is not here and keeps what is; removing passes over what is
 * not here.
 */
object Downloads {
    fun fetch(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { downloadToCache(it) } }

    fun unpin(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { unpinDownloads(it) } }

    fun remove(mirror: EngineMirror, trackIds: suspend KoanEngine.() -> List<Long>) =
        mirror.launch { trackIds().takeIf { it.isNotEmpty() }?.let { clearDownloads(it) } }
}

/**
 * A menu's download items, offered according to what is here. Pin and unpin
 * apply whether the bytes are here or not; removing is offered to one track
 * (`onDisk`) only when its bytes are on the device, and to a record, a
 * playlist or a selection (`onDisk = null`), which is usually partly there,
 * always.
 *
 * `trackIds` is resolved against the engine when an item is picked; `dismiss`
 * closes the menu.
 */
@Composable
fun DownloadMenuItems(onDisk: Boolean?, dismiss: () -> Unit, trackIds: suspend KoanEngine.() -> List<Long>) {
    val mirror = koanApp().mirror
    KoanMenuItem(if (onDisk == null) "Pin All to Device" else "Pin to Device", KoanIcons.downloads) {
        dismiss()
        Downloads.fetch(mirror, trackIds)
    }
    KoanMenuItem("Unpin", KoanIcons.downloads) {
        dismiss()
        Downloads.unpin(mirror, trackIds)
    }
    if (onDisk != false) {
        KoanMenuItem(if (onDisk == null) "Remove Downloads" else "Remove Download", KoanIcons.clear) {
            dismiss()
            Downloads.remove(mirror, trackIds)
        }
    }
}
