package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Мягкий разбор подсказки о текстах (`lyrics_info_is_parsed_softly` на десктопе). */
class LyricsHintTest {
    private fun parse(json: String): LyricsHint? = LyricsHint.parse(Json.parseToJsonElement(json).jsonObject)

    @Test
    fun bothFlagsAreRead() {
        assertEquals(
            LyricsHint(synced = true, text = false),
            parse("""{"lyricsInfo":{"hasAvailableSyncLyrics":true,"hasAvailableTextLyrics":false}}"""),
        )
        val none = parse("""{"lyricsInfo":{"hasAvailableSyncLyrics":false,"hasAvailableTextLyrics":false}}""")
        assertNotNull(none)
        assertTrue(none?.isEmpty == true)
        // Один флаг — второй считается `false`.
        assertEquals(LyricsHint(false, true), parse("""{"lyricsInfo":{"hasAvailableTextLyrics":true}}"""))
    }

    @Test
    fun lyricsAvailableMeansUnknownKind() {
        assertEquals(LyricsHint(true, true), parse("""{"lyricsAvailable":true}"""))
        assertFalse(parse("""{"lyricsAvailable":true}""")?.isEmpty == true)
        // `lyricsInfo` важнее `lyricsAvailable`.
        assertEquals(
            LyricsHint(false, false),
            parse("""{"lyricsAvailable":true,"lyricsInfo":{"hasAvailableSyncLyrics":false}}"""),
        )
    }

    @Test
    fun unclearIsUnknown() {
        assertNull(parse("""{"lyricsAvailable":false}"""))
        assertNull(parse("""{}"""))
        assertNull(parse("""{"lyricsInfo":"да"}"""))
        assertNull(parse("""{"lyricsInfo":{}}"""))
        assertNull(parse("""{"lyricsInfo":null}"""))
    }

    @Test
    fun stringsAreNotBooleans() {
        // `booleanOrNull` разбирает и строку "true"; на десктопе булев строгий.
        assertNull(parse("""{"lyricsInfo":{"a":"true"}}"""))
        assertNull(parse("""{"lyricsInfo":{"hasAvailableSyncLyrics":"true","hasAvailableTextLyrics":"true"}}"""))
        assertNull(parse("""{"lyricsAvailable":"true"}"""))
        assertEquals(
            LyricsHint(false, true),
            parse("""{"lyricsInfo":{"hasAvailableSyncLyrics":"true","hasAvailableTextLyrics":true}}"""),
        )
    }
}
