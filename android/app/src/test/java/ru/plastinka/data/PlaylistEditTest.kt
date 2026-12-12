package ru.plastinka.data

import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class PlaylistEditTest {
    private fun track(id: String, albumId: String?) = Track(id, "П", emptyList(), albumId, null, null, true, null)

    private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject

    @Test
    fun diffInsertsAtStartWithAlbum() {
        val op = Json.parseToJsonElement(PlaylistEdit.insertDiff(track("42", "5"))).jsonArray.single().jsonObject
        assertEquals("insert", op["op"]?.jsonPrimitive?.content)
        assertEquals("0", op["at"]?.jsonPrimitive?.content)
        val item = (op["tracks"] as JsonArray).single().jsonObject
        assertEquals("42", item["id"]?.jsonPrimitive?.content)
        assertEquals("5", item["albumId"]?.jsonPrimitive?.content)
    }

    @Test
    fun diffOmitsUnknownAlbum() {
        for (album in listOf(null, "", "abc")) {
            val op = Json.parseToJsonElement(PlaylistEdit.insertDiff(track("42", album))).jsonArray.single().jsonObject
            val item = (op["tracks"] as JsonArray).single().jsonObject
            assertFalse(item.containsKey("albumId"))
        }
    }

    @Test
    fun diffExactText() {
        assertEquals(
            """[{"op":"insert","at":0,"tracks":[{"id":"42","albumId":"5"}]}]""",
            PlaylistEdit.insertDiff(track("42", "5")),
        )
    }

    @Test
    fun headParsesRevisionCountAndIds() {
        val head = PlaylistEdit.parseHead(
            obj(
                """{"result":{"revision":7,"trackCount":2,"tracks":[
                    {"id":11,"track":{"id":"11"}},{"track":{"id":"12"}}]}}""",
            ),
        )
        assertNotNull(head)
        assertEquals(7L, head?.revision)
        assertEquals(2, head?.trackCount)
        assertEquals(setOf("11", "12"), head?.trackIds)
    }

    @Test
    fun headWithoutRevisionIsNull() {
        assertNull(PlaylistEdit.parseHead(obj("""{"result":{"trackCount":0}}""")))
        assertNull(PlaylistEdit.parseHead(obj("""{"error":"x"}""")))
        assertNull(PlaylistEdit.parseHead(null))
    }

    @Test
    fun createdKind() {
        assertEquals(1004L, PlaylistEdit.parseCreatedKind(obj("""{"result":{"kind":1004,"revision":1}}""")))
        assertNull(PlaylistEdit.parseCreatedKind(obj("""{"result":{"revision":1}}""")))
        assertNull(PlaylistEdit.parseCreatedKind(obj("""{"result":{"kind":0}}""")))
    }

    @Test
    fun cleanTitle() {
        assertEquals("Мой", PlaylistEdit.cleanTitle("  Мой \n"))
        assertNull(PlaylistEdit.cleanTitle("   "))
        assertEquals(PlaylistEdit.MAX_TITLE, PlaylistEdit.cleanTitle("а".repeat(300))?.length)
    }

    @Test
    fun ownPlaylistsDropsLikedForeignAndFavorites() {
        fun card(uid: Long, kind: Long, liked: Boolean = false) = PlaylistCard(uid, kind, "п$kind", null, 1, liked)
        val result = PlaylistEdit.ownPlaylists(
            listOf(card(1, 3), card(1, 1000), card(2, 5), card(1, 7, liked = true)),
            1,
        )
        assertEquals(listOf(1000L), result.map { it.kind })
    }

    /** Заглушка сервера: список ревизий и ответы на вставку. */
    private class FakePort(private val heads: MutableList<PlaylistHead>, private val results: MutableList<Boolean>) :
        PlaylistPort {
        var headCalls = 0
        var inserts = ArrayList<Long>()

        override suspend fun head(kind: Long): PlaylistHead {
            headCalls++
            return heads.removeAt(0)
        }

        override suspend fun insert(kind: Long, revision: Long, track: Track): Boolean {
            inserts += revision
            return results.removeAt(0)
        }
    }

    @Test
    fun addInsertsWithFreshRevision() {
        val port = FakePort(mutableListOf(PlaylistHead(3, 1, setOf("1"))), mutableListOf(true))
        val result = runBlocking { PlaylistEdit.addTrack(port, 1000, track("42", "5")) }
        assertEquals(AddResult.Added, result)
        assertEquals(listOf(3L), port.inserts)
    }

    @Test
    fun addSkipsWriteWhenTrackAlreadyThere() {
        val port = FakePort(mutableListOf(PlaylistHead(3, 1, setOf("42"))), mutableListOf())
        val result = runBlocking { PlaylistEdit.addTrack(port, 1000, track("42", "5")) }
        assertEquals(AddResult.AlreadyThere, result)
        assertTrue(port.inserts.isEmpty())
    }

    @Test
    fun wrongRevisionIsRetriedOnceWithNewRevision() {
        val port = FakePort(
            mutableListOf(PlaylistHead(3, 1, emptySet()), PlaylistHead(4, 2, emptySet())),
            mutableListOf(false, true),
        )
        val result = runBlocking { PlaylistEdit.addTrack(port, 1000, track("42", "5")) }
        assertEquals(AddResult.Added, result)
        assertEquals(listOf(3L, 4L), port.inserts)
        assertEquals(2, port.headCalls)
    }

    @Test
    fun wrongRevisionTwiceFails() {
        val port = FakePort(
            mutableListOf(PlaylistHead(3, 1, emptySet()), PlaylistHead(4, 2, emptySet())),
            mutableListOf(false, false),
        )
        try {
            runBlocking { PlaylistEdit.addTrack(port, 1000, track("42", "5")) }
            fail("ожидалась ошибка")
        } catch (e: YandexApi.HttpStatusException) {
            assertEquals(412, e.code)
        }
        assertEquals(2, port.inserts.size)
    }

    @Test
    fun trackAppearedBetweenRetriesIsNotWrittenTwice() {
        val port = FakePort(
            mutableListOf(PlaylistHead(3, 1, emptySet()), PlaylistHead(4, 2, setOf("42"))),
            mutableListOf(false),
        )
        val result = runBlocking { PlaylistEdit.addTrack(port, 1000, track("42", "5")) }
        assertEquals(AddResult.AlreadyThere, result)
        assertEquals(1, port.inserts.size)
    }
}
