package ru.plastinka.download

import okhttp3.OkHttpClient
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.CopyRef
import ru.plastinka.data.FckSound
import ru.plastinka.data.Lookup
import ru.plastinka.data.Track
import ru.plastinka.data.YandexApi

class CoverAndChoiceTest {
    @Test
    fun coverUrlOnlyFromYandexHostsOverHttps() {
        assertEquals("https://avatars.yandex.net/get-music-content/1/abc/1000x1000", coverUrlOf("avatars.yandex.net/get-music-content/1/abc/%%"))
        assertEquals("https://avatars.mds.yandex.net/x/1000x1000", coverUrlOf("avatars.mds.yandex.net/x/%%"))
        assertNull(coverUrlOf("t2.genius.com/x/%%"))
        assertNull(coverUrlOf("evil.example/avatars.yandex.net/%%"))
        assertNull(coverUrlOf("avatars.yandex.net/без-размера"))
        assertNull(coverUrlOf("user:pass@avatars.yandex.net/%%"))
        assertNull(coverUrlOf("avatars.yandex.net@evil.example/%%"))
        assertNull(coverUrlOf("avatars.yandex.net/a b/%%"))
        assertNull(coverUrlOf("avatars.yandex.net.evil.example/%%"))
    }

    private val api = YandexApi(OkHttpClient())

    private fun meta(json: String) = api.parseTrackMeta(api.json.parseToJsonElement(json) as kotlinx.serialization.json.JsonObject)

    @Test
    fun metaReadsYearAndPosition() {
        val m = meta("""{"result":[{"id":"1","albums":[{"id":2,"year":1996,"trackPosition":{"volume":1,"index":13}}]}]}""")
        assertEquals(1996, m.year)
        assertEquals(13, m.number)
        // Год строкой тоже принимается.
        assertEquals(2001, meta("""{"result":[{"albums":[{"year":"2001"}]}]}""").year)
    }

    @Test
    fun metaMissingOrOddFieldsAreNull() {
        for (json in listOf(
            """{"result":[{"id":"1","albums":[{"id":2,"year":0}]}]}""",
            """{"result":[]}""",
            """{"result":[{"albums":[]}]}""",
            """{"result":[{"albums":[{"year":99999,"trackPosition":{"index":0}}]}]}""",
            """{"result":[{"albums":[{"year":"abc","trackPosition":{"index":"x"}}]}]}""",
            """{}""",
        )) {
            val m = meta(json)
            assertNull(json, m.year)
            assertNull(json, m.number)
        }
        val none = api.parseTrackMeta(null)
        assertNull(none.year)
    }

    private fun track(id: String, available: Boolean = true) =
        Track(id, "Песня", listOf(ArtistRef("1", "Артист")), null, null, null, available, null)

    private fun choose(sound: FckSound, track: Track, copy: CopyRef? = null, lookup: Lookup = Lookup.Failed): SoundChoice =
        chooseSource(sound, track, { copy }, { lookup })

    @Test
    fun choiceFollowsFckSound() {
        val t = track("5")
        assertEquals(SoundChoice.Use(SoundSource.Direct("https://u")), choose(FckSound.Direct("https://u"), t))
        assertEquals(SoundChoice.Skip, choose(FckSound.File("content://x"), t))
        assertEquals(SoundChoice.Use(SoundSource.Track("5")), choose(FckSound.Yandex("5"), t))
        // Замена или explicit-версия: другой номер берётся как есть, даже если сам трек недоступен.
        assertEquals(SoundChoice.Use(SoundSource.Track("9")), choose(FckSound.Yandex("9"), track("5", available = false)))
        assertEquals(SoundChoice.Use(SoundSource.Track("5")), choose(FckSound.Pending, t))
    }

    @Test
    fun unavailableTrackUsesItsCopy() {
        val t = track("5", available = false)
        val known = choose(FckSound.Yandex("5"), t, copy = CopyRef("77", null), lookup = Lookup.Failed)
        assertEquals(SoundChoice.Use(SoundSource.Track("77")), known)
        val found = choose(FckSound.Yandex("5"), t, lookup = Lookup.Found(CopyRef("88", null), null))
        assertEquals(SoundChoice.Use(SoundSource.Track("88")), found)
        assertEquals(SoundChoice.Skip, choose(FckSound.Yandex("5"), t, lookup = Lookup.Missing))
        assertEquals(SoundChoice.Failed(DownloadTexts.NO_NETWORK), choose(FckSound.Yandex("5"), t, lookup = Lookup.Failed))
    }
}
