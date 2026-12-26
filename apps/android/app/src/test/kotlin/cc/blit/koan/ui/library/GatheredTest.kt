package cc.blit.koan.ui.library

import cc.blit.koan.ffi.Artist
import cc.blit.koan.ffi.CreditPart
import cc.blit.koan.ffi.Picture
import cc.blit.koan.ffi.Review
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class GatheredTest {
    private fun picture(id: Long, aspect: Float? = 1.5f, width: UInt? = 2000u) =
        Picture(id = id, width = width, aspect = aspect, heading = false, url = "https://p", credit = "")

    private fun pictures(n: Long) = (0 until n).map { picture(it) }

    private fun lights(vararg light: Double) = { id: Long -> Seen.Here(light[id.toInt()]) }

    private fun chosen(at: Int) = Across(at, chosen = true)

    @Test fun aWideAndLargePictureGoesAcrossThePage() {
        val tall = picture(1, aspect = 0.7f, width = 4000u)
        val none = listOf(tall, picture(2, width = 640u), picture(3, aspect = null, width = 4000u))
        assertNull(across(none, dark = true, patient = true, held = null) { Seen.Here(0.0) })
        val one = listOf(tall, picture(4, aspect = 1.8f, width = null))
        assertEquals(chosen(1), across(one, dark = true, patient = true, held = null) { Seen.Here(0.0) })
        assertNull(across(one, dark = true, patient = true, held = null) { Seen.Gone })
    }

    @Test fun thePictureAcrossThePageSuitsTheAppearance() {
        val all = pictures(4)
        // The first that suits, not the darkest or the lightest.
        val mixed = lights(0.4, 0.1, 0.02, 0.9)
        assertEquals(chosen(1), across(all, dark = true, patient = true, held = null, mixed))
        assertEquals(chosen(0), across(all, dark = false, patient = true, held = null, mixed))
        // Where none does, the nearest to it.
        assertEquals(chosen(2), across(all, dark = true, patient = true, held = null, lights(0.6, 0.5, 0.3, 0.9)))
        assertEquals(chosen(1), across(all, dark = false, patient = true, held = null, lights(0.01, 0.12, 0.05, 0.02)))
    }

    @Test fun aPictureStillComingIsWaitedForOnlySoLong() {
        val all = pictures(3)
        val late = { id: Long -> listOf(Seen.Gone, Seen.Coming, Seen.Here(0.05))[id.toInt()] }
        assertEquals(Across(1, chosen = false), across(all, dark = true, patient = true, held = null, late))
        assertEquals(chosen(2), across(all, dark = true, patient = false, held = null, late))
        assertEquals(chosen(2), across(all, dark = false, patient = false, held = null, late))
        // One that suits is taken whatever comes after it.
        assertEquals(chosen(0), across(all, dark = true, patient = true, held = null) { if (it == 0L) Seen.Here(0.05) else Seen.Coming })
        // With nothing to choose from yet the room is kept.
        assertEquals(Across(0, chosen = false), across(all, dark = true, patient = false, held = null) { Seen.Coming })
    }

    @Test fun thePictureHeldGivesWayOnlyToOneThatSuits() {
        val all = pictures(3)
        assertEquals(chosen(1), across(all, dark = true, patient = true, held = 1, lights(0.02, 0.05, 0.9)))
        val coming = { id: Long -> listOf(Seen.Coming, Seen.Here(0.5), Seen.Here(0.9))[id.toInt()] }
        assertEquals(chosen(2), across(all, dark = true, patient = true, held = 2, coming))
        assertEquals(chosen(0), across(all, dark = true, patient = false, held = 2, lights(0.02, 0.5, 0.9)))
        // One that is gone is no longer held.
        assertEquals(chosen(0), across(all, dark = true, patient = true, held = 2) { if (it == 2L) Seen.Gone else Seen.Here(0.05) })
    }

    @Test fun failuresHaveNoFurtherPicturesFetched() {
        val asked = mutableSetOf<Long>()
        assertNull(across(pictures(40), dark = true, patient = true, held = null) { asked += it; Seen.Gone })
        assertEquals(6, asked.size)
    }

    @Test fun aBylineIsWhatIsKnownOfIt() {
        fun by(author: String?, at: String?) =
            byline(Review(publication = "Q", url = "https://q", rating = null, author = author, publishedAt = at, excerpt = null))
        assertEquals("A, 1997", by("A", "1997-07"))
        assertEquals("1997", by(null, "1997"))
        assertEquals("A", by("A", null))
        assertNull(by(null, null))
    }

    @Test fun aHeadingStandsOverEachRunOfOneInitial() {
        val artists = listOf("Abba", "Air", "Björk", "Can").mapIndexed { i, name -> Artist(id = i.toLong(), name = name, sortName = null, albumCount = 1, trackCount = 1) }
        val lines = artistLines(artists) { it.name.take(1) }
        assertEquals(listOf("A" to 0, "B" to 2, "C" to 3), lines.filterIsInstance<ArtistLine.Initial>().map { it.initial to it.at })
        assertEquals(artists, lines.filterIsInstance<ArtistLine.Row>().map { it.artist })
        assertEquals(artists.map { ArtistLine.Row(it) }, artistLines(artists) { null })
    }

    @Test fun onAnArtistsOwnPageARecordNamesWhoElseItIsBy() {
        val eno = CreditPart("Brian Eno", 1)
        val byrne = CreditPart("David Byrne", 2)
        val joined = listOf(eno, CreditPart(" & ", null), byrne)
        assertEquals("David Byrne", creditBeside(joined, 1)?.text)
        assertEquals("Brian Eno", creditBeside(joined, 2)?.text)
        assertNull(creditBeside(listOf(eno), 1))
    }
}
