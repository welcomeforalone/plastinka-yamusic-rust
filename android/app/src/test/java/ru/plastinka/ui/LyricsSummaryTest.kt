package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Test

class LyricsSummaryTest {
    @Test
    fun summaryListsSourcesInOrder() {
        assertEquals("Только Яндекс", lyricsSummary(lrclib = false, genius = false))
        assertEquals("Яндекс, затем LRCLib", lyricsSummary(lrclib = true, genius = false))
        assertEquals("Яндекс, затем Genius", lyricsSummary(lrclib = false, genius = true))
        assertEquals("Яндекс, затем LRCLib, затем Genius", lyricsSummary(lrclib = true, genius = true))
    }
}
