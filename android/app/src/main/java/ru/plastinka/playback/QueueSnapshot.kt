package ru.plastinka.playback

import android.content.Context
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.longOrNull
import kotlinx.serialization.json.put
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.LyricsHint
import ru.plastinka.data.Loudness
import ru.plastinka.data.Track
import ru.plastinka.data.VibeColors
import java.io.File
import java.util.concurrent.Executors

/** Сессия «Моей волны», нужная, чтобы продолжить её после перезапуска (идентификаторы, не секреты). */
data class WaveSnap(
    val session: String?,
    val batchId: String?,
    val from: String?,
    /** Seed «Моей волны по треку» (`track:{id}`); `null` — обычная волна с настройками. */
    val seed: String? = null,
)

/**
 * Снимок очереди для продолжения с кнопки наушников, когда приложение закрыто. Только метаданные
 * треков (название, исполнители, обложка-адрес, длительность): звука, адресов потока и токена здесь нет
 * (правило 1). Поле [wave] есть у очереди-волны.
 */
data class QueueSnapshot(
    val tracks: List<Track>,
    val index: Int,
    val positionMs: Long,
    val title: String,
    val context: HistoryContext,
    val isWave: Boolean,
    val wave: WaveSnap? = null,
) {
    val current: Track? get() = tracks.getOrNull(index)
}

/** Хранение снимка: окно, кодирование, файл. Всё, кроме работы с файлом, — чистые функции. */
object QueueSnapshotStore {
    /** Предел длины списка в снимке. */
    const val MAX_TRACKS = 1000

    /** У волны сохраняем столько уже сыгранных треков перед текущим (остальное — до конца). */
    const val WAVE_BEHIND = 20

    private const val VERSION = 1
    private const val FILE = "queue-snapshot.json"

    /**
     * Окно очереди для снимка. Список: целиком, а если длиннее [MAX_TRACKS] — окно вокруг текущего
     * (четверть назад, остальное вперёд). Волна: [WAVE_BEHIND] назад от текущего и всё до конца
     * (тоже не больше [MAX_TRACKS]). Индекс пересчитывается. Пустая очередь или индекс вне неё — `null`.
     */
    fun windowed(
        tracks: List<Track>,
        index: Int,
        positionMs: Long,
        title: String,
        context: HistoryContext,
        isWave: Boolean,
        wave: WaveSnap?,
    ): QueueSnapshot? {
        if (tracks.getOrNull(index) == null) return null
        var from = if (isWave) (index - WAVE_BEHIND).coerceAtLeast(0) else 0
        if (!isWave && tracks.size > MAX_TRACKS) from = (index - MAX_TRACKS / 4).coerceAtLeast(0)
        var to = (from + MAX_TRACKS).coerceAtMost(tracks.size)
        // У списка у края окно сдвигаем, чтобы оно не оказалось короче предела.
        if (!isWave && tracks.size > MAX_TRACKS && to - from < MAX_TRACKS) from = to - MAX_TRACKS
        if (to <= from) to = tracks.size
        return QueueSnapshot(
            tracks = tracks.subList(from, to).toList(),
            index = index - from,
            positionMs = positionMs.coerceAtLeast(0),
            title = title,
            context = context,
            isWave = isWave,
            wave = if (isWave) wave else null,
        )
    }

    // ------------------------------------------------------------------ кодирование

    private val json = Json { ignoreUnknownKeys = true }

    fun encode(s: QueueSnapshot): String = buildJsonObject {
        put("v", VERSION)
        put("index", s.index)
        put("pos", s.positionMs)
        put("title", s.title)
        put("wave", s.isWave)
        put("context", encodeContext(s.context))
        s.wave?.let { w ->
            put(
                "waveSession",
                buildJsonObject {
                    w.session?.let { put("session", it) }
                    w.batchId?.let { put("batchId", it) }
                    w.from?.let { put("from", it) }
                    w.seed?.let { put("seed", it) }
                },
            )
        }
        put("tracks", buildJsonArray { s.tracks.forEach { add(encodeTrack(it)) } })
    }.toString()

