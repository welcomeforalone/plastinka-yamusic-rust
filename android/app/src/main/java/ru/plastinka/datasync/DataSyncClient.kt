package ru.plastinka.datasync

import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull
import okhttp3.Call
import okhttp3.Callback
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import ru.plastinka.data.readLimited
import java.io.IOException
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException

/**
 * REST API Yandex DataSync (спека `docs/api/datasync.md`, §3). Работаем только с
 * контекстом `app` и одной базой `plastinka_stats`; `user` не трогаем никогда.
 * Заголовок `Authorization: OAuth …` уходит только на `cloud-api.yandex.net`:
 * токен не попадает в адрес, `toString`, журнал и тексты ошибок.
 */

/** Адрес нашей базы в контексте `app`. */
const val DATASYNC_DATABASE_URL = "https://cloud-api.yandex.net/v1/data/app/databases/plastinka_stats"

/** Снимок и любой ответ больше — не наши (1 МиБ). */
const val DATASYNC_MAX_BODY = 1024 * 1024

/** Ошибки синхронизации. Тексты — для пользователя (только в строке настроек); токена и адресов в них нет. */
sealed class SyncError(val text: String) {
    /** 401 и 403: токен Музыки не годится для DataSync. На вход не ведём. */
    data object Denied : SyncError("Яндекс не дал доступ к синхронизации")
    data object RateLimited : SyncError("DataSync временно недоступен, повторим позже")
    data object TooLarge : SyncError("Данных слишком много для синхронизации")

    /** Три раза подряд устаревшая ревизия. */
    data object WriteFailed : SyncError("Не удалось записать, повторим позже")

    /** Сеть, TLS, таймаут, 5xx. */
    data object Unavailable : SyncError("Не удалось связаться с Яндексом, повторим позже")
    data class UnexpectedStatus(val code: Int) : SyncError("Синхронизация вернула неожиданный ответ (код $code)")
    data object InvalidResponse : SyncError("Яндекс прислал непонятный ответ")

    /** Внутреннее: 404. Базы нет — её создают и повторяют один раз. */
    data object NotFound : SyncError("Базы синхронизации нет")

    /** Внутреннее: 409, ревизия устарела. */
    data object Conflict : SyncError("Ревизия базы устарела")

    override fun toString(): String = text

    /** Доступа нет: таймер не повторяет до следующего запуска, кнопка — да. */
    val isDenied: Boolean get() = this == Denied

    /** Не раньше чем через сколько миллисекунд пробовать снова (`null` — по расписанию). */
    val retryAfterMs: Long? get() = if (this == RateLimited) RETRY_LATER_MS else null

    companion object {
        const val RETRY_LATER_MS = 15 * 60 * 1000L

        /** Ошибка по коду ответа DataSync. */
        fun fromStatus(status: Int): SyncError = when (status) {
            401, 403 -> Denied
            404 -> NotFound
            409 -> Conflict
            413 -> TooLarge
            423, 429 -> RateLimited
            in 500..599 -> Unavailable
            else -> UnexpectedStatus(status)
        }
    }
}

/** Исключение транспорта: несёт только [SyncError] (без токена и адреса). */
class SyncFailure(val error: SyncError) : Exception(error.text)

/** Значение поля записи. DataSync знает и другие типы, мы пишем и читаем только эти два. */
sealed class FieldValue {
    data class Text(val value: String) : FieldValue()
    data class Num(val value: Long) : FieldValue()
}

/** Запись коллекции: поля по порядку. */
data class Record(val collection: String, val id: String, val fields: List<Pair<String, FieldValue>>) {
    fun text(field: String): String? = (value(field) as? FieldValue.Text)?.value

    fun int(field: String): Long? = (value(field) as? FieldValue.Num)?.value

    private fun value(field: String): FieldValue? = fields.firstOrNull { it.first == field }?.second
}

/** Снимок базы: ревизия и все записи. */
data class Snapshot(val revision: Long? = null, val records: List<Record> = emptyList())

/** Одно изменение: записать запись целиком или удалить её. */
sealed class Change {
    data class Set(val record: Record) : Change()
    data class Delete(val collection: String, val id: String) : Change()
}

