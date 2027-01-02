package ru.plastinka.data

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonObject
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import java.io.IOException
import java.security.GeneralSecurityException
import java.util.concurrent.TimeUnit
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/** Откуда текст. */
enum class LyricsSource(val title: String) {
    Yandex("Яндекс"),
    LrcLib("LRCLib"),
    Genius("Genius"),
}

/** Найденный текст: хотя бы одно из полей непусто. */
data class Lyrics(
    val source: LyricsSource,
    /** Строки с метками времени, по возрастанию времени. */
    val synced: List<LyricLine>?,
    /** Обычный текст. */
    val plain: String?,
    /** Адрес страницы песни (только Genius, для кнопки «Открыть»). */
    val url: String? = null,
)

/** Чем кончился поиск текста (ошибки — исключением [LyricsException]). */
sealed interface LyricsResult {
    data class Found(val lyrics: Lyrics) : LyricsResult
    /** Трек без слов (LRCLib, Genius). */
    data object Instrumental : LyricsResult
    /** Текста нет ни в одном источнике. */
    data object Missing : LyricsResult
}

/**
 * Ошибка получения текста; `message` — готовый текст для экрана. [relogin] — токен не принят
 * (401): нужен повторный вход, Genius в этом случае не спрашиваем.
 */
class LyricsException(message: String, val relogin: Boolean = false) : Exception(message)

/** Текст ошибки «войдите заново». */
internal const val LYRICS_RELOGIN = "Войдите в аккаунт заново"

/** Текст ошибки «сервис прислал не то». */
internal const val LYRICS_BAD_ANSWER = "Сервис текстов прислал непонятный ответ"

/**
 * Тексты песен: Яндекс, LRCLib и Genius. Только метаданные, звук не участвует.
 * Кэш — только в памяти (последние [CACHE_SIZE] треков), на диск ничего не
 * пишется; в кэш идёт итог без единой ошибки. Токен уходит одному хосту — api.music.yandex.net;
 * ссылка на файл текста, LRCLib и Genius получают запрос без токена пользователя.
 */