    /** Разбор снимка: любой сбой (битый файл, чужая версия, индекс вне списка) даёт `null`, не падение. */
    fun decode(text: String): QueueSnapshot? = try {
        val root = json.parseToJsonElement(text).jsonObject
        if (root["v"].int() != VERSION) {
            null
        } else {
            val tracks = (root["tracks"] as? JsonArray).orEmpty().mapNotNull { decodeTrack(it) }
            val index = root["index"].int() ?: -1
            val isWave = root["wave"].bool() ?: false
            val waveObj = root["waveSession"] as? JsonObject
            val snapshot = QueueSnapshot(
                tracks = tracks,
                index = index,
                positionMs = root["pos"].long() ?: 0L,
                title = root["title"].str() ?: "",
                context = decodeContext(root["context"]),
                isWave = isWave,
                wave = if (isWave) {
                    WaveSnap(
                        waveObj?.get("session").str(),
                        waveObj?.get("batchId").str(),
                        waveObj?.get("from").str(),
                        waveObj?.get("seed").str(),
                    )
                } else {
                    null
                },
            )
            // Обрезанный или «дырявый» файл не принимаем: индекс обязан попасть в список.
            snapshot.takeIf { it.tracks.isNotEmpty() && it.current != null }
        }
    } catch (_: Exception) {
        null
    }

    private fun encodeContext(c: HistoryContext): JsonObject = buildJsonObject {
        when (c) {
            is HistoryContext.Album -> { put("t", "album"); put("id", c.id); put("title", c.title) }
            is HistoryContext.Artist -> { put("t", "artist"); put("id", c.id); put("title", c.name) }
            is HistoryContext.Playlist -> {
                put("t", "playlist"); put("id", c.uid); put("kind", c.kind); put("title", c.title)
            }
            HistoryContext.Wave -> put("t", "wave")
            HistoryContext.Liked -> put("t", "liked")
            HistoryContext.History -> put("t", "history")
            is HistoryContext.Other -> { put("t", "other"); put("title", c.title) }
        }
    }

    private fun decodeContext(e: JsonElement?): HistoryContext {
        val o = e as? JsonObject ?: return HistoryContext.Other("")
        val title = o["title"].str().orEmpty()
        return when (o["t"].str()) {
            "album" -> HistoryContext.Album(o["id"].str().orEmpty(), title)
            "artist" -> HistoryContext.Artist(o["id"].str().orEmpty(), title)
            "playlist" -> HistoryContext.Playlist(o["id"].str().orEmpty(), o["kind"].str().orEmpty(), title)
            "wave" -> HistoryContext.Wave
            "liked" -> HistoryContext.Liked
            "history" -> HistoryContext.History
            else -> HistoryContext.Other(title)
        }
    }

    internal fun encodeTrack(t: Track): JsonObject = buildJsonObject {
        put("id", t.id)
        put("title", t.sourceTitle)
        put(
            "artists",
            buildJsonArray {
                t.sourceArtists.forEach { a ->
                    add(buildJsonObject { a.id?.let { put("id", it) }; put("name", a.name) })
                }
            },
        )
        t.albumId?.let { put("albumId", it) }
        t.albumTitle?.let { put("album", it) }
        t.durationMs?.let { put("dur", it) }
        put("available", t.available)
        t.sourceCoverUri?.let { put("cover", it) }
        t.vibe?.let { v ->
            put(
                "vibe",
                buildJsonObject {
                    v.accent?.let { put("accent", it) }
                    v.average?.let { put("average", it) }
                    v.hue?.let { put("hue", it) }
                },
            )
        }
        t.loudness?.let { l ->
            put("loud", buildJsonObject { put("i", l.integrated); put("tp", l.truePeak) })
        }
        if (t.explicit) put("explicit", true)
        if (t.clean) put("clean", true)
        if (t.userQueued) put("user", true)
        t.version?.let { put("version", it) }
        t.lyrics?.let { l -> put("lyrics", buildJsonObject { put("synced", l.synced); put("text", l.text) }) }
    }

