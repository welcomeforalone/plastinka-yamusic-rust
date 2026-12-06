package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.HistoryDay
import ru.plastinka.data.HistoryGroup
import ru.plastinka.data.Track
import ru.plastinka.data.markLiked
import ru.plastinka.playback.QueueHolder
import java.time.LocalDate

class HistoryRowsTest {
    private val today = LocalDate.of(2026, 12, 5)

    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, null, true, null)

    private fun group(context: HistoryContext, n: Int, from: Int = 0) =
        HistoryGroup(context, (from until from + n).map { track("t$it") })

    @Test
    fun dayHeaderThenContextThenTracksWithGroupQueue() {
        val days = listOf(
            HistoryDay(today, listOf(group(HistoryContext.Wave, 2), group(HistoryContext.Liked, 1, 10))),
            HistoryDay(today.minusDays(1), listOf(group(HistoryContext.Album("7", "Диск"), 1, 20))),
        )
        val rows = historyRows(days, today)
        assertEquals(
            listOf("Header", "Context", "Item", "Item", "Context", "Item", "Header", "Context", "Item"),
            rows.map { it::class.simpleName },
        )
        assertEquals("Сегодня", (rows[0] as HistoryRow.Header).label)
        assertEquals("Вчера", (rows[6] as HistoryRow.Header).label)
        val second = rows[3] as HistoryRow.Item
        // Очередь — только треки своей группы, индекс внутри неё.
        assertEquals(listOf("t0", "t1"), second.queue.map { it.id })
        assertEquals(1, second.queueIndex)
        val liked = rows[5] as HistoryRow.Item
        assertEquals(listOf("t10"), liked.queue.map { it.id })
        assertEquals(0, liked.queueIndex)
        assertEquals("t0", (rows[1] as HistoryRow.Context).first?.id)
        // Ключи уникальны.
        assertEquals(rows.size, rows.map { it.key }.toSet().size)
    }

    @Test
    fun trackLimitCutsRowsWithoutOrphanHeaders() {
        val days = listOf(
            HistoryDay(today, listOf(group(HistoryContext.Wave, 150), group(HistoryContext.Liked, 100, 1000))),
            HistoryDay(today.minusDays(1), listOf(group(HistoryContext.Wave, 5, 2000))),
        )
        val rows = historyRows(days, today)
        assertEquals(200, rows.count { it is HistoryRow.Item })
        // Второго дня нет: предел исчерпан в первом.
        assertEquals(1, rows.count { it is HistoryRow.Header })
        assertTrue(rows.last() is HistoryRow.Item)
        // Очередь обрезанной группы остаётся полной.
        assertEquals(100, (rows.last() as HistoryRow.Item).queue.size)
        // Предел ровно по границе группы: следующий контекст не добавляется.
        val exact = historyRows(listOf(days[0].copy(groups = listOf(group(HistoryContext.Wave, 3), group(HistoryContext.Liked, 1)))), today, limit = 3)
        assertEquals(1, exact.count { it is HistoryRow.Context })
    }

    @Test
    fun emptyGroupsAreSkipped() {
        val rows = historyRows(listOf(HistoryDay(today, listOf(group(HistoryContext.Wave, 0)))), today)
        assertTrue(rows.isEmpty())
    }

    @Test
    fun ownLikedPlaylistBecomesLiked() {
        fun playlist(uid: String, kind: String) = HistoryContext.Playlist(uid, kind, "П")
        val days = listOf(
            HistoryDay(
                today,
                listOf(
                    group(playlist("42", "3"), 1),
                    group(playlist("7", "3"), 1, 1),
                    group(playlist("42", "1000"), 1, 2),
                    group(HistoryContext.Wave, 1, 3),
                ),
            ),
        )
        val contexts = markLiked(days, 42).single().groups.map { it.context }
        assertEquals(
            listOf(HistoryContext.Liked, playlist("7", "3"), playlist("42", "1000"), HistoryContext.Wave),
            contexts,
        )
        assertEquals("Мне нравится", contexts.first().label)
    }

    @Test
    fun contextRoutes() {
        assertEquals(CollectionRoute.Album("7", "Диск", "c"), historyContextRoute(HistoryContext.Album("7", "Диск"), "c"))
        assertEquals(CollectionRoute.Artist("5", "Имя", null), historyContextRoute(HistoryContext.Artist("5", "Имя"), null))
        assertEquals(
            CollectionRoute.Playlist(42, 1000, "П", null),
            historyContextRoute(HistoryContext.Playlist("42", "1000", "П"), null),
        )
        assertNull(historyContextRoute(HistoryContext.Playlist("x", "1", "П"), null))
        assertEquals(CollectionRoute.Liked, historyContextRoute(HistoryContext.Liked, null))
        assertNull(historyContextRoute(HistoryContext.Wave, null))
        assertNull(historyContextRoute(HistoryContext.History, null))
        assertNull(historyContextRoute(HistoryContext.Other("Поиск"), null))
    }

    @Test
    fun historySourceLabelsAndSurvivesPlayLog() {
        val state = QueueHolder.State(context = HistoryContext.History)
        assertEquals("История", queueSourceLabel(state))
        val json = ru.plastinka.data.PlayLog.encodeContext(HistoryContext.History)
        assertEquals(HistoryContext.History, ru.plastinka.data.PlayLog.decodeContext(json))
    }
}
