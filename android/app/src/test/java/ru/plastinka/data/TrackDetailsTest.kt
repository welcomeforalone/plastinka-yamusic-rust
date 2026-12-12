package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class TrackDetailsTest {
    private fun parse(text: String) = TrackDetails.parse(Json.parseToJsonElement(text).jsonObject)

    @Test
    fun readsYearGenreAndLabels() {
        val d = parse(
            """{"result":[{"id":"1","albums":[{"id":5,"year":2019,"genre":"rusrap",
                "labels":[{"id":1,"name":"Первый"},"Второй",{"id":2,"name":"Первый"}]}]}]}""",
        )
        assertEquals(2019, d.year)
        assertEquals("rusrap", d.genre)
        assertEquals("Первый, Второй", d.label)
    }

    @Test
    fun yearFromReleaseDateWhenNoYear() {
        val d = parse("""{"result":[{"albums":[{"releaseDate":"2020-05-01T00:00:00+03:00"}]}]}""")
        assertEquals(2020, d.year)
        assertNull(d.genre)
        assertNull(d.label)
    }

    @Test
    fun missingOrBrokenGivesEmpty() {
        assertEquals(TrackDetails(null, null, null), parse("""{"result":[]}"""))
        assertEquals(TrackDetails(null, null, null), parse("""{"result":[{"albums":[]}]}"""))
        assertEquals(TrackDetails(null, null, null), TrackDetails.parse(null))
        assertNull(parse("""{"result":[{"albums":[{"year":12}]}]}""").year)
    }
}
