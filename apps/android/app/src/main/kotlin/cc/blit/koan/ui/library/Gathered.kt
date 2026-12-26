package cc.blit.koan.ui.library

import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.layout
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import cc.blit.koan.art.Art
import cc.blit.koan.ffi.Controversy
import cc.blit.koan.ffi.Picture
import cc.blit.koan.ffi.Review
import cc.blit.koan.ffi.quotation
import cc.blit.koan.ffi.reviewUrl
import cc.blit.koan.ffi.stars
import cc.blit.koan.ui.theme.KoanButton
import cc.blit.koan.ui.theme.KoanButtonKind
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanSectionHeader
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType

/** What the reviews open with: those quoted, and those that are a score. */
private const val QUOTES = 4
private const val SCORES = 6

/** Text longer than this opens clamped. */
private const val CLAMP = 160

/** Lays out past its parent's padding, `by` on either side, to the page's edges. */
fun Modifier.bleed(by: Dp) = layout { measurable, constraints ->
    val past = by.roundToPx()
    val width = constraints.maxWidth + past * 2
    val placeable = measurable.measure(constraints.copy(minWidth = width, maxWidth = width))
    layout(constraints.maxWidth, placeable.height) { placeable.place(-past, 0) }
}

/** The link that has a page's text looked up again, and what came of it. */
@Composable
fun LookAgainLink(state: LookAgain, onClick: () -> Unit) {
    if (state == LookAgain.Looking) return Looking("Looking again…")
    Row(horizontalArrangement = Arrangement.spacedBy(KoanSpace.s), verticalAlignment = Alignment.CenterVertically) {
        if (state == LookAgain.Failed) KoanText("No answer yet", role = KoanType.Fine, tone = KoanTone.Muted, appText = true)
        KoanButton("Look again", onClick, kind = KoanButtonKind.Link)
    }
}

/** A lookup under way. */
@Composable
fun Looking(words: String, modifier: Modifier = Modifier) {
    Row(modifier, horizontalArrangement = Arrangement.spacedBy(KoanSpace.s), verticalAlignment = Alignment.CenterVertically) {
        CircularProgressIndicator(Modifier.size(12.dp), color = KoanTheme.color(KoanTone.Muted), strokeWidth = 2.dp)
        KoanText(words, role = KoanType.Fine, tone = KoanTone.Muted, appText = true)
    }
}

/** "Greg Kot, 1997", or whichever of them is known. */
fun byline(review: Review): String? =
    listOfNotNull(review.author, review.publishedAt?.take(4)).joinToString(", ").ifEmpty { null }

/** What the press made of a record: a few quoted, as on a film's poster, then a list of scores. */
@Composable
fun Reviews(all: List<Review>, modifier: Modifier = Modifier) {
    if (all.isEmpty()) return
    var whole by rememberSaveable { mutableStateOf(false) }
    val (quoted, scored) = remember(all) { all.partition { it.excerpt != null } }
    val quotes = if (whole) quoted else quoted.take(QUOTES)
    val scores = if (whole) scored else scored.take(SCORES)
    val left = all.size - quotes.size - scores.size
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(KoanSpace.m)) {
        KoanSectionHeader("Reviews")
        quotes.forEach { review ->
            Column(Modifier.padding(bottom = KoanSpace.s), verticalArrangement = Arrangement.spacedBy(KoanSpace.xs)) {
                Verdict(review, KoanType.TitleSmall)
                review.excerpt?.let { words -> KoanText(remember(words) { quotation(words) }) }
                Credit(review)
            }
        }
        scores.forEach { review ->
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(KoanSpace.m), verticalAlignment = Alignment.CenterVertically) {
                Credit(review, Modifier.weight(1f))
                Verdict(review, KoanType.Control)
            }
        }
        if (left > 0) KoanButton("$left more", { whole = true }, kind = KoanButtonKind.Link)
    }
}

