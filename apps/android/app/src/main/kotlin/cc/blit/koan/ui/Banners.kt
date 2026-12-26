package cc.blit.koan.ui

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.expandVertically
import androidx.compose.animation.shrinkVertically
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import cc.blit.koan.ffi.OutputWait
import cc.blit.koan.ffi.ServerStanding
import cc.blit.koan.ffi.awaitsServer
import cc.blit.koan.ui.theme.KoanButton
import cc.blit.koan.ui.theme.KoanButtonKind
import cc.blit.koan.ui.theme.KoanEdge
import cc.blit.koan.ui.theme.KoanIcon
import cc.blit.koan.ui.theme.KoanIcons
import cc.blit.koan.ui.theme.KoanMotion
import cc.blit.koan.ui.theme.KoanSpace
import cc.blit.koan.ui.theme.KoanTheme
import cc.blit.koan.ui.theme.KoanText
import cc.blit.koan.ui.theme.KoanTone
import cc.blit.koan.ui.theme.KoanType
import cc.blit.koan.ui.theme.LocalKoanTokens
import cc.blit.koan.ui.theme.koanRule
import cc.blit.koan.ui.theme.koanSurface

/** Something wrong for as long as it holds, and what can be done about it. */
data class Standing(val message: String, val icon: Int, val tone: KoanTone, val actions: List<Pair<String, () -> Unit>>)

/**
 * What the server banner says; `null` where nothing is wrong, or offline is by
 * choice. Out of reach with nothing here to play, the engine's reason for that
 * takes the place of the plain message; any other reason a track did not start
 * is not the server's.
 */
fun serverMessage(standing: ServerStanding, why: String?, awaitsServer: (String) -> Boolean): String? = when (standing) {
    ServerStanding.FINE -> null
    ServerStanding.SIGNED_OUT -> "Signed out of your server"
    ServerStanding.REFUSED -> "Your server refused kōan's sign-in"
    ServerStanding.UNREACHABLE -> why?.takeIf(awaitsServer) ?: "Can't reach your server. kōan keeps trying."
}

/** An output the player is still waiting for; asking again is refused while an earlier attempt is stuck. */
fun outputMessage(wait: OutputWait): String {
    val device = wait.device ?: "the system's output"
    return if (wait.stuck) "Waiting for $device. An earlier attempt is still stuck." else "Waiting for $device…"
}

/** The server this device cannot use and the output it still waits for, across the top of every page while either holds. */
@Composable
fun StandingBanners(onSignIn: () -> Unit, onServer: () -> Unit) {
    val app = koanApp()
    val connection by app.mirror.connection.collectAsStateWithLifecycle()
    val now by app.mirror.nowPlaying.collectAsStateWithLifecycle()
    val standing = connection?.standing ?: ServerStanding.FINE
    val server = serverMessage(standing, now?.startFailure, ::awaitsServer)?.let { message ->
        when (standing) {
            ServerStanding.UNREACHABLE ->
                Standing(message, KoanIcons.offline, KoanTone.Bad, listOf("Work offline" to { app.mirror.launch { setOffline(true) } }))
            // Still signed in as far as this device goes, so signing out comes first.
            ServerStanding.REFUSED -> Standing(message, KoanIcons.warning, KoanTone.Bad, listOf("Server settings" to onServer))
            else -> Standing(message, KoanIcons.warning, KoanTone.Bad, listOf("Sign in" to onSignIn))
        }
    }
    val output = now?.outputWait?.let { wait ->
        Standing(
            outputMessage(wait),
            KoanIcons.speaker,
            KoanTone.Muted,
            listOfNotNull(
                ("Retry" to { app.mirror.launch { retryOutputOpen() } }).takeIf { !wait.stuck },
                "Cancel" to { app.mirror.launch { cancelOutputOpen() } },
            ),
        )
    }
    Column {
        StandingBanner(server)
        StandingBanner(output)
    }
}

@Composable
private fun StandingBanner(standing: Standing?) {
    // What was showing, while it goes.
    var last by remember { mutableStateOf(standing) }
    if (standing != null) last = standing
    AnimatedVisibility(standing != null, enter = expandVertically(KoanMotion.settle()), exit = shrinkVertically(KoanMotion.settle())) {
        val shown = standing ?: last ?: return@AnimatedVisibility
        Row(
            Modifier
                .fillMaxWidth()
                .koanSurface()
                .koanRule(KoanEdge.Bottom)
                .padding(start = LocalKoanTokens.current.gutter, end = KoanSpace.s)
                .semantics { liveRegion = LiveRegionMode.Polite },
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(KoanSpace.s),
        ) {
            KoanIcon(shown.icon, null, color = KoanTheme.color(shown.tone))
            KoanText(shown.message, Modifier.weight(1f).padding(vertical = KoanSpace.m), role = KoanType.Meta, tone = shown.tone)
            shown.actions.forEach { (label, act) -> KoanButton(label, act, kind = KoanButtonKind.Text) }
        }
    }
}
