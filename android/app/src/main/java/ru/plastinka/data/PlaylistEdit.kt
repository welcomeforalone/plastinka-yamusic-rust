package ru.plastinka.data

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/**
 * Свежее состояние плейлиста перед записью: номер ревизии (меняется при каждой правке), число
 * треков и номера треков, которые уже в нём.
 */
data class PlaylistHead(val revision: Long, val trackCount: Int, val trackIds: Set<String>)

/** Что сделала вставка трека. */
sealed interface AddResult {
    data object Added : AddResult

    /** Трек уже был в плейлисте: ничего не записано. */
    data object AlreadyThere : AddResult
}

/** Два запроса, из которых состоит добавление в плейлист; выделены, чтобы логику проверить без сети. */
interface PlaylistPort {
    suspend fun head(kind: Long): PlaylistHead

    /** `true` — вставлено; `false` — сервер ответил 412 (ревизия устарела). Прочие сбои — исключением. */
    suspend fun insert(kind: Long, revision: Long, track: Track): Boolean
}

/** Чистая часть правки плейлиста: разбор ответов, тело запроса и порядок действий. */
object PlaylistEdit {
    /** Видимость нового плейлиста: приватный, пока пользователь сам не решит иначе. */
    const val NEW_VISIBILITY = "private"

    /** Название нового плейлиста: длиннее сервис не берёт. */
    const val MAX_TITLE = 100

    /** Название для создания: без пробелов по краям и управляющих знаков; пустое — `null`. */
    fun cleanTitle(raw: String): String? =
        raw.filter { !it.isISOControl() }.trim().take(MAX_TITLE).trim().takeIf { it.isNotEmpty() }

    /**
     * Поле `diff` для вставки трека в начало плейлиста:
     * `[{"op":"insert","at":0,"tracks":[{"id":"…","albumId":"…"}]}]`. Альбом опускается, если он
     * неизвестен или номер не из цифр.
     */
    fun insertDiff(track: Track): String {
        val album = track.albumId?.takeIf { YandexApi.isNumericId(it) }
        return buildJsonArray {
            add(
                buildJsonObject {
                    put("op", "insert")
                    put("at", 0)
                    put(
                        "tracks",
                        buildJsonArray {
                            add(
                                buildJsonObject {
                                    put("id", track.id)
                                    if (album != null) put("albumId", album)
                                },
                            )
                        },
                    )
                },
            )
        }.toString()
    }

    private fun JsonObject.number(key: String): Long? =
        (this[key] as? JsonPrimitive)?.content?.trim()?.toLongOrNull()

    /**
     * Разбор `GET /users/{uid}/playlists/{kind}`: `result.revision`, `result.trackCount` и номера из
     * `result.tracks[]` (`id` элемента или `track.id`). Нет `revision` — `null`.
     */
    fun parseHead(root: JsonObject?): PlaylistHead? {
        val result = root?.get("result") as? JsonObject ?: return null
        val revision = result.number("revision") ?: return null
        val items = (result["tracks"] as? JsonArray).orEmpty().mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            obj.str("id") ?: obj.str("track", "id")
        }
        val count = result.number("trackCount")?.coerceIn(0, Int.MAX_VALUE.toLong())?.toInt() ?: items.size
        return PlaylistHead(revision, count, items.toSet())
    }

    /** Разбор `POST /users/{uid}/playlists/create`: номер (`kind`) нового плейлиста. */
    fun parseCreatedKind(root: JsonObject?): Long? {
        val result = root?.get("result") as? JsonObject ?: return null
        return result.number("kind")?.takeIf { it > 0 }
    }

    /**
     * Добавить трек в плейлист: свежая ревизия; трек уже там — тост без записи; вставка; при 412 ревизию
     * перечитываем и повторяем один раз. Второй 412 — [YandexApi.HttpStatusException].
     */
    suspend fun addTrack(port: PlaylistPort, kind: Long, track: Track): AddResult {
        var attempt = 0
        while (true) {
            val head = port.head(kind)
            if (track.id in head.trackIds) return AddResult.AlreadyThere
            if (port.insert(kind, head.revision, track)) return AddResult.Added
            attempt++
            if (attempt > 1) throw YandexApi.HttpStatusException(412)
        }
    }

    /** Свои плейлисты для выбора: чужие понравившиеся и «Мне нравится» в выбор не попадают. */
    fun ownPlaylists(all: List<PlaylistCard>, uid: Long): List<PlaylistCard> =
        all.filter { !it.liked && it.uid == uid && it.kind != YandexApi.LIKED_PLAYLIST_KIND }
}
