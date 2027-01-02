package ru.plastinka.data

import kotlinx.coroutines.runBlocking
import okhttp3.Interceptor
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.concurrent.CopyOnWriteArrayList

/** Скрытое по региону (образец — тесты `src/region.rs`). */
class RegionTest {
    private fun track(id: String, available: Boolean = true) =
        Track(id, "Т$id", listOf(ArtistRef("1", "А")), null, null, 1000, available, null)

    private fun tracks(vararg ids: String) = SearchResult(tracks = ids.map { track(it) })

    @Test
    fun hiddenItemsTakeTheirPlaces() {
        val merged = mergeSearch(SearchKind.Track, tracks("a", "c"), tracks("x", "a", "y", "c"), emptySet())
        assertEquals(listOf("x", "a", "y", "c"), merged.tracks.map { it.id })
        // Добавленное недоступно, пока звук не проверен.
        assertEquals(listOf(false, true, false, true), merged.tracks.map { it.available })
    }

    @Test
    fun nextPageDoesNotRepeatWhatIsOnScreen() {
        val merged = mergeSearch(SearchKind.Track, tracks("b"), tracks("a", "z"), setOf("a"))
        assertEquals(listOf("b", "z"), merged.tracks.map { it.id })
    }

    @Test
    fun visibleBestResultStays() {
        val main = tracks("a").copy(best = SearchBest.TrackHit(track("a")))
        val guest = tracks("a").copy(best = SearchBest.TrackHit(track("a")))
        assertEquals(main.best, mergeSearch(SearchKind.All, main, guest, emptySet()).best)
        val hidden = tracks("x").copy(best = SearchBest.TrackHit(track("x")))
        val best = mergeSearch(SearchKind.All, main, hidden, emptySet()).best as? SearchBest.TrackHit
        assertEquals("x", best?.track?.id)
        assertEquals(false, best?.track?.available)
        val playlists = SearchResult()
        assertEquals(playlists, mergeSearch(SearchKind.Playlist, playlists, hidden, emptySet()))
    }

    @Test
    fun pagesAndArtistGrow() {
        val page = mergeTracksPage(
            ArtistTracksPage(listOf(track("a")), 1, 1),
            ArtistTracksPage(listOf(track("a"), track("b")), 5, 2),
            emptySet(),
        )
        assertEquals(listOf("a", "b"), page.tracks.map { it.id })
        assertEquals(5, page.total)
        assertEquals(2, page.fetched)
    }

    @Test
    fun goneMeansHidden() {
        assertTrue(isGone(NotFoundException()))
        assertTrue(isGone(YandexApi.ForbiddenException()))
        assertTrue(isGone(YandexApi.HttpStatusException(404)))
        assertFalse(isGone(YandexApi.UnauthorizedException()))
        assertFalse(isGone(YandexApi.HttpStatusException(500)))
        assertFalse(isGone(java.io.IOException()))
    }

    private val requests = CopyOnWriteArrayList<Request>()

    private fun client(code: Int = 500) = OkHttpClient.Builder()
        .addInterceptor(
            Interceptor { chain ->
                requests.add(chain.request())
                Response.Builder()
                    .request(chain.request())
                    .protocol(Protocol.HTTP_1_1)
                    .code(code)
                    .message("x")
                    .body("{}".toResponseBody("application/json".toMediaType()))
                    .build()
            },
        )
        .build()

    private fun catalog(enabled: Boolean): RegionCatalog {
        val http = client()
        return RegionCatalog(YandexApi(http), YandexApi(RegionCatalog.guestHttp(http)), { enabled }, { _, _ -> null })
    }

    @Test
    fun guestRequestHasNoTokenCookieOrUid() = runBlocking {
        runCatching { catalog(true).search("secret-token", SearchKind.Track, "песня", 0, emptySet()) }
        assertEquals(2, requests.size)
        val guest = requests.filter { it.header("Authorization") == null }
        assertEquals(1, guest.size)
        val request = guest.first()
        assertNull(request.header("Cookie"))
        assertFalse(request.url.toString().contains("secret-token"))
        assertFalse(request.url.toString().contains("users/"))
        assertEquals(setOf("X-Yandex-Music-Client"), request.headers.names())
        assertTrue(requests.any { it.header("Authorization") == "OAuth secret-token" })
    }

    @Test
    fun switchedOffMeansOneRequest() = runBlocking {
        runCatching { catalog(false).artist("t", "5") }
        runCatching { catalog(true).search("t", SearchKind.Playlist, "песня", 0, emptySet()) }
        assertEquals(2, requests.size)
        assertTrue(requests.all { it.header("Authorization") == "OAuth t" })
    }
}