/** Набор изменений с идентификатором: повтор с тем же `id` безопасен. */
data class Delta(val id: String, val changes: List<Change>) {
    /**
     * Тело `POST …/deltas`: компактно, ключи объектов по алфавиту (как у
     * десктопа, `serde_json` без `preserve_order`).
     */
    fun toJson(): String = buildString {
        append("{\"changes\":[")
        changes.forEachIndexed { index, change ->
            if (index > 0) append(',')
            when (change) {
                is Change.Set -> {
                    append("{\"change_type\":\"set\",\"changes\":[")
                    change.record.fields.forEachIndexed { i, (name, value) ->
                        if (i > 0) append(',')
                        append("{\"change_type\":\"set\",\"field_id\":").append(jsonQuote(name))
                        append(",\"value\":")
                        when (value) {
                            is FieldValue.Text ->
                                append("{\"string\":").append(jsonQuote(value.value)).append(",\"type\":\"string\"}")
                            is FieldValue.Num -> append("{\"integer\":${value.value},\"type\":\"integer\"}")
                        }
                        append('}')
                    }
                    append("],\"collection_id\":").append(jsonQuote(change.record.collection))
                    append(",\"record_id\":").append(jsonQuote(change.record.id)).append('}')
                }
                is Change.Delete -> {
                    append("{\"change_type\":\"delete\",\"collection_id\":").append(jsonQuote(change.collection))
                    append(",\"record_id\":").append(jsonQuote(change.id)).append('}')
                }
            }
        }
        append("],\"delta_id\":").append(jsonQuote(id)).append('}')
    }
}

/** Строка JSON как у `serde_json`: экранируются `"`, `\` и управляющие символы, остальное как есть. */
fun jsonQuote(text: String): String = buildString(text.length + 2) {
    append('"')
    for (ch in text) {
        when {
            ch == '"' -> append("\\\"")
            ch == '\\' -> append("\\\\")
            ch == '\b' -> append("\\b")
            ch == '\u000c' -> append("\\f")
            ch == '\n' -> append("\\n")
            ch == '\r' -> append("\\r")
            ch == '\t' -> append("\\t")
            ch.code < 0x20 -> append("\\u00").append("%02x".format(java.util.Locale.ROOT, ch.code))
            else -> append(ch)
        }
    }
    append('"')
}

/** Что умеет сеть. Настоящая реализация — [RealDataSync]; в тестах — поддельная база в памяти. Ошибки — [SyncFailure]. */
interface DataSyncTransport {
    /** Ревизия базы. `null` — базы нет (404). */
    suspend fun info(token: String): Long?

    /** Создаёт базу. «Уже есть» — не ошибка. */
    suspend fun create(token: String)

    /** Все записи. [SyncError.NotFound] — базы нет. */
    suspend fun snapshot(token: String): Snapshot

    /** Записывает изменения при ревизии [revision]. [SyncError.Conflict] — ревизия устарела. Ответ — новая ревизия, если сервер её прислал. */
    suspend fun push(token: String, revision: Long, delta: Delta): Long?
}

/** Настоящий DataSync. [http] — клиент без переходов по редиректам. */
class RealDataSync(
    private val http: OkHttpClient,
    private val baseUrl: String = DATASYNC_DATABASE_URL,
) : DataSyncTransport {

    override fun toString(): String = "RealDataSync"

    private suspend fun call(
        method: String,
        path: String,
        token: String,
        revision: Long? = null,
        body: String? = null,
    ): Response {
        // Токен с недопустимыми для заголовка знаками — не токен; текст ошибки OkHttp
        // содержал бы значение заголовка, поэтому проверяем сами.
        if (token.isEmpty() || token.any { it.code !in 0x21..0x7e }) throw SyncFailure(SyncError.Denied)
        val builder = Request.Builder()
            .url((baseUrl + path).toHttpUrl())
            .header("Authorization", "OAuth $token")
            .header("Accept", "application/json")
        if (revision != null) builder.header("If-Match", revision.toString())
        val requestBody = when {
            body != null -> body.toRequestBody("application/json".toMediaType())
            method == "PUT" -> ByteArray(0).toRequestBody(null)
            else -> null
        }
        builder.method(method, requestBody)
        return try {
            http.newCall(builder.build()).await()
        } catch (_: IOException) {
            throw SyncFailure(SyncError.Unavailable)
        }
    }

    override suspend fun info(token: String): Long? = call("GET", "", token).use { response ->
        if (response.code == 404) return null
        if (!response.isSuccessful) throw SyncFailure(SyncError.fromStatus(response.code))
        val etag = etagRevision(response)
        val text = readBody(response)
        val fromBody = try {
            (Json.parseToJsonElement(text) as? JsonObject)?.get("revision")?.let(::lenientLong)
        } catch (_: SerializationException) {
            null
        }
        fromBody ?: etag ?: throw SyncFailure(SyncError.InvalidResponse)
    }

    override suspend fun create(token: String) {
        call("PUT", "", token).use { response ->
            // 201 — создана, 200 — уже есть.
            if (response.code != 200 && response.code != 201) {
                throw SyncFailure(SyncError.fromStatus(response.code))
            }
        }
    }

    override suspend fun snapshot(token: String): Snapshot = call("GET", "/snapshot", token).use { response ->
        if (!response.isSuccessful) throw SyncFailure(SyncError.fromStatus(response.code))
        parseSnapshot(readBody(response))
    }

    override suspend fun push(token: String, revision: Long, delta: Delta): Long? =
        call("POST", "/deltas", token, revision, delta.toJson()).use { response ->
            if (response.code != 200 && response.code != 201) {
                throw SyncFailure(SyncError.fromStatus(response.code))
            }
            etagRevision(response)
        }

    /** Тело не больше 1 МиБ. Обрыв — «недоступен», слишком большое — «непонятный ответ». */
    private fun readBody(response: Response): String = try {
        response.readLimited(DATASYNC_MAX_BODY) ?: throw SyncFailure(SyncError.InvalidResponse)
    } catch (_: IOException) {
        throw SyncFailure(SyncError.Unavailable)
    }

    /** Новая ревизия из заголовка `ETag` (возможно в кавычках). */
    private fun etagRevision(response: Response): Long? =
        response.header("ETag")?.trim()?.removePrefix("W/")?.trim('"')?.toLongOrNull()?.takeIf { it >= 0 }
}

