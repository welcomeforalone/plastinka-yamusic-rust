package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import ru.plastinka.data.AlbumCard
import ru.plastinka.data.AlbumKind
import ru.plastinka.data.ArtistCard
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.PlaylistCard

class CaptionsTest {
    private fun album(kind: AlbumKind, year: Int?, artists: List<String>) = AlbumCard(
        "1", "Имя", null, year, kind, artists.map { ArtistRef(null, it) }, null, 5,
    )

    private fun playlist(count: Int, note: String? = null, owner: String? = null) =
        PlaylistCard(1, 2, "П", null, count, note = note, ownerName = owner)

    @Test
    fun pluralForms() {
        assertEquals("1 альбом", albumsCount(1))
        assertEquals("2 альбома", albumsCount(2))
        assertEquals("5 альбомов", albumsCount(5))
        assertEquals("11 альбомов", albumsCount(11))
        assertEquals("21 альбом", albumsCount(21))
        assertEquals("104 альбома", albumsCount(104))
        assertEquals("1 слушатель в месяц", listenersText(1))
        assertEquals("2 слушателя в месяц", listenersText(2))
        assertEquals("5 слушателей в месяц", listenersText(5))
        assertEquals("11 слушателей в месяц", listenersText(11))
        assertEquals("21 слушатель в месяц", listenersText(21))
        assertEquals("104 слушателя в месяц", listenersText(104))
        assertEquals("9999 слушателей в месяц", listenersText(9_999))
        assertEquals("12 тыс. слушателей в месяц", listenersText(12_000))
        assertEquals("21 тыс. слушателей в месяц", listenersText(21_000))
    }

    @Test
    fun compactNumberBounds() {
        assertEquals("0", compactNumber(0))
        assertEquals("980", compactNumber(980))
        assertEquals("9999", compactNumber(9_999))
        assertEquals("10 тыс.", compactNumber(10_000))
        assertEquals("999 тыс.", compactNumber(999_999))
        assertEquals("1 млн", compactNumber(1_000_000))
        assertEquals("2,1 млн", compactNumber(2_150_000))
        assertEquals("2 млн", compactNumber(2_000_000))
        assertEquals("99,9 млн", compactNumber(99_999_999))
        assertEquals("100 млн", compactNumber(100_000_000))
        assertEquals("123 млн", compactNumber(123_456_789))
    }

    @Test
    fun albumCaptionParts() {
        assertEquals("2020 · А, Б", albumCaption(album(AlbumKind.Album, 2020, listOf("А", "Б")), true))
        assertEquals("Сингл · 2021 · А", albumCaption(album(AlbumKind.Single, 2021, listOf("А")), true))
        assertEquals("Сборник · 2021", albumCaption(album(AlbumKind.Compilation, 2021, listOf("А")), false))
        assertEquals("Сингл", albumCaption(album(AlbumKind.Single, null, emptyList()), true))
        assertEquals("", albumCaption(album(AlbumKind.Album, null, emptyList()), true))
    }

    @Test
    fun playlistCaptionParts() {
        assertEquals("Автор · 5 треков", playlistCaption(playlist(5, owner = "Автор")))
        assertEquals("Заметка · 1 трек", playlistCaption(playlist(1, note = "Заметка", owner = "Автор")))
        assertEquals("Автор", playlistCaption(playlist(0, owner = "Автор")))
        assertEquals("3 трека", playlistCaption(playlist(3)))
        assertEquals("", playlistCaption(playlist(0)))
    }

    @Test
    fun artistNoteText() {
        assertEquals("21 трек", artistNote(ArtistCard("1", "А", null, 0, 21)))
        assertEquals("Исполнитель", artistNote(ArtistCard("1", "А", null, 0, 0)))
        assertEquals("Исполнитель", artistNote(ArtistCard("1", "А", null, 3)))
    }

    @Test
    fun albumHeader() {
        assertEquals("Альбом · 2020 · 12 треков · 45 мин", albumHeaderCaption(AlbumKind.Album, 2020, 12, 2_700_000))
        assertEquals("Сингл · 1 трек · 3 мин", albumHeaderCaption(AlbumKind.Single, null, 1, 200_000))
        assertEquals("Сборник · 1999", albumHeaderCaption(AlbumKind.Compilation, 1999, 0, 0))
        assertEquals("Альбом", albumHeaderCaption(AlbumKind.Album, null, 0, 0))
    }

    @Test
    fun artistStats() {
        val full = ArtistCard("1", "А", null, 16, 219)
        assertEquals(
            "219 треков · 16 альбомов · 2,1 млн слушателей в месяц",
            artistStatsText(full, 9, 2_150_000),
        )
        assertEquals("219 треков · 16 альбомов", artistStatsText(full, 9, null))
        assertEquals("9 альбомов", artistStatsText(ArtistCard("1", "А", null, 0), 9, null))
        assertEquals("", artistStatsText(ArtistCard("1", "А", null, 0, 0), 0, null))
        assertEquals("500 слушателей в месяц", artistStatsText(null, 0, 500))
    }

    @Test
    fun playlistStats() {
        assertEquals("3 трека · 10 мин", playlistStatsText(3, 600_000))
        org.junit.Assert.assertNull(playlistStatsText(0, 0))
    }
}
