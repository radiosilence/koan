package cc.blit.koan.ui.nowplaying

import cc.blit.koan.engine.Playhead
import cc.blit.koan.ffi.DspInfo
import cc.blit.koan.ffi.LyricLine
import cc.blit.koan.ffi.RepeatMode
import cc.blit.koan.ffi.StreamFormat
import org.junit.Assert.assertEquals
import org.junit.Test

class NowPlayingTest {
    private fun playhead(positionMs: Long, seek: Long?) = Playhead(positionMs, 240_000, true, 0, seek)

    /** A playhead from before the seek leaves the thumb standing, wherever it is; the first past the count takes it. */
    @Test
    fun aSeekIsAnsweredByTheCountAndNotThePosition() {
        assertEquals(false, playhead(60_000, 4).answers(4))
        assertEquals(true, playhead(12_000, 5).answers(4))
        assertEquals("a device that does not count", false, playhead(60_000, null).answers(4))
        assertEquals("nothing is waited for", false, playhead(60_000, 5).answers(null))
    }

    @Test
    fun aSecondReleaseWaitsPastTheFirstsAnswer() {
        assertEquals(4L, answerAfter(null, 4))
        assertEquals(5L, answerAfter(4, 4))
        assertEquals("the first already answered", 5L, answerAfter(4, 5))
        assertEquals(null, answerAfter(null, null))
    }

    private fun format(rate: UInt, depth: UShort?, out: UInt? = null, dsp: DspInfo? = null, codec: String = "flac", mixed: Boolean? = null) =
        StreamFormat(codec, rate, depth, null, 2u, out, mixed, dsp)

    @Test
    fun qualityBadge() {
        assertEquals("FLAC 24/96", quality(format(96_000u, 24u)))
        assertEquals("FLAC 16/44.1", quality(format(44_100u, 16u, out = 44_100u)))
        assertEquals("MP3 44.1 kHz", quality(format(44_100u, null, codec = "mp3")))
        assertEquals("FLAC 16/44.1 → 48 · EQ", quality(format(44_100u, 16u, out = 48_000u, dsp = DspInfo("p", true, null))))
    }

    @Test
    fun theMixerIsNamed() {
        val held = format(96_000u, 24u, out = 96_000u, mixed = false)
        assertEquals("FLAC 24/96" to true, quality(held) to bitPerfect(held))
        val resampled = format(44_100u, 24u, out = 48_000u, mixed = true)
        assertEquals("FLAC 24/44.1 → 48" to false, quality(resampled) to bitPerfect(resampled))
        val mixed = format(48_000u, 16u, out = 48_000u, mixed = true)
        assertEquals("FLAC 16/48 · mixed" to false, quality(mixed) to bitPerfect(mixed))
        val processed = format(48_000u, 16u, out = 48_000u, mixed = false, dsp = DspInfo("p", true, null))
        assertEquals("FLAC 16/48 · EQ" to false, quality(processed) to bitPerfect(processed))
        assertEquals(false, bitPerfect(format(48_000u, 16u, out = 48_000u)))
    }

    @Test
    fun repeatSteps() {
        assertEquals(RepeatMode.QUEUE, nextRepeat(RepeatMode.OFF))
        assertEquals(RepeatMode.ONE, nextRepeat(RepeatMode.QUEUE))
        assertEquals(RepeatMode.OFF, nextRepeat(RepeatMode.ONE))
    }

    @Test
    fun lyricLineAtPosition() {
        val lines = listOf(LyricLine(1.0, "a"), LyricLine(5.0, "b"), LyricLine(9.0, "c"))
        assertEquals(-1, lineAt(lines, 0.5))
        assertEquals(1, lineAt(lines, 5.0))
        assertEquals(2, lineAt(lines, 60.0))
    }

    @Test
    fun clockRunsPastAnHour() {
        assertEquals("3:05", clock(185_000))
        assertEquals("1:00:00", clock(3_600_000))
    }
}
