package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.Track

class TrackMenuTest {
    private fun track(vararg artists: ArtistRef, albumId: String? = "5") =
        Track("1", "Песня", artists.toList(), albumId, "Диск", null, true, null)

    @Test
    fun noLinkableArtistsGivesNoEntry() {
        assertTrue(artistMenuEntry(track()) is ArtistMenuEntry.None)
        // Исполнитель без номера открыть нельзя.
        assertTrue(artistMenuEntry(track(ArtistRef(null, "Без номера"))) is ArtistMenuEntry.None)
    }

    @Test
    fun singleArtistOpensPageDirectly() {
        val entry = artistMenuEntry(track(ArtistRef("42", "Один"), ArtistRef(null, "Без номера")))
        assertTrue(entry is ArtistMenuEntry.Single)
        val route = (entry as ArtistMenuEntry.Single).route as CollectionRoute.Artist
        assertEquals("42", route.id)
        assertEquals("Один", entry.artist.name)
    }

    @Test
    fun severalArtistsOpenSheet() {
        val entry = artistMenuEntry(track(ArtistRef("1", "А"), ArtistRef("2", "Б")))
        assertTrue(entry is ArtistMenuEntry.Many)
    }

    @Test
    fun albumRouteNeedsNumericId() {
        assertTrue(albumRouteOf(track(albumId = "5")) is CollectionRoute.Album)
        assertEquals(null, albumRouteOf(track(albumId = null)))
        assertEquals(null, albumRouteOf(track(albumId = "abc")))
    }
}