    internal fun decodeTrack(e: JsonElement): Track? {
        val o = e as? JsonObject ?: return null
        val id = o["id"].str()?.takeIf { it.isNotEmpty() } ?: return null
        val vibe = (o["vibe"] as? JsonObject)?.let {
            VibeColors(it["accent"].str(), it["average"].str(), it["hue"].dbl())
        }
        val loud = (o["loud"] as? JsonObject)?.let {
            val i = it["i"].dbl()
            val tp = it["tp"].dbl()
            if (i != null && tp != null) Loudness(i, tp) else null
        }
        val lyrics = (o["lyrics"] as? JsonObject)?.let {
            LyricsHint(it["synced"].bool() ?: false, it["text"].bool() ?: false)
        }
        return Track(
            id = id,
            sourceTitle = o["title"].str().orEmpty(),
            sourceArtists = (o["artists"] as? JsonArray).orEmpty().mapNotNull { a ->
                val ao = a as? JsonObject ?: return@mapNotNull null
                ArtistRef(ao["id"].str(), ao["name"].str() ?: return@mapNotNull null)
            },
            albumId = o["albumId"].str(),
            albumTitle = o["album"].str(),
            durationMs = o["dur"].long(),
            available = o["available"].bool() ?: true,
            sourceCoverUri = o["cover"].str(),
            vibe = vibe,
            loudness = loud,
            explicit = o["explicit"].bool() ?: false,
            clean = o["clean"].bool() ?: false,
            version = o["version"].str(),
            lyrics = lyrics,
            userQueued = o["user"].bool() ?: false,
        )
    }

    private fun JsonElement?.str(): String? = (this as? JsonPrimitive)?.takeIf { it !is JsonNull }?.contentOrNull
    private fun JsonElement?.int(): Int? = (this as? JsonPrimitive)?.intOrNull
    private fun JsonElement?.long(): Long? = (this as? JsonPrimitive)?.longOrNull
    private fun JsonElement?.dbl(): Double? = (this as? JsonPrimitive)?.doubleOrNull
    private fun JsonElement?.bool(): Boolean? = (this as? JsonPrimitive)?.booleanOrNull

    // ------------------------------------------------------------------ файл

    /** Каталог без резервного копирования; `null`, пока хранилище не инициализировано (и в тестах). */
    @Volatile
    private var dir: File? = null

    /** Одна очередь записей: порядок сохраняется, главный поток файл не трогает. */
    private val writer = Executors.newSingleThreadExecutor { r ->
        Thread(r, "queue-snapshot").apply { isDaemon = true }
    }

    fun init(context: Context) {
        dir = context.applicationContext.noBackupFilesDir
    }

    /** Записать снимок в фоне: временный файл и переименование, чтобы обрыв не оставил половину. */
    fun saveAsync(snapshot: QueueSnapshot) {
        val d = dir ?: return
        try {
            writer.execute {
                try {
                    write(d, encode(snapshot))
                } catch (_: Exception) {
                    // Не записалось: снимок — удобство, не обязательность.
                }
            }
        } catch (_: Exception) {
            // Исполнитель закрыт: ничего не делаем.
        }
    }

    /** Удалить снимок в фоне (выход, потеря подписки). Идёт в той же очереди, что и записи. */
    fun deleteAsync() {
        val d = dir ?: return
        try {
            writer.execute {
                try {
                    File(d, FILE).delete()
                    File(d, "$FILE.tmp").delete()
                } catch (_: Exception) {
                    // Нечего делать: файла нет или он занят.
                }
            }
        } catch (_: Exception) {
            // Исполнитель закрыт.
        }
    }

    /** Есть ли файл (дёшево, для решения ресивера). */
    fun exists(): Boolean = dir?.let { File(it, FILE).isFile } == true

    /** Прочитать снимок. Не вызывать с главного потока. Нет файла или он битый — `null`. */
    fun read(): QueueSnapshot? {
        val d = dir ?: return null
        return read(d)
    }

    internal fun write(dir: File, text: String) {
        dir.mkdirs()
        val tmp = File(dir, "$FILE.tmp")
        tmp.writeText(text)
        val target = File(dir, FILE)
        if (!tmp.renameTo(target)) {
            // Переименование поверх существующего не удалось: удаляем старый и пробуем снова.
            target.delete()
            if (!tmp.renameTo(target)) tmp.delete()
        }
    }

    internal fun read(dir: File): QueueSnapshot? = try {
        File(dir, FILE).takeIf { it.isFile }?.readText()?.let(::decode)
    } catch (_: Exception) {
        null
    }
}
