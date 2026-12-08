package ru.plastinka.data

import kotlinx.coroutines.delay
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import java.util.concurrent.TimeUnit

/** Тексты Genius: последний источник обычного текста. Перевод `src/lyrics/genius.rs`. */

private const val SEARCH_URL = "https://api.genius.com/search"
private const val SEARCH_PAGE = "20"
private const val HOST = "genius.com"
private const val MAX_SEARCH_BYTES = 1024L * 1024
private const val MAX_PAGE_BYTES = 2L * 1024 * 1024
private const val MAX_REDIRECTS = 5
private const val MIN_GAP_MS = 2000L

/** Песня из ответа поиска. */
internal data class GeniusHit(
    val title: String,
    val url: String,
    /** Основные исполнители (`primary_artist`, `primary_artists`). */
    val primary: List<String>,
    val featured: List<String>,
    val instrumental: Boolean,
    /** Текст есть и запись не скрыта. */
    val complete: Boolean,
)

/** Слова, по которым название — другая версия песни. */
private val VERSION_WORDS = listOf(
    "remix", "rmx", "live", "acoustic", "clean", "demo", "edit", "version", "remake", "cover",
    "extended", "slowed", "sped", "instrumental", "karaoke", "tribute", "ost",
)

/** Пометки, которые на текст не влияют. */
private val HARMLESS_WORDS = listOf("remaster", "remastered", "mono", "stereo", "deluxe", "bonus")

/** Разобранное название или имя: части до скобок и в скобках. */
internal class GeniusName(
    /** Нормализованные варианты: до скобок и скобки без пометок версии. */
    val variants: Set<String>,
    /** Всё вместе, без скобок. */
    val full: String,
    /** Пометки версии из скобок. */
    val versions: Set<String>,
)

// ------------------------------------------------------------------ адреса

/** Адрес страницы песни: только `https://genius.com/...` без логина и порта. */
internal fun isGeniusPage(url: HttpUrl): Boolean =
    url.scheme == "https" && url.host == HOST && url.username.isEmpty() && url.password.isEmpty() &&
        url.port == 443

/** Можно ли показывать и открывать этот адрес как ссылку на песню. */
internal fun isGeniusPageUrl(text: String): Boolean =
    text.toHttpUrlOrNull()?.let(::isGeniusPage) == true

/** Тексты ошибок по коду ответа Genius (токена в них нет по построению). */
internal fun geniusStatusError(code: Int): LyricsException =
    LyricsException(
        when {
            code == 429 -> "Genius временно ограничил запросы. Повторите позже"
            code >= 500 -> "Genius временно недоступен"
            else -> "Genius ответил неожиданно (код $code)"
        },
    )

// ------------------------------------------------------------------ поиск

private fun JsonElement?.string(): String? = (this as? JsonPrimitive)?.takeIf { it.isString }?.content

/** Ответ поиска: битый JSON или нет `response.hits` — «непонятный ответ». */
internal fun parseGeniusHits(body: String): List<GeniusHit> {
    val root = try {
        Json.parseToJsonElement(body)
    } catch (e: IllegalArgumentException) {
        throw LyricsException(LYRICS_BAD_ANSWER)
    }
    val hits = ((root as? JsonObject)?.get("response") as? JsonObject)?.get("hits") as? JsonArray
        ?: throw LyricsException(LYRICS_BAD_ANSWER)
    return hits.mapNotNull(::parseGeniusHit)
}

private fun parseGeniusHit(element: JsonElement): GeniusHit? {
    val hit = element as? JsonObject ?: return null
    val kind = hit["type"].string()
    if (kind != null && kind != "song") return null
    val result = hit["result"] as? JsonObject ?: return null
    fun names(key: String): List<String> =
        (result[key] as? JsonArray)?.mapNotNull { (it as? JsonObject)?.get("name").string() }.orEmpty()
    val primary = names("primary_artists") +
        listOfNotNull(((result["primary_artist"] as? JsonObject)?.get("name")).string())
    val state = result["lyrics_state"].string()
    // Поле есть, но не строка: как на десктопе (`as_str` даёт `None`), считаем «текст есть».
    val complete = state == null || state == "complete"
    return GeniusHit(
        title = result["title"].string() ?: return null,
        url = result["url"].string() ?: return null,
        primary = primary,
        featured = names("featured_artists"),
        instrumental = result["instrumental"].strictBoolean() == true,
        complete = complete && result["hidden"].strictBoolean() != true,
    )
}

