package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.LyricLine
import ru.plastinka.data.Lyrics
import ru.plastinka.data.LyricsSource
import ru.plastinka.data.Track
import ru.plastinka.data.TrackDetails

class TrackMenuEntriesTest {
    private fun track(
        id: String = "42",
        albumId: String? = "5",
        artists: List<ArtistRef> = listOf(ArtistRef("7", "Артист")),
    ) = Track(id, "Песня", artists, albumId, "Диск", 185_000, true, null)

    private fun input(
        track: Track = track(),
        canNavigate: Boolean = true,
        signedIn: Boolean = true,
        queueable: Boolean = true,
        fck: Boolean = false,
        label: String? = null,
    ) = MenuInput(track, canNavigate, signedIn, queueable, fck, label)

    private fun actions(i: MenuInput) = menuEntries(i).map { it.action }

    @Test
    fun fullMenuOrder() {
        assertEquals(
            listOf(
                MenuAction.PlayNext, MenuAction.AddToQueue, MenuAction.WaveByTrack, MenuAction.AddToPlaylist,
                MenuAction.SaveFile, MenuAction.ShowLyrics, MenuAction.GoAlbum, MenuAction.GoArtist, MenuAction.About, MenuAction.Report,
            ),
            actions(input()),
        )
    }

    @Test
    fun tilesWithAndWithoutPlus() {
        assertEquals(
            listOf(MenuTile.Like, MenuTile.Dislike, MenuTile.Share, MenuTile.Download),
            menuTiles(input()),
        )
        assertEquals(listOf(MenuTile.Like, MenuTile.Share), menuTiles(input(signedIn = false)))
    }

    @Test
    fun storedTrackCanBeRemovedWithoutNetwork() {
        val offline = MenuInput(track(), true, false, true, false, null, stored = true)
        assertTrue(MenuTile.Download in menuTiles(offline))
        assertFalse(MenuAction.SaveFile in actions(offline))
    }

    @Test
    fun listenedCopyIsPinnedByTheTileAndRemovedFromTheList() {
        fun copy(signedIn: Boolean, playedOnly: Boolean) =
            MenuInput(track(), true, signedIn, true, false, null, stored = true, playedOnly = playedOnly)
        val listened = copy(signedIn = true, playedOnly = true)
        assertFalse(listened.tileRemoves)
        assertTrue(MenuAction.RemoveDownloaded in actions(listened))
        // Скачанное вручную или по лайку и любая копия без сети: удаляет сама плитка.
        for (input in listOf(copy(signedIn = true, playedOnly = false), copy(signedIn = false, playedOnly = true))) {
            assertTrue(input.tileRemoves)
            assertFalse(MenuAction.RemoveDownloaded in actions(input))
        }
    }

    @Test
    fun uploadedTrackHasNoDislikeWaveOrPlaylist() {
        val uuid = track(id = "0b1d3c5e-1111-2222-3333-444455556666")
        assertFalse(MenuTile.Dislike in menuTiles(input(uuid)))
        val acts = actions(input(uuid))
        assertFalse(MenuAction.WaveByTrack in acts)
        assertFalse(MenuAction.AddToPlaylist in acts)
        assertTrue(MenuAction.PlayNext in acts)
    }

    @Test
    fun unavailableTrackHidesQueueAndWave() {
        val acts = actions(input(queueable = false))
        assertFalse(MenuAction.PlayNext in acts)
        assertFalse(MenuAction.AddToQueue in acts)
        assertFalse(MenuAction.WaveByTrack in acts)
        assertTrue(MenuAction.ShowLyrics in acts)
        assertTrue(MenuAction.About in acts)
    }

    @Test
    fun noNavigationHidesRoutes() {
        val acts = actions(input(canNavigate = false))
        assertFalse(MenuAction.GoAlbum in acts)
        assertFalse(MenuAction.GoArtist in acts)
    }

    @Test
    fun severalArtistsGiveSheetEntry() {
        val many = track(artists = listOf(ArtistRef("1", "А"), ArtistRef("2", "Б")))
        val entry = menuEntries(input(many)).first { it.action == MenuAction.GoArtists }
        assertEquals("К исполнителю…", entry.title)
        val single = menuEntries(input()).first { it.action == MenuAction.GoArtist }
        assertEquals("К исполнителю: Артист", single.title)
    }

    @Test
    fun fckCensorRowsAndClear() {
        val withRows = menuEntries(input(fck = true, label = "из списка"))
        val tail = withRows.map { it.action }.takeLast(4)
        assertEquals(
            listOf(MenuAction.ReplaceWith, MenuAction.PickFile, MenuAction.ClearReplacement, MenuAction.Report),
            tail,
        )
        assertEquals("Убрать замену (из списка)", withRows.first { it.action == MenuAction.ClearReplacement }.title)
        assertFalse(MenuAction.ClearReplacement in actions(input(fck = true)))
        assertFalse(MenuAction.ReplaceWith in actions(input(fck = false, label = "x")))
    }

    @Test
    fun aboutRowsHideUnknownAndShowDetails() {
        val rows = aboutRows(track(), null).toMap()
        assertEquals("3:05", rows["Длительность"])
        assertEquals("42", rows["Номер трека"])
        assertFalse(rows.containsKey("Год"))
        assertFalse(rows.containsKey("Содержание"))
        val full = aboutRows(track(), TrackDetails(2019, "rusrap", "Лейбл")).toMap()
        assertEquals("2019", full["Год"])
        assertEquals("rusrap", full["Жанр"])
        assertEquals("Лейбл", full["Лейбл"])
    }

    @Test
    fun explicitShowsMark() {
        val explicit = track().copy(explicit = true)
        assertTrue(aboutRows(explicit, null).any { it.first == "Содержание" })
    }

    @Test
    fun plainLyricsFallsBackToSyncedLines() {
        val plain = Lyrics(LyricsSource.Yandex, null, "Строка 1\nСтрока 2")
        assertEquals("Строка 1\nСтрока 2", lyricsPlainText(plain))
        val synced = Lyrics(LyricsSource.LrcLib, listOf(LyricLine(0, "Раз"), LyricLine(1000, ""), LyricLine(2000, "Два")), null)
        assertEquals("Раз\n\nДва", lyricsPlainText(synced))
    }
}