class LyricsRepository(
    http: OkHttpClient,
    private val tokenProvider: () -> String?,
) {
    // Общий пул соединений, но свой общий потолок времени на запрос.
    private val http = http.newBuilder().callTimeout(20, TimeUnit.SECONDS).build()
    private val json = Json { ignoreUnknownKeys = true }
    private val genius = GeniusSource(http, GENIUS_TOKEN, USER_AGENT)

    private val cache = LyricsCache(CACHE_SIZE)

    /** Из памяти, если трек недавно искали (с нынешними настройками источников). */
    fun cached(trackId: String): LyricsResult? {
        val lrclib = Prefs.lyricsLrclib
        val genius = Prefs.lyricsGenius
        return cache.get(lyricsCacheKey(lrclib, genius, trackId))
    }

    /**
     * Ищет текст по источникам (см. [resolve]). [yandexId] и [hint] — трек, текст которого
     * спрашиваем у Яндекса: у недоступного трека это его копия и подсказка копии (не оригинала).
     * LRCLib и Genius ищут по показанному [track].
     */
    suspend fun load(track: Track, yandexId: String = track.id, hint: LyricsHint? = track.lyrics): LyricsResult {
        // Настройки читаются один раз: ключ кэша и список источников согласованы.
        val lrclib = Prefs.lyricsLrclib
        val genius = Prefs.lyricsGenius
        return cache.load(lyricsCacheKey(lrclib, genius, track.id)) {
            resolveRun(
                hint, lrclib, genius,
                fromYandex = { guard { fromYandex(yandexId, hint) } },
                fromLrclib = { guard { fromLrcLib(track) } },
                fromGenius = { guard { fromGenius(track) } },
            )
        }
    }

    /** Один источник в потоке ввода-вывода; сбои сети и разбора — [LyricsException]. */
    private suspend fun guard(block: suspend () -> LyricsResult): LyricsResult =
        withContext(Dispatchers.IO) {
            try {
                block()
            } catch (e: IOException) {
                throw LyricsException("Не удалось загрузить текст. Проверьте соединение")
            } catch (e: IllegalArgumentException) {
                // Ломаный JSON или адрес: сервис прислал не то.
                throw LyricsException(LYRICS_BAD_ANSWER)
            }
        }

    // ------------------------------------------------------------- Яндекс

    /**
     * Форматы по подсказке: без подсказки спрашиваем оба. Сначала с метками времени; пришёл
     * текст без меток — обычный. Как `yandex` на десктопе.
     */
    private suspend fun fromYandex(trackId: String, hint: LyricsHint?): LyricsResult {
        if (!YandexApi.isNumericId(trackId) || ownTrack(trackId)) return LyricsResult.Missing
        val trySynced = hint?.synced ?: true
        val tryPlain = hint?.text ?: true
        if (trySynced) {
            yandexText(trackId, "LRC")?.let { text ->
                val lines = LrcParser.parse(text)
                return if (lines.isNotEmpty()) {
                    LyricsResult.Found(Lyrics(LyricsSource.Yandex, lines, null))
                } else {
                    // Пришёл текст без меток: показываем как обычный.
                    LyricsResult.Found(Lyrics(LyricsSource.Yandex, null, text))
                }
            }
        }
        if (tryPlain) {
            yandexText(trackId, "TEXT")?.let {
                return LyricsResult.Found(Lyrics(LyricsSource.Yandex, null, it))
            }
        }
        return LyricsResult.Missing
    }

    // ------------------------------------------------------------- Яндекс (запросы)

    /** Текст в формате `format` (`LRC` или `TEXT`); `null` — текста нет. */
    private suspend fun yandexText(trackId: String, format: String): String? {
        val token = tokenProvider() ?: throw LyricsException(LYRICS_RELOGIN, relogin = true)
        val ts = System.currentTimeMillis() / 1000
        val url = "${YandexApi.API_BASE}/tracks/$trackId/lyrics?format=$format&timeStamp=$ts" +
            "&sign=${YandexApi.urlEncode(sign(trackId, ts))}"
        val request = Request.Builder()
            .url(url)
            .header("Authorization", "OAuth $token")
            .header("X-Yandex-Music-Client", YandexApi.MUSIC_CLIENT)
            .build()
        val link = http.newCall(request).await().use { resp ->
            when {
                resp.code == 401 -> throw LyricsException(LYRICS_RELOGIN, relogin = true)
                // Нет текста или нет прав на него: не «токен не действует».
                resp.code == 404 || resp.code == 403 -> return null
                !resp.isSuccessful -> throw serverError(resp.code)
                else -> parseYandexLink(readLimited(resp))
            }
        } ?: return null

        // Ссылка подписана сама, хост чужой для токена: токен сюда не передаём.
        val file = Request.Builder().url(link).build()
        return http.newCall(file).await().use { resp ->
            when {
                resp.code == 404 || resp.code == 403 || resp.code == 410 -> null
                !resp.isSuccessful -> throw serverError(resp.code)
                else -> cleanText(readLimited(resp))
            }
        }
    }

    /** `result.downloadUrl`; `null` — текста нет (в ответе `error` или нет ссылки). */
    private fun parseYandexLink(body: String): String? {
        val root = json.parseToJsonElement(body).jsonObject
        val result = root["result"] as? JsonObject
        if (result == null) {
            if (root["error"] != null) return null
            throw LyricsException(LYRICS_BAD_ANSWER)
        }
        val link = (result["downloadUrl"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
        // Чужой хост или не https: такую ссылку не открываем.
        if (!YandexApi.allowedUrl(link)) throw LyricsException(LYRICS_BAD_ANSWER)
        return link
    }

    /** Подпись: HMAC-SHA256 от `trackId + timestamp`, base64 вместе с «=». */
    private fun sign(trackId: String, ts: Long): String =
        try {
            val mac = Mac.getInstance("HmacSHA256").apply {
                init(SecretKeySpec(YandexApi.SIGN_KEY.toByteArray(), "HmacSHA256"))
            }
            java.util.Base64.getEncoder().encodeToString(mac.doFinal("$trackId$ts".toByteArray()))
        } catch (e: GeneralSecurityException) {
            throw LyricsException(LYRICS_BAD_ANSWER)
        }

    // -------------------------------------------------------------- LRCLib

    /** Точное совпадение `/get`, при 404 — `/search`. Запрос без токена. */
    private suspend fun fromLrcLib(track: Track): LyricsResult {
        val title = track.title.trim()
        // LRCLib сверяет одного исполнителя: первого, как на десктопе.
        val artist = track.artists.firstOrNull()?.name?.trim().orEmpty()
        if (title.isEmpty() || artist.isEmpty()) return LyricsResult.Missing
        val seconds = track.durationMs?.let { Math.round(it / 1000.0) }?.takeIf { it in 1..3600 }

        val exact = lrcLibUrl("get") {
            addQueryParameter("track_name", title)
            addQueryParameter("artist_name", artist)
            track.albumTitle?.takeIf { it.isNotEmpty() }?.let { addQueryParameter("album_name", it) }
            seconds?.let { addQueryParameter("duration", it.toString()) }
        }
        val body = lrcLibCall(exact)
        if (body != null) return lrcLibOutcome(parseRecord(json.parseToJsonElement(body)))

        // Точного совпадения нет: ищем по названию и исполнителю (альбом сужает слишком сильно).
        val search = lrcLibUrl("search") {
            addQueryParameter("track_name", title)
            addQueryParameter("artist_name", artist)
        }
        val found = lrcLibCall(search)?.let { text ->
            (json.parseToJsonElement(text) as? JsonArray)?.mapNotNull { parseRecord(it) }
        }.orEmpty()
        return lrcLibOutcome(pick(found, track.durationMs?.let { it / 1000.0 }))
    }

    private fun lrcLibUrl(path: String, params: okhttp3.HttpUrl.Builder.() -> Unit): okhttp3.HttpUrl =
        "$LRCLIB_BASE/$path".toHttpUrl().newBuilder().apply(params).build()

    /** Тело ответа LRCLib; `null` — 404 («не найдено» — штатный ответ), остальные ошибки — исключение. */
    private suspend fun lrcLibCall(url: okhttp3.HttpUrl): String? {
        val request = Request.Builder().url(url).header("User-Agent", USER_AGENT).build()
        return http.newCall(request).await().use { resp ->
            when {
                resp.code == 404 -> null
                resp.code == 429 -> throw LyricsException(
                    "Текст недоступен: сервис LRCLib просит подождать. Повторите позже",
                )
                resp.code >= 500 -> throw LyricsException("Сервис текстов LRCLib временно недоступен")
                !resp.isSuccessful -> throw LyricsException(
                    "Сервис текстов LRCLib ответил неожиданно (код ${resp.code})",
                )
                else -> readLimited(resp, LRCLIB_MAX_BYTES)
            }
        }
    }

    /** Одна запись ответа LRCLib. */
    private class Record(
        val duration: Double?,
        val instrumental: Boolean,
        val plain: String?,
        val synced: String?,
    )

    private fun parseRecord(element: JsonElement): Record? {
        val obj = element as? JsonObject ?: return null
        fun text(key: String): String? =
            (obj[key] as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() }
        return Record(
            duration = (obj["duration"] as? JsonPrimitive)?.doubleOrNull,
            instrumental = obj["instrumental"].strictBoolean() == true,
            plain = text("plainLyrics"),
            synced = text("syncedLyrics"),
        )
    }

    /**
     * Запись из `search`: длительность в пределах допуска, с метками
     * предпочтительнее, затем ближайшая по длительности. Без нашей длительности
     * сверять нечем — берётся первая с текстом.
     */
    private fun pick(records: List<Record>, ours: Double?): Record? =
        records
            .filter { it.instrumental || it.plain != null || it.synced != null }
            .filter { r ->
                val theirs = r.duration
                when {
                    ours == null -> true
                    theirs == null -> false
                    else -> Math.abs(ours - theirs) <= DURATION_TOLERANCE
                }
            }
            .minWithOrNull(
                compareBy<Record>(
                    { it.synced == null },
                    { r ->
                        val theirs = r.duration
                        if (ours != null && theirs != null) Math.abs(ours - theirs) else 0.0
                    },
                ),
            )

    private fun lrcLibOutcome(record: Record?): LyricsResult {
        record ?: return LyricsResult.Missing
        if (record.instrumental) return LyricsResult.Instrumental
        val synced = record.synced?.let(LrcParser::parse)?.takeIf { it.isNotEmpty() }
        if (synced == null && record.plain == null) return LyricsResult.Missing
        return LyricsResult.Found(Lyrics(LyricsSource.LrcLib, synced, record.plain))
    }

    // -------------------------------------------------------------- Genius

    /** Первый исполнитель и название показанного трека; запрос без токена пользователя. */
    private suspend fun fromGenius(track: Track): LyricsResult =
        genius.fetch(track.title.trim(), track.artists.firstOrNull()?.name?.trim().orEmpty())

    // ------------------------------------------------------------- общее

    private fun serverError(code: Int): LyricsException =
        LyricsException(
            if (code >= 500 || code == 429) {
                "Сервис текстов временно недоступен. Повторите позже"
            } else {
                LYRICS_BAD_ANSWER
            },
        )

    /** Тело ответа не больше [limit] байт; больше — ответ считаем неправильным. */
    private fun readLimited(resp: Response, limit: Long = MAX_BYTES): String {
        val source = resp.body?.source() ?: return ""
        source.request(limit + 1)
        if (source.buffer.size > limit) throw LyricsException(LYRICS_BAD_ANSWER)
        return source.buffer.readUtf8()
    }

    companion object {
        const val CACHE_SIZE = 30
        private const val MAX_BYTES = 256L * 1024
        private const val LRCLIB_MAX_BYTES = 1024L * 1024
        private const val DURATION_TOLERANCE = 2.0
        private const val LRCLIB_BASE = "https://lrclib.net/api"
        private const val USER_AGENT = "Plastinka/0.1 Android"

        /**
         * Токен приложения Genius (Client Access Token): публичное значение открытого приложения
         * проекта, не секрет пользователя. Уходит только на api.genius.com, в логи и ошибки не пишется.
         */
        private const val GENIUS_TOKEN = "pNbjeiZgOP0vWf6enaiARsqOjuTafUkbQS1MuGwhG8FzB0UZ1pxidhtvU1K8lxJF"

        /** Текст файла: без BOM и `\r`, пустой — `null`. */
        fun cleanText(text: String): String? {
            val cleaned = text.removePrefix("\uFEFF").replace("\r", "")
            return cleaned.takeIf { it.isNotBlank() }
        }
    }
}

/** Выполнить вызов без блокировки потока: отмена корутины отменяет и запрос. */
internal suspend fun Call.await(): Response = suspendCancellableCoroutine { cont ->
    cont.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
            if (cont.isActive) cont.resumeWithException(e)
        }

        override fun onResponse(call: Call, response: Response) {
            // Корутина уже отменена: ответ закрываем сами.
            if (cont.isActive) cont.resume(response) else response.close()
        }
    })
}
