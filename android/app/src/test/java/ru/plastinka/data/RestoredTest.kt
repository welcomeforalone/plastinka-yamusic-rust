package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Удалённое из Яндекса, которое знает список (образец — тесты `src/plugins/restored.rs`). */
class RestoredTest {
    private val list = CensorList.parse(
        """
        {"sources": [{
          "tracks": {
            "600000001000001": {"title": "Бургер", "artists": [{"id": 5330511, "name": "Слава КПСС"}]},
            "600000001000002": {"title": "Слайм", "artists": [{"id": 5330511, "name": "Слава КПСС"}],
              "coverUri": "raw.githubusercontent.com/fcensor-data/x/covers/2.jpg"},
            "600000001000003": {"title": "Без звука", "artists": [{"id": 5330511, "name": "Слава КПСС"}]},
            "77": {"lyrics": {"x": 1}}
          },
          "albums": {
            "2000000001": {"title": "SLIME", "releaseDate": "2019-02-01T00:00:00+03:00",
              "coverUri": "raw.githubusercontent.com/fcensor-data/x/covers/1.jpg",
              "volumes": [[{"id": 600000001000002}, {"id": 600000001000001}]]},
            "2000000002": {"volumes": [[{"id": 5}]]}
          },
          "artists": {"5330511": {"__fckCensor": {"popular": [600000001000002]}}},
          "tracksStorages": [{"urlTemplate": "https://example.invalid/%%",
            "trackIds": [{"id": 600000001000001, "durationMs": 116000}, 600000001000002]}]
        }]}
        """.trimIndent(),
    )

    private val artist = "5330511"
    private val burger = "600000001000001"
    private val slime = "600000001000002"

    private fun card(tracks: Int = 0) = ArtistCard(artist, "Слава КПСС", null, 0, tracks)

    @Test
    fun onlyListNumbersAreOwn() {
        assertTrue(ownTrack(burger))
        assertTrue(ownTrack("600000000000000"))
        assertFalse(ownTrack("599999999999999"))
        assertFalse(ownTrack("5330511"))
        assertFalse(ownTrack("a1b2-c3"))
    }

    @Test
    fun listedTrackNeedsTitleArtistsAndSound() {
        val track = list.listedTrack(burger)
        assertEquals("Бургер", track?.sourceTitle)
        assertEquals("SLIME", track?.albumTitle)
        assertEquals(116_000L, track?.durationMs)
        assertEquals(false, track?.available)
        assertEquals("raw.githubusercontent.com/fcensor-data/x/covers/1.jpg", track?.sourceCoverUri)
        assertNull(list.listedTrack("600000001000003"))
        assertNull(list.listedTrack("77"))
        assertFalse("77" in list.tracks)
    }

    @Test
    fun deletedArtistGetsTracksAndAlbumsBack() {
        val page = list.restoreArtist(ArtistDetails(card(), emptyList(), emptyList(), null))
        // Популярный из списка — первым.
        assertEquals(listOf(slime, burger), page.popular.map { it.id })
        assertEquals(listOf("2000000001"), page.albums.map { it.id })
        assertEquals(2, page.card.tracksCount)
        assertEquals(1, page.card.albumsCount)
        assertEquals("raw.githubusercontent.com/fcensor-data/x/covers/1.jpg", page.card.coverUri)
        assertEquals(page, list.restoreArtist(page))
    }

    @Test
    fun allTracksTotalGrowsOnEveryPage() {
        val empty = ArtistTracksPage(emptyList(), 10, 0)
        val first = list.restoreArtistTracks(artist, 0, empty)
        assertEquals(12, first.total)
        assertEquals(2, first.tracks.size)
        val second = list.restoreArtistTracks(artist, 1, empty)
        assertEquals(12, second.total)
        assertTrue(second.tracks.isEmpty())
    }

    @Test
    fun searchFindsWhatYandexLost() {
        val found = list.restoreSearch(SearchKind.All, "слава кпсс", SearchResult())
        assertEquals(artist, (found.best as? SearchBest.ArtistHit)?.card?.id)
        assertEquals(listOf(burger, slime), found.tracks.map { it.id })
        assertEquals(listOf("2000000001"), found.albums.map { it.id })
        assertEquals(1, found.artists.first().albumsCount)
        val exact = list.restoreSearch(SearchKind.Track, "Слайм", SearchResult())
        assertEquals(listOf(slime), exact.tracks.map { it.id })
        assertEquals(exact, list.restoreSearch(SearchKind.Track, "Слайм", exact))
        assertEquals(SearchResult(), list.restoreSearch(SearchKind.Playlist, "Слайм", SearchResult()))
    }

    @Test
    fun deletedAlbumIsBuiltFromTheList() {
        val album = list.listedAlbum("2000000001")
        assertEquals("SLIME", album?.sourceTitle)
        assertEquals(2019, album?.year)
        assertEquals(artist, album?.sourceArtists?.first()?.id)
        assertEquals(AlbumKind.Album, album?.kind)
        assertNull(list.listedAlbum("2000000002"))
        val tracks = list.inOrder(listOf(slime, "9", burger), emptyList())
        assertEquals(listOf(slime, burger), tracks.map { it.id })
    }

    @Test
    fun listCoversKeepTheirAddress() {
        assertEquals(
            "https://raw.githubusercontent.com/fcensor-data/x/covers/1.jpg",
            imageUrl("raw.githubusercontent.com/fcensor-data/x/covers/1.jpg", "100x100"),
        )
        // Путь не выводит в чужой репозиторий.
        assertNull(imageUrl("raw.githubusercontent.com/fcensor-data/../evil/x.jpg", "100x100"))
        assertNull(imageUrl("raw.githubusercontent.com/fcensor-data/%2e%2e/evil/x.jpg", "100x100"))
        assertNull(imageUrl("raw.githubusercontent.com/other/x.jpg", "100x100"))
    }

    @Test
    fun newListAddress() {
        assertTrue(ru.plastinka.data.FckCensor.LIST_URL.contains("/fcensor-data/FkCensorData/"))
    }
}
