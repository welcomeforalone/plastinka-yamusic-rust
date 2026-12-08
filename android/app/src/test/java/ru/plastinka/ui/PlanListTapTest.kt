package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Track
import ru.plastinka.playback.QueueHolder

class PlanListTapTest {
    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private val all = { _: Track -> true }
    private val list = listOf("a", "b", "c").map(::track)

    private fun queue(
        tracks: List<Track> = list,
        current: Int = 0,
        title: String = "Мне нравится",
        context: HistoryContext = HistoryContext.Liked,
        wave: Boolean = false,
    ) = QueueHolder.State(tracks, current, title, wave, context)

    private fun plan(
        index: Int,
        q: QueueHolder.State,
        title: String = "Мне нравится",
        source: HistoryContext? = HistoryContext.Liked,
        tracks: List<Track> = list,
        slave: Boolean = false,
        queueable: (Track) -> Boolean = all,
    ) = planListTap(tracks, index, title, source, q, slave, queueable)

    @Test
    fun sameListPlayingTrackToggles() {
        assertTrue(plan(0, queue(current = 0)) is ListTap.Toggle)
    }

    @Test
    fun sameListOtherTrackSeeks() {
        val tap = plan(2, queue(current = 0))
        assertEquals(2, (tap as ListTap.Seek).index)
    }

    @Test
    fun otherTitleReplaces() {
        assertTrue(plan(1, queue(title = "Поиск")) is ListTap.Replace)
    }

    @Test
    fun otherSourceReplaces() {
        assertTrue(plan(1, queue(context = HistoryContext.Album("1", "Диск"))) is ListTap.Replace)
    }

    @Test
    fun changedListReplaces() {
        // В «Мне нравится» добавился трек: очередь собирается заново.
        val grown = list + track("d")
        assertTrue(plan(1, queue(), tracks = grown) is ListTap.Replace)
    }

    @Test
    fun duplicateIdsUsePositionNotId() {
        val dup = listOf("a", "b", "a").map(::track)
        val tap = plan(2, queue(tracks = dup, current = 0), tracks = dup)
        assertEquals(2, (tap as ListTap.Seek).index)
        assertTrue(plan(2, queue(tracks = dup, current = 2), tracks = dup) is ListTap.Toggle)
    }

    @Test
    fun waveAndSlaveReplace() {
        assertTrue(plan(1, queue(wave = true)) is ListTap.Replace)
        assertTrue(plan(1, queue(), slave = true) is ListTap.Replace)
    }

    @Test
    fun unavailableClickedTrackGivesHintAndSkippedTracksShiftIndex() {
        val noB = { t: Track -> t.id != "b" }
        assertTrue(plan(1, queue(), queueable = noB) is ListTap.Unavailable)
        // «b» в очередь не попал: «c» стоит в очереди на позиции 1.
        val q = queue(tracks = listOf(track("a"), track("c")), current = 0)
        assertEquals(1, (plan(2, q, queueable = noB) as ListTap.Seek).index)
    }

    @Test
    fun indexOutOfListReplaces() {
        assertTrue(plan(9, queue()) is ListTap.Replace)
    }
}
