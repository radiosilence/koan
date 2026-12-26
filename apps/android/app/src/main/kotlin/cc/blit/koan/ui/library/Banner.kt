package cc.blit.koan.ui.library

import android.graphics.Bitmap
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxScope
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.BiasAlignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.luminance
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.coerceAtLeast
import androidx.compose.ui.unit.coerceAtMost
import androidx.compose.ui.unit.dp
import cc.blit.koan.art.Art
import cc.blit.koan.ffi.Picture
import cc.blit.koan.ui.theme.KoanMotion
import cc.blit.koan.ui.theme.KoanOnPicture
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanTheme
import coil3.compose.AsyncImage
import kotlin.math.pow
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/** How many pictures an artist's page fetches to choose the one across it. */
private const val CONSIDERED = 6

/** How long a picture still coming is waited for before one listed after it is taken. */
private val CHOOSING = 2.seconds

/** What is known of a picture that may go across a page. */
sealed interface Seen {
    data object Coming : Seen

    /** Here, `light` as a whole from 0 to 1, and `foot` where a header stands on it. */
    data class Here(val light: Double, val foot: Double = light) : Seen

    data object Gone : Seen
}

/** The picture across the top of a page: its place among the artist's; not `chosen` while its room alone is kept. */
data class Across(val at: Int, val chosen: Boolean)

/** Whether something this light is dark enough to be drawn on in white. */
fun readsDark(light: Double) = light < 0.18

/** The pictures the one across the page is chosen from: wide enough not to be cut to a slice, and large. */
fun considered(all: List<Picture>) =
    all.withIndex().filter { (_, p) -> (p.aspect ?: 0f) >= 1.3f && (p.width?.toInt() ?: Int.MAX_VALUE) >= 1000 }.take(CONSIDERED)

/**
 * The first of the artist's pictures that suits the appearance, `dark` or
 * light, or where none does the nearest to it. While `patient`, one still
 * coming is waited for before any after it is taken. The one `held` across the
 * page already gives way only to one that suits where it does not.
 */
fun across(all: List<Picture>, dark: Boolean, patient: Boolean, held: Long?, seen: (Long) -> Seen): Across? {
    val suits = { s: Seen -> s is Seen.Here && readsDark(s.light) == dark }
    val holding = all.indexOfFirst { it.id == held }.takeIf { it >= 0 && seen(all[it].id) != Seen.Gone }
    if (holding != null) {
        val s = seen(all[holding].id)
        if (s == Seen.Coming || suits(s)) return Across(holding, true)
    }
    val wide = considered(all).map { (at, p) -> at to seen(p.id) }.filter { it.second != Seen.Gone }
    for ((at, s) in wide) {
        if (suits(s)) return Across(at, true)
        if (s == Seen.Coming && patient && holding == null) return Across(at, false)
    }
    val here = wide.mapNotNull { (at, s) -> (s as? Seen.Here)?.let { at to it.light } }
    val nearest = if (dark) here.minByOrNull { it.second } else here.maxByOrNull { it.second }
    return (holding ?: nearest?.first)?.let { Across(it, true) } ?: wide.firstOrNull()?.let { Across(it.first, false) }
}

/** How light `picture` is below `from` of its height: the mean of lightness as it is seen, so a few bright lamps do not make a dark stage light. */
private fun lightness(picture: Bitmap, from: Double = 0.0): Double {
    val columns = 24
    val lines = 12
    var sum = 0.0
    for (line in 0 until lines) {
        for (column in 0 until columns) {
            val x = ((column + 0.5) / columns * picture.width).toInt()
            val y = ((from + (1 - from) * (line + 0.5) / lines) * picture.height).toInt()
            sum += Color(picture.getPixel(x, y)).luminance().toDouble().pow(1 / 2.2)
        }
    }
    return (sum / (columns * lines)).pow(2.2)
}

/** An artist's banner: which picture, and whether what stands on it is drawn as on a dark one. */
data class Banner(val across: Across, val dark: Boolean)