/** Нормализация: нижний регистр, `ё` как `е`, `&` как `and`, только буквы и цифры через пробел. */
internal fun geniusNorm(text: String): String {
    val out = StringBuilder()
    var gap = false
    text.replace("&", " and ").lowercase().codePoints().forEach { cp ->
        val code = if (cp == 'ё'.code) 'е'.code else cp
        if (Character.isLetterOrDigit(code)) {
            if (gap && out.isNotEmpty()) out.append(' ')
            gap = false
            out.appendCodePoint(code)
        } else {
            gap = true
        }
    }
    return out.toString()
}

/** Режет строку в нижнем регистре на первой пометке «feat.», «ft.» и т. п. */
internal fun cutFeat(lower: String): String {
    val padded = " $lower "
    val end = listOf(" feat.", " feat ", " ft.", " ft ", " featuring ", " при уч")
        .map { padded.indexOf(it) }
        .filter { it >= 0 }
        .minOrNull() ?: padded.length
    return padded.substring(0, end).trim()
}

/** Делит строку на текст вне скобок и сегменты в скобках `()` и `[]`. */
internal fun splitBrackets(raw: String): Pair<String, List<String>> {
    val outside = StringBuilder()
    val inside = ArrayList<StringBuilder>()
    var depth = 0
    for (ch in raw) {
        when {
            ch == '(' || ch == '[' -> {
                if (depth == 0) {
                    inside.add(StringBuilder())
                    outside.append(' ')
                }
                depth++
            }
            (ch == ')' || ch == ']') && depth > 0 -> {
                depth--
                if (depth == 0) outside.append(' ')
            }
            depth == 0 -> outside.append(ch)
            else -> inside.lastOrNull()?.append(ch)
        }
    }
    return outside.toString() to inside.map { it.toString() }
}

/** Текст до скобок и пометки «feat.», в нижнем регистре, с пунктуацией. */
internal fun plainPart(raw: String): String = cutFeat(splitBrackets(raw).first.lowercase())

internal fun parseGeniusName(raw: String): GeniusName {
    val (outside, inside) = splitBrackets(raw)
    val base = geniusNorm(cutFeat(outside.lowercase()))
    val variants = LinkedHashSet<String>()
    val versions = LinkedHashSet<String>()
    val full = mutableListOf(base)
    if (base.isNotEmpty()) variants.add(base)
    for (segment in inside) {
        val text = geniusNorm(segment)
        val words = text.split(' ').filter { it.isNotEmpty() }
        val isFeat = words.firstOrNull() in listOf("feat", "ft", "featuring") || text.startsWith("при уч")
        if (words.isEmpty() || isFeat || words.any { it in HARMLESS_WORDS }) continue
        full.add(text)
        val marks = VERSION_WORDS.filter { it in words }
        when {
            marks.isNotEmpty() -> versions.addAll(marks)
            // Одни цифры в скобках — год издания.
            words.all { w -> w.all { it in '0'..'9' } } -> versions.add("year")
            else -> variants.add(text)
        }
    }
    return GeniusName(variants, full.filter { it.isNotEmpty() }.joinToString(" "), versions)
}

internal fun geniusNamesMatch(ours: List<GeniusName>, theirs: List<String>): Boolean =
    theirs.map(::parseGeniusName).any { their ->
        ours.any { our -> our.variants.any { it in their.variants } || (our.full.isNotEmpty() && our.full == their.full) }
    }

/** Переводы и романизации Genius лежат под «исполнителем» `Genius …`. */
private fun isGeniusMeta(name: String): Boolean {
    val lower = name.trim().lowercase()
    return lower == "genius" || lower.startsWith("genius ")
}

/** Исполнители из запроса: вся строка и части через запятую. */
private fun artistsOf(artist: String): List<GeniusName> =
    (listOf(artist) + artist.split(',')).filter { it.isNotBlank() }.map(::parseGeniusName)

/** Запрос поиска: название и первый исполнитель без скобок и «feat.». */
internal fun geniusSearchQuery(title: String, artist: String): String {
    val first = artist.split(',').first()
    // Название впереди: так поиск Genius ставит нужную песню выше (проверено на русских треках).
    return "${plainPart(title)} ${plainPart(first)}".split(Regex("\\s+")).filter { it.isNotEmpty() }.joinToString(" ")
}

/** Выбор песни: исполнитель, название и версия совпадают, текст есть. */
internal fun pickGeniusHit(hits: List<GeniusHit>, title: String, artist: String): GeniusHit? {
    val ours = parseGeniusName(title)
    val artists = artistsOf(artist)
    return hits
        .filter { it.complete }
        .filter { hit -> hit.primary.none(::isGeniusMeta) }
        .filter { hit -> geniusNamesMatch(artists, hit.primary) || geniusNamesMatch(artists, hit.featured) }
        .filter { hit ->
            val theirs = parseGeniusName(hit.title)
            theirs.versions == ours.versions &&
                (ours.variants.any { it in theirs.variants } || (ours.full.isNotEmpty() && ours.full == theirs.full))
        }
        // Первый по выдаче; среди равных по совпадению — с коротким названием.
        .minByOrNull { it.title.codePointCount(0, it.title.length) }
}

