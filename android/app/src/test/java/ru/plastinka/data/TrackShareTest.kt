package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TrackShareTest {
    private fun track(id: String, albumId: String?, title: String = "Песня", artists: List<String> = listOf("Артист")) =
        Track(id, title, artists.map { ArtistRef(null, it) }, albumId, "Диск", null, true, null)

    @Test
    fun urlWithAlbum() {
        assertEquals("https://music.yandex.ru/album/5/track/42", TrackShare.url(track("42", "5")))
    }

    @Test
    fun urlWithoutAlbum() {
        assertEquals("https://music.yandex.ru/track/42", TrackShare.url(track("42", null)))
    }

    @Test
    fun badAlbumIdFallsBackToTrackOnly() {
        assertEquals("https://music.yandex.ru/track/42", TrackShare.url(track("42", "a/../b")))
        assertEquals("https://music.yandex.ru/track/42", TrackShare.url(track("42", "")))
    }

    @Test
    fun uploadedTrackHasNoLink() {
        val uuid = "0b1d3c5e-1111-2222-3333-444455556666"
        assertNull(TrackShare.url(track(uuid, "5")))
        assertNull(TrackShare.sendText(track(uuid, "5")))
        assertNull(TrackShare.url(track("12?x=1", null)))
        assertNull(TrackShare.url(track("", null)))
    }

    @Test
    fun sendTextHasTitleAndLink() {
        assertEquals(
            "Артист — Песня\nhttps://music.yandex.ru/album/5/track/42",
            TrackShare.sendText(track("42", "5")),
        )
        assertEquals(
            "А, Б — Песня\nhttps://music.yandex.ru/track/7",
            TrackShare.sendText(track("7", null, artists = listOf("А", "Б"))),
        )
    }

    @Test
    fun copyNameFollowsPluginOnlyWhenOn() {
        val t = track("1", null)
        assertEquals("Песня — Артист", TrackShare.copyName(t, true, "{title} — {artist}"))
        // Плагин выключен: формат по умолчанию, свой формат не применяется.
        assertEquals("Артист — Песня", TrackShare.copyName(t, false, "{title} — {artist}"))
    }
}
