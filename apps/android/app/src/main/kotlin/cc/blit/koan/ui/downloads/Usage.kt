package cc.blit.koan.ui.downloads

import android.text.format.Formatter
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import cc.blit.koan.engine.attempt
import cc.blit.koan.ffi.CacheUsage
import cc.blit.koan.ui.koanApp
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType

/**
 * What the cache holds, by kind, read again whenever its size or the library
 * moves (saving and unsaving move files without changing the size); null
 * until the first read.
 */
@Composable
fun cacheUsage(): CacheUsage? {
    val app = koanApp()
    val used by app.mirror.cacheBytes.collectAsStateWithLifecycle()
    val library by app.mirror.library.collectAsStateWithLifecycle()
    val usage by produceState<CacheUsage?>(null, used, library) {
        value = attempt { app.mirror.engine().cacheUsage() }.getOrNull() ?: value
    }
    return usage
}

/**
 * The cache as one bar: what was saved, what was cached to play and the
 * covers, against the limit when there is one, with a key beneath. Saved
 * files never go; cached ones go when the cache needs the room.
 */
@Composable
fun UsageBar(usage: CacheUsage, modifier: Modifier = Modifier) {
    val context = LocalContext.current
    val size = { bytes: ULong -> Formatter.formatShortFileSize(context, bytes.toLong()) }
    val used = usage.pinned + usage.fetched + usage.artwork
    // A limit of nothing is no cache, not a cache over its limit.
    val limit = usage.limit?.takeIf { it > 0uL }
    val whole = maxOf(limit ?: used, used).takeIf { it > 0uL } ?: 1uL
    val saved = KoanTheme.color(KoanTone.Ink)
    val cached = KoanTheme.color(KoanTone.Muted)
    val covers = KoanTheme.look.accent
    val segments = listOf(saved to usage.pinned, cached to usage.fetched, covers to usage.artwork)

    Column(modifier, verticalArrangement = Arrangement.spacedBy(KoanSpace.s)) {
        KoanText(limit?.let { "${size(used)} of ${size(it)}" } ?: "${size(used)} on this device")
        Row(Modifier.fillMaxWidth().height(6.dp).background(KoanTheme.color(KoanTone.Rule))) {
            segments.filter { it.second > 0uL }.forEach { (colour, bytes) ->
                Box(Modifier.weight(bytes.toFloat() / whole.toFloat()).fillMaxHeight().background(colour))
            }
            val rest = whole - minOf(used, whole)
            if (rest > 0uL) Box(Modifier.weight(rest.toFloat() / whole.toFloat()))
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(KoanSpace.m)) {
            Key(saved, "offlined ${size(usage.pinned)}")
            Key(cached, "cached to play ${size(usage.fetched)}")
            Key(covers, "covers ${size(usage.artwork)}")
        }
    }
}

@Composable
private fun Key(colour: Color, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(8.dp).background(colour))
        Box(Modifier.width(KoanSpace.xs))
        KoanText(label, role = KoanType.Meta, tone = KoanTone.Muted)
    }
}
