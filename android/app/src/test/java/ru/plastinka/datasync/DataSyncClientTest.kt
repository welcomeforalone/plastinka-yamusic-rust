package ru.plastinka.datasync

import kotlinx.coroutines.runBlocking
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
import org.junit.Assert.fail
import org.junit.Test
import java.io.IOException

class DataSyncClientTest {
    // --------------------------------------------------------------- снимок

    private fun parseError(body: String): SyncError? = try {
        parseSnapshot(body)
        null
    } catch (e: SyncFailure) {
        e.error
    }

    private val simple = Record(
        "devices",
        "abc",
        listOf("v" to FieldValue.Num(1), "name" to FieldValue.Text("ПК")),
    )

    @Test
    fun snapshotWithItemsObject() {
        val body = """{"revision": 7, "records": {"items": [
            {"collection_id":"devices","record_id":"abc","revision":3,"fields":[
                {"field_id":"v","value":{"type":"integer","integer":1}},
                {"field_id":"name","value":{"type":"string","string":"ПК"}}
            ]}
        ]}}"""
        val snapshot = parseSnapshot(body)
        assertEquals(7L, snapshot.revision)
        assertEquals(listOf(simple), snapshot.records)
    }

    @Test
    fun snapshotWithPlainArrayAndStringIntegers() {
        val body = """{"revision": "12", "records": [
            {"collection_id":"devices","record_id":"abc","fields":[
                {"field_id":"v","value":{"type":"integer","integer":"1"}},
                {"field_id":"name","value":{"type":"string","string":"ПК"}},
                {"field_id":"skip","value":{"type":"double","double":1.5}},
                {"field_id":"broken","value":{"type":"integer","integer":"x"}}
            ]}
        ]}"""
        val snapshot = parseSnapshot(body)
        assertEquals(12L, snapshot.revision)
        assertEquals(listOf(simple), snapshot.records)
    }

    @Test
    fun emptyOrOddSnapshots() {
        // Без списка записей — не пустая база, а непонятный ответ.
        assertEquals(SyncError.InvalidResponse, parseError("{}"))
        assertEquals(SyncError.InvalidResponse, parseError("""{"revision":1,"records":{"total":0}}"""))
        assertEquals(SyncError.InvalidResponse, parseError("<html>"))
        assertEquals(SyncError.InvalidResponse, parseError("[]"))
        val empty = parseSnapshot("""{"revision":1,"records":{"items":[]}}""")
        assertEquals(1L, empty.revision)
        assertTrue(empty.records.isEmpty())
        // Запись без идентификаторов пропускается, остальные остаются.
        val mixed = parseSnapshot("""{"records":[{"fields":[]},{"collection_id":"days","record_id":"x"}]}""")
        assertEquals(1, mixed.records.size)
    }

    @Test
    fun recordAccessorsCheckTypes() {
        assertEquals(1L, simple.int("v"))
        assertEquals("ПК", simple.text("name"))
        assertNull(simple.int("name"))
        assertNull(simple.text("v"))
        assertNull(simple.int("missing"))
    }

    // --------------------------------------------------------------- ошибки

    @Test
    fun statusesMapToTable() {
        assertEquals(SyncError.Denied, SyncError.fromStatus(401))
        assertEquals(SyncError.Denied, SyncError.fromStatus(403))
        assertEquals(SyncError.NotFound, SyncError.fromStatus(404))
        assertEquals(SyncError.Conflict, SyncError.fromStatus(409))
        assertEquals(SyncError.TooLarge, SyncError.fromStatus(413))
        assertEquals(SyncError.RateLimited, SyncError.fromStatus(423))
        assertEquals(SyncError.RateLimited, SyncError.fromStatus(429))
        assertEquals(SyncError.Unavailable, SyncError.fromStatus(503))
        assertEquals(SyncError.UnexpectedStatus(418), SyncError.fromStatus(418))
    }

    @Test
    fun retryHintsAndTexts() {
        assertEquals(900_000L, SyncError.RateLimited.retryAfterMs)
        assertNull(SyncError.Unavailable.retryAfterMs)
        assertTrue(SyncError.Denied.isDenied)
        assertFalse(SyncError.TooLarge.isDenied)
        assertEquals("Яндекс не дал доступ к синхронизации", SyncError.Denied.text)
        assertEquals("DataSync временно недоступен, повторим позже", SyncError.RateLimited.text)
        assertEquals("Данных слишком много для синхронизации", SyncError.TooLarge.text)
        assertEquals("Не удалось записать, повторим позже", SyncError.WriteFailed.text)
        assertEquals("Не удалось связаться с Яндексом, повторим позже", SyncError.Unavailable.text)
        assertEquals("Синхронизация вернула неожиданный ответ (код 418)", SyncError.UnexpectedStatus(418).text)
        assertEquals("Яндекс прислал непонятный ответ", SyncError.InvalidResponse.text)
    }

    // --------------------------------------------------------------- настоящий транспорт на подставном клиенте

    private val secret = "y0_super-secret-token"