// ----------------------------------------------------------------- страница

private const val CONTAINER_MARK = "data-lyrics-container=\"true\""
private const val EXCLUDE_MARK = "data-exclude-from-selection=\"true\""

/** Текст песни из HTML страницы: блоки `data-lyrics-container`. `null` — текста нет. */
internal fun extractGeniusLyrics(html: String): String? {
    val raw = StringBuilder()
    var from = 0
    while (true) {
        val pos = html.indexOf(CONTAINER_MARK, from)
        if (pos < 0) break
        // Конец открывающего тега контейнера.
        val tagEnd = html.indexOf('>', pos + CONTAINER_MARK.length)
        if (tagEnd < 0) break
        from = readContainer(html, tagEnd + 1, raw)
        raw.append('\n')
    }
    val lines = ArrayList<String>()
    for (line in decodeEntities(raw.toString()).lines().map { it.trim() }) {
        // Служебные строки `[Текст песни «…»]` и метки частей `[Verse 1]`.
        if (line.startsWith('[') && line.endsWith(']')) continue
        if (line.isEmpty() && (lines.lastOrNull() ?: "").isEmpty()) continue
        lines.add(line)
    }
    while (lines.lastOrNull()?.isEmpty() == true) lines.removeAt(lines.lastIndex)
    return lines.takeIf { it.isNotEmpty() }?.joinToString("\n")
}

/**
 * Читает содержимое контейнера с позиции [start] до его закрывающего `</div>`; текст кладёт в
 * [out]. Возвращает позицию, где чтение кончилось.
 */
