package cc.blit.koan.ui

import cc.blit.koan.ffi.OutputWait
import cc.blit.koan.ffi.ServerStanding
import cc.blit.koan.ui.downloads.downloadLines
import cc.blit.koan.ui.downloads.eta
import cc.blit.koan.ui.settings.aheadLabel
import cc.blit.koan.ui.settings.aheadStops
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class StandingsTest {
    @Test fun theServerBannerSaysWhatIsWrong() {
        val nothingHere = "nothing here"
        val awaits = { why: String -> why == nothingHere }
        assertNull(serverMessage(ServerStanding.FINE, nothingHere, awaits))
        assertEquals("Signed out of your server", serverMessage(ServerStanding.SIGNED_OUT, null, awaits))
        assertEquals("Your server refused kōan's sign-in", serverMessage(ServerStanding.REFUSED, nothingHere, awaits))
        assertEquals("Can't reach your server. kōan keeps trying.", serverMessage(ServerStanding.UNREACHABLE, null, awaits))
        // A track's own failure is not the server's.
        assertEquals("Can't reach your server. kōan keeps trying.", serverMessage(ServerStanding.UNREACHABLE, "bad file", awaits))
        assertEquals(nothingHere, serverMessage(ServerStanding.UNREACHABLE, nothingHere, awaits))
    }

    @Test fun anOutputWaitedForIsNamed() {
        assertEquals("Waiting for Kitchen…", outputMessage(OutputWait(device = "Kitchen", stuck = false)))
        assertEquals(
            "Waiting for the system's output. An earlier attempt is still stuck.",
            outputMessage(OutputWait(device = null, stuck = true)),
        )
    }

    @Test fun theTimeLeftIsRough() {
        assertNull(eta(100u, 0u))
        assertEquals("40 s", eta(4_000u, 100u))
        assertEquals("2 min", eta(6_100u, 100u))
        assertEquals("1 h", eta(360_000u, 100u))
        assertEquals("1 h 20 min", eta(480_000u, 100u))
    }

    @Test fun nothingQueuedIsNoLines() = assertTrue(downloadLines(emptyList(), emptyList()).isEmpty())

    @Test fun aNumberSetByHandIsAmongTheStops() {
        assertEquals(11, aheadStops(null).size)
        assertEquals(aheadStops(null), aheadStops(25u))
        assertEquals(listOf(5u, 7u, 10u), aheadStops(7u).subList(4, 7))
        assertEquals(
            listOf("Playing track only", "1 track", "7 tracks", "Whole queue"),
            listOf(0u, 1u, 7u, UInt.MAX_VALUE).map(::aheadLabel),
        )
    }
}
