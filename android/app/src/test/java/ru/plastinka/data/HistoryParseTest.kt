package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class HistoryParseTest {
    private val api = YandexApi(OkHttpClient())

    private fun track(id: String, title: String = "Песня $id") =
        """{"type":"track","data":{"itemId":{"trackId":"$id","albumId":"7"},"fullModel":{"id":"$id","title":"$title","artists":[{"id":"5","name":"Исполнитель"}],"albums":[{"id":"7","title":"Диск"}]}}}"""

    private fun root(vararg groups: String): JsonObject = Json.parseToJsonElement(
        """{"result":{"historyTabs":[{"date":"2026-01-02","items":[${groups.joinToString(",")}]}]}}""",
    ).jsonObject

    private fun group(context: String?, vararg tracks: String) =
        """{${context?.let { "\"context\":$it," }.orEmpty()}"tracks":[${tracks.joinToString(",")}]}"""

    private fun contexts(root: JsonObject): List<HistoryContext> =
        api.parseHistory(root).flatMap { d -> d.groups.map { it.context } }

    @Test
    fun wrappedContextsTakeNamesFromWrapper() {
        val album = """{"type":"album","data":{"itemId":{"id":"11"},"fullModel":{"album":{"id":"11","title":"Тестовый альбом"},"artists":[],"available":true}}}"""
        val artist = """{"type":"artist","data":{"itemId":{"id":"22"},"fullModel":{"artist":{"id":"22","name":"Тестовый артист"},"available":true}}}"""
        val playlist = """{"type":"playlist","data":{"itemId":{"uid":33,"kind":4},"fullModel":{"playlist":{"title":"Тестовый плейлист","kind":4,"owner":{"uid":33}},"available":true,"tracksCount":3}}}"""
        val wave = """{"type":"wave","data":{"itemId":{"seeds":["user:onyourwave"]},"fullModel":{"wave":{},"simpleWaveBackgroundColor":"#000"}}}"""
        val ctx = contexts(
            root(
                group(album, track("1")),
                group(artist, track("2")),
                group(playlist, track("3")),
                group(wave, track("4")),
            ),
        )
        assertEquals(
            listOf(
                HistoryContext.Album("11", "Тестовый альбом"),
                HistoryContext.Artist("22", "Тестовый артист"),
                HistoryContext.Playlist("33", "4", "Тестовый плейлист"),
                HistoryContext.Wave,
            ),
            ctx,
        )
    }

    @Test
    fun playlistIdsFromStringsAndWrapperOnly() {
        val playlist = """{"type":"playlist","data":{"itemId":{"uid":"44","kind":"9"},"fullModel":{"playlist":{"title":"Тест"}}}}"""
        assertEquals(listOf(HistoryContext.Playlist("44", "9", "Тест")), contexts(root(group(playlist, track("1")))))
        // Идентификаторов в itemId нет — берём из обёртки.
        val noItemId = """{"type":"playlist","data":{"fullModel":{"playlist":{"title":"Тест","kind":5,"owner":{"uid":55}}}}}"""
        assertEquals(listOf(HistoryContext.Playlist("55", "5", "Тест")), contexts(root(group(noItemId, track("1")))))
    }

    @Test
    fun flatLegacyShapeStillWorks() {
        val album = """{"type":"album","data":{"itemId":"11","fullModel":{"id":"11","title":"Плоский альбом"}}}"""
        val artist = """{"type":"artist","data":{"itemId":{"id":"22"},"fullModel":{"name":"Плоский артист"}}}"""
        val playlist = """{"type":"playlist","data":{"fullModel":{"title":"Плоский плейлист","kind":"4","owner":{"uid":"33"}}}}"""
        assertEquals(
            listOf(
                HistoryContext.Album("11", "Плоский альбом"),
                HistoryContext.Artist("22", "Плоский артист"),
                HistoryContext.Playlist("33", "4", "Плоский плейлист"),
            ),
            contexts(root(group(album, track("1")), group(artist, track("2")), group(playlist, track("3")))),
        )
    }

    @Test
    fun unparsedContextKeepsTracks() {
        val noType = """{"data":{"itemId":{"id":"1"}}}"""
        val albumNoId = """{"type":"album","data":{"fullModel":{"album":{"title":"Без номера"}}}}"""
        val parsed = api.parseHistory(
            root(
                group(null, track("1")),
                group("null", track("2")),
                group(noType, track("3")),
                group(albumNoId, track("4")),
            ),
        )
        val groups = parsed.flatMap { it.groups }
        assertEquals(4, groups.size)
        assertTrue(groups.all { it.context == HistoryContext.Other("Прослушивания") })
        assertEquals(listOf("1", "2", "3", "4"), groups.flatMap { g -> g.slots.mapNotNull { it.track?.id } })
    }

    @Test
    fun trackWithoutFullModelKeepsIdAndGarbageIsSkipped() {
        val bare = """{"type":"track","data":{"itemId":{"trackId":"8","albumId":"7"}}}"""
        val parsed = api.parseHistory(
            root(
                group(null, bare, "42", """{"data":5}""", """{"data":{}}""", track("9")),
                "\"мусор\"",
                group(null),
            ),
        )
        val slots = parsed.flatMap { d -> d.groups.flatMap { it.slots } }
        assertEquals(2, slots.size)
        assertNull(slots[0].track)
        assertEquals("8", slots[0].id)
        assertEquals("9", slots[1].track?.id)
    }

    @Test
    fun buildHistoryUsesLoadedTracksAndDropsEmpty() {
        val parsed = api.parseHistory(root(group(null, """{"data":{"itemId":{"trackId":"8"}}}""", track("9"))))
        val loaded = mapOf("8" to Track("8", "Догруженный", emptyList(), null, null, null, true, null))
        val days = api.buildHistory(parsed, loaded)
        assertEquals(listOf("8", "9"), days.single().groups.single().tracks.map { it.id })
        // Не догрузился — трек пропадает.
        assertEquals(listOf("9"), api.buildHistory(parsed, emptyMap()).single().groups.single().tracks.map { it.id })
    }

    @Test
    fun missingResultOrTabsThrows() {
        for (text in listOf("{}", """{"result":{}}""", """{"result":[]}""")) {
            try {
                api.parseHistory(Json.parseToJsonElement(text).jsonObject)
                fail("ждали исключение для $text")
            } catch (_: IllegalStateException) {
            }
        }
    }
}
