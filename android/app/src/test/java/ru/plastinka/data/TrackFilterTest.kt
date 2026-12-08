package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TrackFilterTest {
    private fun track(title: String, version: String?, vararg artists: String) = Track(
        "1", title, artists.map { ArtistRef(null, it) }, null, null, null, true, null, version = version,
    )

    @Test
    fun findsByTitleArtistAndWordsInAnyOrder() {
        val haystacks = listOf(
            track("Karma Police", null, "Radiohead"),
            track("Ёлка", "Live", "Кто-то"),
            track("Bitter Sweet Symphony", "Radio Edit", "The Verve"),
        ).map(TrackFilter::haystack)
        assertNull(TrackFilter.matching(haystacks, ""))
        assertNull(TrackFilter.matching(haystacks, "   "))
        assertEquals(listOf(0), TrackFilter.matching(haystacks, "karma"))
        assertEquals(listOf(0, 2), TrackFilter.matching(haystacks, "RADIO"))
        assertEquals(listOf(0), TrackFilter.matching(haystacks, "police radiohead"))
        assertEquals(listOf(1), TrackFilter.matching(haystacks, "елка live"))
        assertEquals(listOf(1), TrackFilter.matching(haystacks, "ЁЛКА"))
        assertEquals(emptyList<Int>(), TrackFilter.matching(haystacks, "нет такого"))
    }
}
