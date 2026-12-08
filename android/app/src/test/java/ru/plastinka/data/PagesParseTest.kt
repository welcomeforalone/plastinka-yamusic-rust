package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonObject
import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PagesParseTest {
    private val api = YandexApi(OkHttpClient())

    private fun obj(text: String): JsonObject = Json.parseToJsonElement(text).jsonObject

    private fun artist(extra: String) = api.parseArtistCard(obj("""{"id":"5","name":"А"$extra}"""))

    @Test
    fun artistCounts() {
        val card = artist(""","counts":{"tracks":120,"directAlbums":7}""")
        assertEquals(120, card?.tracksCount)
        assertEquals(7, card?.albumsCount)
        assertNull(artist("")?.tracksCount)
        assertNull(artist(""","counts":{"tracks":"много"}""")?.tracksCount)
        assertNull(artist(""","counts":{"tracks":-4}""")?.tracksCount)
        assertNull(artist(""","counts":"x"""")?.tracksCount)
        assertEquals(0, artist(""","counts":{"tracks":0}""")?.tracksCount)
    }

    @Test
    fun listeners() {
        fun l(stats: String) = api.parseListeners(obj("""{$stats}"""))
        assertEquals(6682987L, l(""""stats":{"lastMonthListeners":6682987}"""))
        assertEquals(0L, l(""""stats":{"lastMonthListeners":0}"""))
        assertNull(l(""))
        assertNull(l(""""stats":{}"""))
        assertNull(l(""""stats":"x""""))
        assertNull(l(""""stats":{"lastMonthListeners":-1}"""))
        assertNull(l(""""stats":{"lastMonthListeners":12.5}"""))
        assertNull(l(""""stats":{"lastMonthListeners":"123"}"""))
        assertNull(l(""""stats":{"lastMonthListeners":null}"""))
    }

    private fun pl(owner: String) =
        api.parsePlaylistCard(obj("""{"uid":1,"kind":2,"title":"П","trackCount":4$owner}"""), liked = false)

    @Test
    fun playlistOwner() {
        assertEquals("Имя", pl(""","owner":{"uid":1,"login":"lg","name":"Имя"}""")?.ownerName)
        assertEquals("lg", pl(""","owner":{"uid":1,"login":"lg"}""")?.ownerName)
        assertEquals("lg", pl(""","owner":{"login":"lg","name":"  "}""")?.ownerName)
        assertNull(pl(""","owner":{"login":"","name":""}""")?.ownerName)
        assertNull(pl("")?.ownerName)
        assertNull(pl(""","owner":5""")?.ownerName)
    }

    @Test
    fun playlistDetails() {
        val full = api.parsePlaylistDetails(
            obj("""{"uid":9,"kind":3,"title":"Т","trackCount":1,"description":"  Описание ","tracks":[{"track":{"id":"1","title":"x","artists":[],"albums":[]}},{"bad":1}]}"""),
            9, 3,
        )
        assertEquals("Т", full.card.title)
        assertEquals("Описание", full.description)
        assertEquals(1, full.tracks.size)
        assertNull(api.parsePlaylistDetails(obj("""{"uid":9,"kind":3,"title":"Т","description":"  "}"""), 9, 3).description)
        assertNull(api.parsePlaylistDetails(obj("""{"uid":9,"kind":3,"title":"Т"}"""), 9, 3).description)
        val bare = api.parsePlaylistDetails(null, 7, 8)
        assertEquals(7L, bare.card.uid)
        assertEquals(8L, bare.card.kind)
        assertEquals(0, bare.tracks.size)
        val broken = api.parsePlaylistDetails(obj("""{"description":"Д"}"""), 7, 8)
        assertEquals(7L, broken.card.uid)
        assertEquals("Д", broken.description)
    }

    private fun search(result: String, kind: SearchKind) =
        api.parseSearch(obj("""{"result":$result}"""), kind, 0).corrected

    @Test
    fun searchCorrected() {
        val ok = """{"misspellCorrected":true,"misspellResult":" король ","albums":{"results":[]}}"""
        assertEquals("король", search(ok, SearchKind.All))
        assertEquals("король", search(ok, SearchKind.Album))
        assertNull(search("""{"misspellCorrected":false,"misspellResult":"король"}""", SearchKind.All))
        assertNull(search("""{"misspellCorrected":"true","misspellResult":"король"}""", SearchKind.All))
        assertNull(search("""{"misspellCorrected":true,"misspellResult":"  "}""", SearchKind.All))
        assertNull(search("""{"misspellCorrected":true}""", SearchKind.All))
        assertNull(search("""{"misspellCorrected":true,"misspellResult":5}""", SearchKind.All))
        assertNull(search("""{"text":"x"}""", SearchKind.Track))
    }
}