private fun readContainer(body: String, start: Int, out: StringBuilder): Int {
    // Глубина `<div>`: внутри контейнера она 1.
    var depth = 1
    // Глубина открытого блока `data-exclude-from-selection`: пока он открыт, текст и `<br>` пропускаются.
    var skip: Int? = null
    var pos = start
    while (pos < body.length) {
        val lt = body.indexOf('<', pos)
        if (lt < 0) {
            // Тегов больше нет: остаток — текст.
            if (skip == null) pushText(out, body, pos, body.length)
            return body.length
        }
        if (skip == null) pushText(out, body, pos, lt)
        val gt = body.indexOf('>', lt)
        if (gt < 0) return body.length
        val tag = body.substring(lt + 1, gt)
        pos = gt + 1
        val closing = tag.startsWith('/')
        val name = tag.trimStart('/').takeWhile { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' }.lowercase()
        when {
            name == "br" && !closing -> if (skip == null) out.append('\n')
            name == "div" && !closing -> {
                depth++
                if (skip == null && tag.contains(EXCLUDE_MARK)) skip = depth
            }
            name == "div" && closing -> {
                depth = maxOf(depth - 1, 0)
                if (skip != null && depth < skip) skip = null
                if (depth == 0) return pos
            }
        }
    }
    return body.length
}

/** Текст между тегами: переводы строк в исходнике HTML — обычные пробелы. */
private fun pushText(out: StringBuilder, text: String, from: Int, to: Int) {
    for (i in from until to) {
        val ch = text[i]
        out.append(if (ch == '\n' || ch == '\r' || ch == '\t') ' ' else ch)
    }
}

/** Сущности HTML за один проход (без двойного раскодирования). */
internal fun decodeEntities(text: String): String {
    val out = StringBuilder(text.length)
    var pos = 0
    while (true) {
        val amp = text.indexOf('&', pos)
        if (amp < 0) break
        out.append(text, pos, amp)
        val decoded = entity(text, amp)
        if (decoded != null) {
            out.appendCodePoint(decoded.first)
            pos = amp + decoded.second
        } else {
            out.append('&')
            pos = amp + 1
        }
    }
    out.append(text, pos, text.length)
    return out.toString()
}

/** Сущность, начинающаяся с `&` в позиции [start]: символ и длина. `;` ищется не дальше 12 символов. */
private fun entity(text: String, start: Int): Pair<Int, Int>? {
    var semi = -1
    for (i in 0 until minOf(12, text.length - start)) {
        if (text[start + i] == ';') {
            semi = i
            break
        }
    }
    if (semi < 0) return null
    val name = text.substring(start + 1, start + semi)
    val code: Int = when (name) {
        "amp" -> '&'.code
        "lt" -> '<'.code
        "gt" -> '>'.code
        "quot" -> '"'.code
        "apos" -> '\''.code
        "nbsp" -> ' '.code
        else -> {
            if (!name.startsWith('#')) return null
            val number = name.substring(1)
            val hex = number.startsWith('x') || number.startsWith('X')
            val digits = if (hex) number.substring(1) else number
            val valid = digits.isNotEmpty() && digits.all {
                it in '0'..'9' || (hex && (it in 'a'..'f' || it in 'A'..'F'))
            }
            if (!valid) return null
            digits.toLongOrNull(if (hex) 16 else 10)?.takeIf { it in 0..0x10FFFF && it !in 0xD800..0xDFFF }
                ?.toInt() ?: return null
        }
    }
    return code to semi + 1
}

// ------------------------------------------------------------------- запросы

/** Пауза между запросами к Genius: не чаще одного в 2 секунды на процесс. */
internal object GeniusThrottle {
    private val gate = Mutex()
    private var lastMs: Long? = null

    /** Сколько ещё ждать, если прошлый запрос был в [last], а сейчас [now]. */
    fun wait(last: Long?, now: Long): Long = if (last == null) 0 else maxOf(MIN_GAP_MS - (now - last), 0)

    suspend fun pause() {
        gate.withLock {
            val wait = wait(lastMs, now())
            if (wait > 0) delay(wait)
            lastMs = now()
        }
    }

    private fun now(): Long = System.nanoTime() / 1_000_000
}

/** Genius: поиск песни и разбор страницы. Токен приложения уходит только на `api.genius.com`. */
internal class GeniusSource(
    http: OkHttpClient,
    private val token: String,
    private val userAgent: String,
) {
    // Редиректы разбираем сами: 3xx приходит как обычный ответ.
    private val http = http.newBuilder()
        .callTimeout(20, TimeUnit.SECONDS)
        .followRedirects(false)
        .followSslRedirects(false)
        .build()

    suspend fun fetch(title: String, artist: String): LyricsResult {
        val query = geniusSearchQuery(title, artist)
        if (token.isBlank() || query.isEmpty()) return LyricsResult.Missing
        val hit = pickGeniusHit(search(query), title, artist) ?: return LyricsResult.Missing
        if (hit.instrumental) return LyricsResult.Instrumental
        val url = hit.url.toHttpUrlOrNull()?.takeIf(::isGeniusPage) ?: return LyricsResult.Missing
        val html = fetchPage(url) ?: return LyricsResult.Missing
        val plain = extractGeniusLyrics(html) ?: return LyricsResult.Missing
        return LyricsResult.Found(Lyrics(LyricsSource.Genius, null, plain, hit.url))
    }

    private suspend fun search(query: String): List<GeniusHit> {
        val url = SEARCH_URL.toHttpUrl().newBuilder()
            .addQueryParameter("q", query)
            .addQueryParameter("per_page", SEARCH_PAGE)
            .build()
        GeniusThrottle.pause()
        val request = Request.Builder().url(url)
            .header("Authorization", "Bearer $token")
            .header("User-Agent", userAgent)
            .build()
        val body = http.newCall(request).await().use { resp ->
            when {
                resp.code == 401 || resp.code == 403 -> throw LyricsException("Genius не принял токен приложения")
                !resp.isSuccessful -> throw geniusStatusError(resp.code)
                else -> readBounded(resp, MAX_SEARCH_BYTES)
            }
        }
        return parseGeniusHits(body)
    }

    /** Страница песни; `null` — страницы нет (404). Токен сюда не уходит. */
    private suspend fun fetchPage(first: HttpUrl): String? {
        var url = first
        repeat(MAX_REDIRECTS + 1) {
            GeniusThrottle.pause()
            val request = Request.Builder().url(url).header("User-Agent", userAgent).build()
            val next = http.newCall(request).await().use { resp ->
                when {
                    resp.isRedirect -> {
                        // Переход только на genius.com по https, результат снова проверяется.
                        val location = resp.header("Location")?.let { url.resolve(it) }
                        location?.takeIf(::isGeniusPage) ?: throw LyricsException(LYRICS_BAD_ANSWER)
                    }
                    resp.code == 404 -> return null
                    !resp.isSuccessful -> throw geniusStatusError(resp.code)
                    else -> return readBounded(resp, MAX_PAGE_BYTES)
                }
            }
            url = next
        }
        throw LyricsException(LYRICS_BAD_ANSWER)
    }

    /** Тело не больше [limit] байт; больше — ответ считаем неправильным. */
    private fun readBounded(resp: Response, limit: Long): String {
        val source = resp.body?.source() ?: return ""
        source.request(limit + 1)
        if (source.buffer.size > limit) throw LyricsException(LYRICS_BAD_ANSWER)
        return source.buffer.readUtf8()
    }
}