/** Chooses the picture across an artist's page, fetching the few it may be. */
@Composable
fun rememberBanner(pictures: List<Picture>): Banner? {
    val context = LocalContext.current
    val dark = KoanTheme.look.dark
    val seen = remember { mutableStateMapOf<Long, Seen>() }
    var held by rememberSaveable { mutableStateOf<Long?>(null) }
    var patient by remember { mutableStateOf(true) }
    LaunchedEffect(pictures) {
        for ((_, picture) in considered(pictures)) {
            if (seen[picture.id].let { it != null && it != Seen.Coming }) continue
            launch {
                val bitmap = try {
                    // Whole only where there is no small one.
                    sleeve(context, Art.picture(picture.id)) ?: sleeve(context, Art.picture(picture.id, whole = true))
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                }
                seen[picture.id] = if (bitmap == null) {
                    Seen.Gone
                } else {
                    withContext(Dispatchers.Default) { Seen.Here(lightness(bitmap), lightness(bitmap, from = 0.55)) }
                }
            }
        }
    }
    LaunchedEffect(pictures.isEmpty()) {
        if (pictures.isEmpty()) return@LaunchedEffect
        delay(CHOOSING)
        patient = false
    }
    val across = across(pictures, dark, patient, held) { seen[it] ?: Seen.Coming } ?: return null
    val id = pictures[across.at].id
    LaunchedEffect(across) { if (across.chosen) held = id }
    val foot = (seen[id] as? Seen.Here)?.foot
    return Banner(across, foot?.let(::readsDark) ?: dark)
}

/** The room a banner takes on a page `width` wide and `height` tall: never so much that the page under it is out of sight. */
fun bannerRoom(width: Dp, height: Dp) = (width * 0.7f).coerceAtMost(height * 0.45f).coerceAtLeast(160.dp)

/**
 * A picture across the top of a page, `header` at its foot, drawn light on a
 * dark picture and dark on a light one. It comes up over the ground once it
 * lands; `room` is held for it meanwhile. `bar` is the page's bar over it.
 */
@Composable
fun BannerHeader(banner: Banner, picture: Picture, room: Dp, bar: Dp, onOpen: () -> Unit, header: @Composable BoxScope.() -> Unit) {
    val shown by animateFloatAsState(if (banner.across.chosen) 1f else 0f, KoanMotion.settle(), label = "banner")
    KoanOnPicture(if (banner.across.chosen) banner.dark else KoanTheme.look.dark) {
        val ground = KoanTheme.metric(KoanTheme.colors.bg, MaterialTheme.colorScheme.background)
        Box(
            Modifier
                .fillMaxWidth()
                .heightIn(min = room)
                .clickable(remember { MutableInteractionSource() }, indication = null, onClickLabel = "Show pictures, ${picture.credit}", onClick = onOpen),
            contentAlignment = Alignment.BottomStart,
        ) {
            if (banner.across.chosen) {
                // What is cut goes from the foot more than the head, where the faces are.
                val place = BiasAlignment(0f, -0.8f)
                for (whole in listOf(false, true)) {
                    AsyncImage(
                        Art.picture(picture.id, whole),
                        null,
                        Modifier.matchParentSize().alpha(shown),
                        alignment = place,
                        contentScale = ContentScale.Crop,
                    )
                }
                // The bar's buttons and the header read on whatever is behind them.
                Box(
                    Modifier.align(Alignment.TopCenter).fillMaxWidth().height(bar + KoanSpace.xxl)
                        .background(Brush.verticalGradient(listOf(ground.copy(alpha = SHADE), Color.Transparent))),
                )
            }
            Box(
                Modifier
                    .fillMaxWidth()
                    .padding(top = bar)
                    .then(
                        if (banner.across.chosen) {
                            Modifier.background(Brush.verticalGradient(0f to ground.copy(alpha = 0f), 0.5f to ground.copy(alpha = SHADE)))
                        } else {
                            Modifier
                        },
                    )
                    .padding(top = KoanSpace.xxl),
                content = header,
            )
        }
    }
}

/** How much of the ground the shade over a picture is, behind what stands on it. */
private const val SHADE = 0.55f