/** Выполнить вызов без блокировки потока: отмена корутины отменяет и запрос. */
private suspend fun Call.await(): Response = suspendCancellableCoroutine { cont ->
    cont.invokeOnCancellation { cancel() }
    enqueue(object : Callback {
        override fun onFailure(call: Call, e: IOException) {
            if (cont.isActive) cont.resumeWithException(e)
        }

        override fun onResponse(call: Call, response: Response) {
            if (cont.isActive) cont.resume(response) else response.close()
        }
    })
}

/** Неотрицательное число из JSON-числа или строки. */
internal fun lenientLong(value: JsonElement): Long? {
    val primitive = value as? JsonPrimitive ?: return null
    if (primitive is kotlinx.serialization.json.JsonNull) return null
    val number = if (primitive.isString) primitive.content.trim().toLongOrNull() else primitive.longOrNull
    return number
}

private fun lenientUnsigned(value: JsonElement): Long? = lenientLong(value)?.takeIf { it >= 0 }

/**
 * Снимок. Форма ответа не проверена вживую, поэтому разбор терпимый: записи
 * могут лежать в `records.items` или прямо в `records`; запись или поле, которых
 * мы не понимаем, пропускаются. Ответ совсем без списка записей — ошибка
 * [SyncError.InvalidResponse]: принять его за пустую базу значит не восстановить
 * свои дни и затереть их выгрузкой.
 */
fun parseSnapshot(body: String): Snapshot {
    val root = try {
        Json.parseToJsonElement(body)
    } catch (_: SerializationException) {
        throw SyncFailure(SyncError.InvalidResponse)
    } catch (_: IllegalArgumentException) {
        throw SyncFailure(SyncError.InvalidResponse)
    } as? JsonObject ?: throw SyncFailure(SyncError.InvalidResponse)
    val revision = root["revision"]?.let(::lenientUnsigned)
    val items = when (val records = root["records"]) {
        is JsonArray -> records
        is JsonObject -> records["items"] as? JsonArray
        else -> null
    } ?: throw SyncFailure(SyncError.InvalidResponse)
    return Snapshot(revision, items.mapNotNull(::parseRecord))
}

private fun parseRecord(value: JsonElement): Record? {
    val obj = value as? JsonObject ?: return null
    val collection = (obj["collection_id"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    val id = (obj["record_id"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    val fields = (obj["fields"] as? JsonArray)?.mapNotNull(::parseField).orEmpty()
    return Record(collection, id, fields)
}

private fun parseField(value: JsonElement): Pair<String, FieldValue>? {
    val obj = value as? JsonObject ?: return null
    val name = (obj["field_id"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    val inner = obj["value"] as? JsonObject ?: return null
    val kind = (inner["type"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null
    val parsed = when (kind) {
        "string" -> FieldValue.Text((inner["string"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return null)
        "integer" -> FieldValue.Num(lenientLong(inner["integer"] ?: return null) ?: return null)
        else -> return null
    }
    return name to parsed
}