    private class Fake(val handler: (Request) -> Response) {
        val requests = ArrayList<Request>()
        val client: OkHttpClient = OkHttpClient.Builder()
            .addInterceptor { chain ->
                requests += chain.request()
                handler(chain.request())
            }
            .build()
    }

    private fun reply(request: Request, code: Int, body: String = "", vararg headers: Pair<String, String>): Response =
        Response.Builder()
            .request(request)
            .protocol(Protocol.HTTP_1_1)
            .code(code)
            .message("x")
            .apply { headers.forEach { (k, v) -> header(k, v) } }
            .body(body.toResponseBody("application/json".toMediaType()))
            .build()

    private fun failure(block: suspend () -> Unit): SyncError {
        try {
            runBlocking { block() }
        } catch (e: SyncFailure) {
            return e.error
        }
        fail("ожидалась ошибка")
        throw IllegalStateException()
    }

    @Test
    fun infoReadsRevisionFromBodyOrEtagAndNotFoundIsNull() = runBlocking {
        val body = Fake { reply(it, 200, """{"database_id":"plastinka_stats","revision":"41"}""") }
        assertEquals(41L, RealDataSync(body.client).info(secret))
        val etag = Fake { reply(it, 200, "{}", "ETag" to "\"9\"") }
        assertEquals(9L, RealDataSync(etag.client).info(secret))
        assertNull(RealDataSync(Fake { reply(it, 404) }.client).info(secret))
        assertEquals(SyncError.InvalidResponse, failure { RealDataSync(Fake { reply(it, 200, "{}") }.client).info(secret) })
        assertEquals(SyncError.Denied, failure { RealDataSync(Fake { reply(it, 401) }.client).info(secret) })
    }

    @Test
    fun requestsGoToTheAppDatabaseWithTokenOnlyInTheHeader() = runBlocking {
        val fake = Fake { reply(it, 200, """{"revision":1,"records":{"items":[]}}""", "ETag" to "12") }
        val sync = RealDataSync(fake.client)
        sync.info(secret)
        sync.snapshot(secret)
        val delta = Delta("id-1", listOf(Change.Delete("days", "x_2026")))
        assertEquals(12L, sync.push(secret, 11, delta))
        sync.create(secret)
        val urls = fake.requests.map { it.url.toString() }
        assertEquals(
            listOf(
                "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_stats",
                "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_stats/snapshot",
                "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_stats/deltas",
                "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_stats",
            ),
            urls,
        )
        assertEquals(listOf("GET", "GET", "POST", "PUT"), fake.requests.map { it.method })
        for (request in fake.requests) {
            assertEquals("OAuth $secret", request.header("Authorization"))
            assertEquals("application/json", request.header("Accept"))
            assertFalse(request.url.toString().contains(secret))
            assertFalse(request.url.toString().contains("/user/"))
        }
        val push = fake.requests[2]
        assertEquals("11", push.header("If-Match"))
        assertTrue(push.body!!.contentType().toString().startsWith("application/json"))
        val sink = okio.Buffer()
        push.body!!.writeTo(sink)
        assertEquals(delta.toJson(), sink.readUtf8())
        assertNull(fake.requests[0].header("If-Match"))
    }

    @Test
    fun badTokenNeverReachesTheNetworkOrTheError() {
        val fake = Fake { reply(it, 200, "{}") }
        for (bad in listOf("", "tok\nen", "to ken", "токен")) {
            val error = failure { RealDataSync(fake.client).info(bad) }
            assertEquals(SyncError.Denied, error)
        }
        assertTrue(fake.requests.isEmpty())
    }

    @Test
    fun networkErrorsAndStatusesAreMapped() = runBlocking {
        val broken = RealDataSync(Fake { throw IOException("сеть: $secret") }.client)
        val error = failure { broken.info(secret) }
        assertEquals(SyncError.Unavailable, error)
        assertFalse(error.text.contains(secret))
        assertEquals(SyncError.Unavailable, failure { RealDataSync(Fake { reply(it, 503) }.client).snapshot(secret) })
        assertEquals(SyncError.Conflict, failure { RealDataSync(Fake { reply(it, 409) }.client).push(secret, 1, Delta("d", emptyList())) })
        assertEquals(SyncError.TooLarge, failure { RealDataSync(Fake { reply(it, 413) }.client).push(secret, 1, Delta("d", emptyList())) })
        RealDataSync(Fake { reply(it, 201) }.client).create(secret)
        RealDataSync(Fake { reply(it, 200) }.client).create(secret)
        assertEquals(SyncError.Unavailable, failure { RealDataSync(Fake { reply(it, 500) }.client).create(secret) })
        // Редирект не выполняется (на подставном клиенте это просто код 302).
        assertEquals(SyncError.UnexpectedStatus(302), failure { RealDataSync(Fake { reply(it, 302) }.client).snapshot(secret) })
        assertFalse(RealDataSync(Fake { reply(it, 200) }.client).toString().contains(secret))
    }

    @Test
    fun hugeBodyIsRejected() {
        val huge = "x".repeat(DATASYNC_MAX_BODY + 10)
        val error = failure { RealDataSync(Fake { reply(it, 200, huge) }.client).snapshot(secret) }
        assertEquals(SyncError.InvalidResponse, error)
    }
}
