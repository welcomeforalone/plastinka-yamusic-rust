package ru.plastinka.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.LyricsHint
import ru.plastinka.data.Loudness
import ru.plastinka.data.Track
import ru.plastinka.data.VibeColors

class QueueSnapshotTest {
    @get:Rule
    val tmp = TemporaryFolder()

    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private fun tracks(n: Int) = List(n) { track("t$it") }

    private fun window(
        list: List<Track>,
        index: Int,
        isWave: Boolean = false,
        wave: WaveSnap? = null,
    ) = QueueSnapshotStore.windowed(list, index, 5_000, "Заголовок", HistoryContext.Wave, isWave, wave)

    @Test
    fun roundTripKeepsEverything() {
        val rich = Track(
            id = "1:2",
            sourceTitle = "Название",
            sourceArtists = listOf(ArtistRef("7", "Исполнитель"), ArtistRef(null, "Без номера")),
            albumId = "9",
            albumTitle = "Альбом",
            durationMs = 215_000,
            available = false,
            sourceCoverUri = "avatars.yandex.net/get-music-content/1/%%",
            vibe = VibeColors("#aabbcc", null, 120.5),
            loudness = Loudness(-9.5, -0.5),
            explicit = true,
            clean = false,
            version = "Live",
            lyrics = LyricsHint(synced = true, text = false),
        )
        val snap = QueueSnapshot(
            tracks = listOf(track("a"), rich),
            index = 1,
            positionMs = 42_000,
            title = "Моя волна",
            context = HistoryContext.Playlist("100", "3", "Плейлист"),
            isWave = true,
            wave = WaveSnap("sess", "batch", "from"),
        )
        val back = QueueSnapshotStore.decode(QueueSnapshotStore.encode(snap))
        assertEquals(snap, back)
    }

    @Test
    fun allContextsSurvive() {
        val contexts = listOf(
            HistoryContext.Album("1", "A"), HistoryContext.Artist("2", "B"),
            HistoryContext.Playlist("3", "4", "C"), HistoryContext.Wave, HistoryContext.Liked,
            HistoryContext.History, HistoryContext.Other("Поиск"),
        )
        for (c in contexts) {
            val snap = QueueSnapshot(tracks(1), 0, 0, "x", c, false)
            assertEquals(c, QueueSnapshotStore.decode(QueueSnapshotStore.encode(snap))?.context)
        }
    }

    @Test
    fun brokenInputGivesNull() {
        assertNull(QueueSnapshotStore.decode(""))
        assertNull(QueueSnapshotStore.decode("не json"))
        assertNull(QueueSnapshotStore.decode("{\"v\":1"))
        assertNull(QueueSnapshotStore.decode("{}"))
        assertNull(QueueSnapshotStore.decode("{\"v\":2,\"index\":0,\"tracks\":[]}"))
        // Индекс вне списка и пустой список — не снимок.
        val good = QueueSnapshotStore.encode(QueueSnapshot(tracks(2), 1, 0, "x", HistoryContext.Liked, false))
        assertNotNull(QueueSnapshotStore.decode(good))
        assertNull(QueueSnapshotStore.decode(good.replace("\"index\":1", "\"index\":5")))
        assertNull(QueueSnapshotStore.decode(good.take(good.length / 2)))
    }

    @Test
    fun fileRoundTripAndCorruption() {
        val dir = tmp.newFolder("snap")
        assertNull(QueueSnapshotStore.read(dir))
        val snap = QueueSnapshot(tracks(3), 2, 1_000, "x", HistoryContext.Liked, false)
        QueueSnapshotStore.write(dir, QueueSnapshotStore.encode(snap))
        assertEquals(snap, QueueSnapshotStore.read(dir))
        // Повторная запись поверх старой.
        val next = snap.copy(index = 0)
        QueueSnapshotStore.write(dir, QueueSnapshotStore.encode(next))
        assertEquals(next, QueueSnapshotStore.read(dir))
        // Временного файла не остаётся.
        assertFalse(dir.listFiles().orEmpty().any { it.name.endsWith(".tmp") })
        // Битый файл — `null`, без падения.
        dir.listFiles().orEmpty().first().writeText("{{{")
        assertNull(QueueSnapshotStore.read(dir))
    }

    @Test
    fun shortListIsKeptWhole() {
        val w = window(tracks(10), 4)
        assertEquals(10, w?.tracks?.size)
        assertEquals(4, w?.index)
        assertNull(w?.wave)
    }

    @Test
    fun longListIsCappedAroundCurrent() {
        val list = tracks(2_500)
        val mid = window(list, 1_200)!!
        assertEquals(QueueSnapshotStore.MAX_TRACKS, mid.tracks.size)
        assertEquals("t1200", mid.current?.id)
        val start = window(list, 3)!!
        assertEquals(QueueSnapshotStore.MAX_TRACKS, start.tracks.size)
        assertEquals("t3", start.current?.id)
        val end = window(list, 2_499)!!
        assertEquals(QueueSnapshotStore.MAX_TRACKS, end.tracks.size)
        assertEquals("t2499", end.current?.id)
    }

    @Test
    fun waveKeepsTwentyBehindAndAllAhead() {
        val list = tracks(100)
        val w = window(list, 50, isWave = true, wave = WaveSnap("s", "b", null))!!
        assertEquals(20, w.index)
        assertEquals("t30", w.tracks.first().id)
        assertEquals("t99", w.tracks.last().id)
        assertEquals("t50", w.current?.id)
        assertEquals(WaveSnap("s", "b", null), w.wave)
        // Начало волны: назад брать нечего.
        val head = window(list, 5, isWave = true, wave = null)!!
        assertEquals(5, head.index)
        assertEquals(100, head.tracks.size)
    }

    @Test
    fun emptyOrOutOfRangeGivesNull() {
        assertNull(window(emptyList(), 0))
        assertNull(window(tracks(3), -1))
        assertNull(window(tracks(3), 3))
    }

    @Test
    fun noAudioOrUrlsInEncodedText() {
        val text = QueueSnapshotStore.encode(QueueSnapshot(tracks(1), 0, 0, "x", HistoryContext.Liked, false))
        assertTrue(!text.contains("plastinka://") && !text.contains("token", ignoreCase = true))
    }
}