/** The score: in stars where it was printed so, else as it was printed. */
@Composable
private fun Verdict(review: Review, role: KoanType) {
    val rating = review.rating ?: return
    val score = remember(rating) { stars(rating) }
    if (score == null) return KoanText(rating, role = role, tone = KoanTone.Strong)
    val halves = score.halves.toInt()
    val of = score.of.toInt()
    val said = if (halves % 2 == 0) "${halves / 2}" else "${halves / 2}.5"
    Row(Modifier.clearAndSetSemantics { contentDescription = "$said of $of stars" }) {
        repeat(of) { i ->
            KoanIcon(
                when {
                    halves >= (i + 1) * 2 -> KoanIcons.starFilled
                    halves > i * 2 -> KoanIcons.starHalf
                    else -> KoanIcons.star
                },
                null,
                size = role.koan.fontSize,
                color = KoanTheme.color(KoanTone.Strong),
            )
        }
    }
}

/** Who said it: the publication, leading to the review where it is online, then the critic and the year. */
@Composable
private fun Credit(review: Review, modifier: Modifier = Modifier) {
    val uri = LocalUriHandler.current
    val url = remember(review.url) { reviewUrl(review.url) }
    FlowRow(modifier, horizontalArrangement = Arrangement.spacedBy(KoanSpace.s), itemVerticalAlignment = Alignment.CenterVertically) {
        if (url != null) {
            KoanButton(review.publication, { uri.openUri(url) }, kind = KoanButtonKind.Link)
        } else {
            KoanText(review.publication, role = KoanType.Control)
        }
        byline(review)?.let { KoanText(it, role = KoanType.Fine, tone = KoanTone.Muted) }
    }
}

/**
 * An artist's pictures in one row that scrolls sideways to the page's edges,
 * each cut square; a tap opens the viewer there, where it is whole. The one at
 * `apart`, already at the head of the page, is left to it.
 */
@Composable
fun Pictures(all: List<Picture>, apart: Int?, gutter: Dp, modifier: Modifier = Modifier, onOpen: (Int) -> Unit) {
    val shown = remember(all, apart) { all.withIndex().filter { it.index != apart } }
    if (shown.isEmpty()) return
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(KoanSpace.s)) {
        KoanSectionHeader("Pictures")
        LazyRow(
            Modifier.bleed(gutter),
            contentPadding = PaddingValues(horizontal = gutter),
            horizontalArrangement = Arrangement.spacedBy(KoanSpace.s),
        ) {
            itemsIndexed(shown, key = { _, it -> it.value.id }) { _, (at, picture) ->
                Cover(
                    Art.picture(picture.id),
                    Modifier
                        .size(150.dp)
                        .clickable(remember { MutableInteractionSource() }, indication = null, onClickLabel = "Show picture") { onOpen(at) },
                    description = "Picture ${at + 1} of ${all.size}, ${picture.credit}",
                )
            }
        }
    }
}

/** A heading that only repeats the section's says nothing. */
fun named(account: Controversy) = !account.heading.lowercase().startsWith("controvers")

/** What an artist or a record is held against, each account credited to whose page it is from. */
@Composable
fun Controversies(all: List<Controversy>, modifier: Modifier = Modifier) {
    if (all.isEmpty()) return
    val uri = LocalUriHandler.current
    var whole by rememberSaveable { mutableStateOf(false) }
    val long = { c: Controversy -> c.text.length > CLAMP || '\n' in c.text }
    Column(modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(KoanSpace.m)) {
        KoanSectionHeader("Controversies")
        all.forEach { account ->
            Column(verticalArrangement = Arrangement.spacedBy(KoanSpace.xs)) {
                if (named(account)) KoanText(account.heading, role = KoanType.Control)
                KoanText(
                    account.text.replace("\n", "\n\n"),
                    role = KoanType.Meta,
                    tone = KoanTone.Muted,
                    maxLines = if (whole || !long(account)) Int.MAX_VALUE else 4,
                )
                KoanButton("From ${account.source}", { uri.openUri(account.url) }, kind = KoanButtonKind.Link)
            }
        }
        if (!whole && all.any(long)) KoanButton("More", { whole = true }, kind = KoanButtonKind.Link)
    }
}
