package ru.plastinka.offline

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import ru.plastinka.data.Loudness
import ru.plastinka.data.Track
import ru.plastinka.playback.QueueSnapshotStore

/** Почему копия хранится. Причин может быть несколько; без причин копия удаляется. */
enum class Reason(val key: String) {
    Like("like"),
    Manual("manual"),
    Played("played"),
}

/** Копия трека на устройстве. Только метаданные: адресов потока и токена здесь нет. */
data class OfflineEntry(
    val id: String,
    val reasons: Set<Reason>,
    /** Размер файла, байт: файл с другим размером считается битым. */
    val size: Long,
    val codec: String = "",
    val kbps: Int = 0,
    /** Чей звук лежит в файле: `yandex:<номер>` или `direct` (прямая ссылка FckCensor); пусто — неизвестно. */
    val source: String = "",
    val savedAt: Long = 0,
    val playedAt: Long = 0,
    /** Место в «Мне нравится», 0 — самый новый лайк: старые вытесняются первыми. */
    val likeRank: Int = Int.MAX_VALUE,
    /** Громкость того, что лежит в файле (для нормализации). */
    val loudness: Loudness? = null,
    /** Сведения для показа без сети; `null` — индекс восстановлен по файлам. */
    val track: Track? = null,
)

/** Трек, который ещё надо скачать по просьбе пользователя («Скачать») или после прослушивания. */
data class Wanted(
    val id: String,
    val reasons: Set<Reason>,
    val track: Track?,
    val playedAt: Long = 0,
)

/** Содержимое `index.json`. */
data class OfflineIndex(
    val entries: Map<String, OfflineEntry> = emptyMap(),
    /** Порядок вставки сохраняется: ручные скачиваются в порядке нажатий. */
    val wanted: Map<String, Wanted> = emptyMap(),
    /** Лайки, удалённые из скачанного вручную: сами больше не скачиваются. */
    val excluded: Set<String> = emptySet(),
) {
    val usedBytes: Long get() = entries.values.sumOf { it.size }
}

/** Разбор и запись `index.json`. */
object OfflineIndexJson {
    const val VERSION = 1

    private val json = Json { ignoreUnknownKeys = true }

    fun encode(index: OfflineIndex): String = buildJsonObject {
        put("v", VERSION)
        put(
            "entries",
            buildJsonArray {
                index.entries.values.forEach { e ->
                    add(
                        buildJsonObject {
                            put("id", e.id)
                            put("reasons", reasons(e.reasons))
                            put("size", e.size)
                            put("codec", e.codec)
                            put("kbps", e.kbps)
                            put("source", e.source)
                            put("saved", e.savedAt)
                            put("played", e.playedAt)
                            put("rank", e.likeRank)
                            e.loudness?.let {
                                put("loud", buildJsonObject { put("i", it.integrated); put("tp", it.truePeak) })
                            }
                            e.track?.let { put("track", QueueSnapshotStore.encodeTrack(it)) }
                        },
                    )
                }
            },
        )
        put(
            "wanted",
            buildJsonArray {
                index.wanted.values.forEach { w ->
                    add(
                        buildJsonObject {
                            put("id", w.id)
                            put("reasons", reasons(w.reasons))
                            put("played", w.playedAt)
                            w.track?.let { put("track", QueueSnapshotStore.encodeTrack(it)) }
                        },
                    )
                }
            },
        )
        put("excluded", buildJsonArray { index.excluded.forEach { add(JsonPrimitive(it)) } })
    }.toString()

    /** Битый текст или чужая версия — `null`: индекс восстанавливают по файлам. */
    fun decode(text: String): OfflineIndex? = try {
        val root = json.parseToJsonElement(text).jsonObject
        if (root["v"].int() != VERSION || root["entries"] !is JsonArray) {
            null
        } else {
            val entries = LinkedHashMap<String, OfflineEntry>()
            for (element in root["entries"].array()) {
                val o = element as? JsonObject ?: continue
                val id = o["id"].str() ?: continue
                val size = o["size"].long() ?: continue
                val loud = (o["loud"] as? JsonObject)?.let {
                    val i = it["i"].dbl()
                    val tp = it["tp"].dbl()
                    if (i != null && tp != null) Loudness(i, tp) else null
                }
                entries[id] = OfflineEntry(
                    id = id,
                    reasons = reasonsOf(o["reasons"]),
                    size = size,
                    codec = o["codec"].str().orEmpty(),
                    kbps = o["kbps"].int() ?: 0,
                    source = o["source"].str().orEmpty(),
                    savedAt = o["saved"].long() ?: 0,
                    playedAt = o["played"].long() ?: 0,
                    likeRank = o["rank"].int() ?: Int.MAX_VALUE,
                    loudness = loud,
                    track = o["track"]?.let(QueueSnapshotStore::decodeTrack),
                )
            }
            val wanted = LinkedHashMap<String, Wanted>()
            for (element in root["wanted"].array()) {
                val o = element as? JsonObject ?: continue
                val id = o["id"].str() ?: continue
                wanted[id] = Wanted(
                    id,
                    reasonsOf(o["reasons"]),
                    o["track"]?.let(QueueSnapshotStore::decodeTrack),
                    o["played"].long() ?: 0,
                )
            }
            val excluded = root["excluded"].array().mapNotNullTo(HashSet()) { it.str() }
            OfflineIndex(entries, wanted, excluded)
        }
    } catch (_: Exception) {
        null
    }

    /** Список «Мне нравится» для показа без сети (`likes.json`): только метаданные. */
    fun encodeTracks(tracks: List<Track>): String = buildJsonObject {
        put("v", VERSION)
        put("tracks", buildJsonArray { tracks.forEach { add(QueueSnapshotStore.encodeTrack(it)) } })
    }.toString()

    fun decodeTracks(text: String): List<Track>? = try {
        val root = json.parseToJsonElement(text).jsonObject
        if (root["v"].int() != VERSION) {
            null
        } else {
            root["tracks"].array().mapNotNull { QueueSnapshotStore.decodeTrack(it) }
        }
    } catch (_: Exception) {
        null
    }

    private fun reasons(set: Set<Reason>): JsonArray = buildJsonArray { set.forEach { add(JsonPrimitive(it.key)) } }

    private fun reasonsOf(e: JsonElement?): Set<Reason> {
        val keys = e.array().mapNotNull { it.str() }
        return Reason.entries.filterTo(LinkedHashSet()) { it.key in keys }
    }

    private fun JsonElement?.array(): List<JsonElement> = (this as? JsonArray).orEmpty()
    private fun JsonElement?.str(): String? = (this as? JsonPrimitive)?.takeIf { it !is JsonNull }?.contentOrNull
    private fun JsonElement?.int(): Int? = (this as? JsonPrimitive)?.intOrNull
    private fun JsonElement?.long(): Long? = (this as? JsonPrimitive)?.longOrNull
    private fun JsonElement?.dbl(): Double? = (this as? JsonPrimitive)?.doubleOrNull
}
