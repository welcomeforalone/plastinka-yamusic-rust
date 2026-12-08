package ru.plastinka.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import ru.plastinka.data.ArtistCard
import ru.plastinka.data.SearchResult

class SearchAppendTest {
    private fun artist(id: String) = ArtistCard(id, "А$id", null, 0)

    @Test
    fun correctionSurvivesNextPage() {
        val first = SearchResult(artists = listOf(artist("1")), hasNext = true, corrected = "metallica")
        val next = SearchResult(artists = listOf(artist("2")), hasNext = false)
        val merged = first.append(next)
        assertEquals("metallica", merged.corrected)
        assertEquals(listOf("1", "2"), merged.artists.map { it.id })
        assertEquals(false, merged.hasNext)
    }

    @Test
    fun noCorrectionStaysNull() {
        val merged = SearchResult().append(SearchResult())
        assertEquals(null, merged.corrected)
    }
}
