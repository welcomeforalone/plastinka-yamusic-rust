package ru.plastinka.data

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import okhttp3.FormBody
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import okhttp3.OkHttpClient
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Request
import ru.plastinka.download.TrackMeta
import java.security.MessageDigest
import java.util.concurrent.TimeUnit
import javax.crypto.Mac
import javax.crypto.spec.SecretKeySpec

/**
 * Клиент неофициального API Яндекс Музыки. Портировано из десктопного клиента
 * (Rust): те же эндпоинты, заголовки и подписи ссылок на поток.
 */
class YandexApi(private val http: OkHttpClient) {

    val json = Json { ignoreUnknownKeys = true }

    // -------------------------------------------------------------- вход

    /** Шаг 1 входа: запросить код устройства. */
    suspend fun requestDeviceCode(deviceId: String): DeviceCode = withContext(Dispatchers.IO) {
        val body = FormBody.Builder()
            .add("client_id", CLIENT_ID)
            .add("device_id", deviceId)
            .add("device_name", "Plastinka Android")
            .build()
        val response = http.newCall(
            Request.Builder().url("$OAUTH_BASE/device/code").post(body).build()
        ).execute()
        response.use { resp ->
            val text = resp.body?.string().orEmpty()
            check(resp.isSuccessful) { "oauth ответил ${resp.code}" }
            val obj = json.parseToJsonElement(text).jsonObject
            val url = obj["verification_url"]!!.jsonPrimitive.content
            check(url.startsWith("https://") && ALLOWED_HOSTS.any { url.removePrefix("https://").startsWith("$it/") })
            DeviceCode(
                deviceCode = obj["device_code"]!!.jsonPrimitive.content,
                userCode = obj["user_code"]!!.jsonPrimitive.content,
                verificationUrl = url,
                intervalSec = (obj["interval"]?.jsonPrimitive?.content?.toLongOrNull()) ?: 5,
                expiresInSeconds = (obj["expires_in"]?.jsonPrimitive?.content?.toLongOrNull()) ?: 300,
            )
        }
    }

    /** Шаг 2 входа: опрос сервера. `null` — ещё не подтверждено. */
    suspend fun pollToken(deviceCode: DeviceCode): String? = withContext(Dispatchers.IO) {
        val body = FormBody.Builder()
            .add("grant_type", "device_code")
            .add("code", deviceCode.deviceCode)
            .add("client_id", CLIENT_ID)
            .add("client_secret", CLIENT_SECRET)
            .build()
        val response = http.newCall(
            Request.Builder().url("$OAUTH_BASE/token").post(body).build()
        ).execute()
        response.use { resp ->
            val text = resp.body?.string().orEmpty()
            val obj = json.parseToJsonElement(text).jsonObject
            when (obj["error"]?.jsonPrimitive?.content) {
                null, "slow_down" -> obj["access_token"]?.jsonPrimitive?.content
                "authorization_pending" -> null
                else -> throw IllegalStateException("вход отклонён: ${obj["error"]}")
            }
        }
    }

    // ------------------------------------------------------------- статус

    suspend fun accountStatus(token: String): AccountInfo = withContext(Dispatchers.IO) {
        // Ответ завёрнут в `result`: result.account.uid, result.plus/subscription.
        val result = get(token, "$API_BASE/account/status")["result"]?.jsonObject
            ?: throw IllegalStateException("нет result у статуса")
        parseAccountInfo(result)
    }

    // ------------------------------------------------------------- аватар

    /**
     * Адрес аватара из Яндекс ID (`login.yandex.ru/info`) или `null`: аватара нет,
     * сеть или ответ не годятся. Как на десктопе, любой сбой не мешает входу;
     * токен уходит только в заголовок и в ошибки не попадает.
     */
    suspend fun avatarUrl(token: String): String? = withContext(Dispatchers.IO) {
        try {
            val response = http.newCall(
                Request.Builder()
                    .url(AVATAR_INFO_URL)
                    .header("Authorization", "OAuth $token")
                    .get().build()
            ).execute()
            response.use { resp ->
                if (!resp.isSuccessful) return@withContext null
                val source = resp.body?.source() ?: return@withContext null
                // Ответ Паспорта крошечный; больше лимита — это не он.
                source.request(AVATAR_MAX_BODY + 1)
                if (source.buffer.size > AVATAR_MAX_BODY) return@withContext null
                parseAvatarUrl(source.buffer.readUtf8())
            }
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (_: Exception) {
            null
        }
    }

    /**
     * Адрес аватара из ответа Паспорта. Идентификатор проверяется до подстановки
     * в адрес: только латиница, цифры, `/`, `_` и `-`, без `..`; хост всегда
     * `avatars.yandex.net`.
     */
    internal fun parseAvatarUrl(body: String): String? {
        val obj = try {
            json.parseToJsonElement(body) as? JsonObject
        } catch (_: Exception) {
            null
        } ?: return null
        val empty = (obj["is_avatar_empty"] as? kotlinx.serialization.json.JsonPrimitive)
            ?.takeIf { !it.isString }?.content
        if (empty == "true") return null
        val id = (obj["default_avatar_id"] as? kotlinx.serialization.json.JsonPrimitive)
            ?.takeIf { it.isString }?.content ?: return null
        val valid = id.isNotEmpty() && id.length <= AVATAR_MAX_ID &&
            !id.contains("..") &&
            id.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '/' || it == '_' || it == '-' }
        return if (valid) "https://avatars.yandex.net/get-yapic/$id/islands-200" else null
    }

    // -------------------------------------------------------------- лайки

    /** ID треков из «Мне нравится». */
    suspend fun likedIds(token: String, uid: Long): List<String> = withContext(Dispatchers.IO) {
        val obj = get(token, "$API_BASE/users/$uid/likes/tracks")
        obj["result"]?.jsonObject?.get("library")?.jsonObject?.get("tracks")?.jsonArray
            ?.mapNotNull { it.jsonObject["id"]?.jsonPrimitive?.content }
            .orEmpty()
    }

    /**
     * Поставить/снять «Нравится» (как `write_likes` на десктопе). Токен не принят —
     * [UnauthorizedException], другой неуспех — [HttpStatusException]. Непохожий id не шлём.
     */
    suspend fun setLike(token: String, uid: Long, trackId: String, like: Boolean) {
        withContext(Dispatchers.IO) {
            if (!plausibleId(trackId)) return@withContext
            // Поле `track-ids` понимают только `add-multiple` и `remove`; у `add` поле
            // `track-id`, и на `track-ids` он отвечает 400 (как на десктопе).
            val action = if (like) "add-multiple" else "remove"
            val body = FormBody.Builder().add("track-ids", trackId).build()
            http.newCall(
                Request.Builder()
                    .url("$API_BASE/users/$uid/likes/tracks/$action")
                    .header("Authorization", "OAuth $token")
                    .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                    .post(body).build()
            ).execute().use { resp ->
                when {
                    resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                    !resp.isSuccessful -> throw HttpStatusException(resp.code)
                }
            }
        }
    }

    /**
     * Поставить/снять «Нравится» исполнителю (`add-multiple` и `remove`, поле `artist-ids`).
     * Запись в аккаунт — только по нажатию пользователя. Не число — ничего не шлём.
     * Токен не принят — [UnauthorizedException], другой неуспех — [HttpStatusException].
     */
    suspend fun setArtistLike(token: String, uid: Long, artistId: String, like: Boolean) {
        withContext(Dispatchers.IO) {
            val request = artistLikeRequest(token, uid, artistId, like) ?: return@withContext
            http.newCall(request).execute().use { resp ->
                when {
                    resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                    !resp.isSuccessful -> throw HttpStatusException(resp.code)
                }
            }
        }
    }

    /**
     * «Не нравится» треку: запись в аккаунт. Зовёт только Slopless и только
     * после отдельного согласия пользователя. Токен — только в заголовке;
     * ошибка — исключение с кодом ответа (без токена и адреса).
     */
    suspend fun addDisliked(token: String, uid: Long, trackId: String) {
        withContext(Dispatchers.IO) {
            if (!isNumericId(trackId) || ownTrack(trackId)) return@withContext
            val body = FormBody.Builder().add("track-ids", trackId).build()
            http.newCall(
                Request.Builder()
                    .url("$API_BASE/users/$uid/dislikes/tracks/add-multiple")
                    .header("Authorization", "OAuth $token")
                    .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                    .post(body).build(),
            ).execute().use { resp ->
                when {
                    resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                    // HttpStatusException — тоже IllegalStateException: прежние вызывающие не ломаются.
                    !resp.isSuccessful -> throw HttpStatusException(resp.code)
                }
            }
        }
    }

    // ------------------------------------------------------ правка плейлистов

    /** Запрос записи в аккаунт: форма, заголовки как у остальных. Токен только в заголовке. */
    private fun formRequest(token: String, url: String, form: FormBody): Request =
        Request.Builder()
            .url(url)
            .header("Authorization", "OAuth $token")
            .header("X-Yandex-Music-Client", MUSIC_CLIENT)
            .post(form)
            .build()

    /** Порт для [PlaylistEdit.addTrack] поверх этого клиента (свои плейлисты, `uid` — владелец). */
    fun playlistPort(token: String, uid: Long): PlaylistPort = object : PlaylistPort {
        override suspend fun head(kind: Long): PlaylistHead = withContext(Dispatchers.IO) {
            val obj = get(token, "$API_BASE/users/$uid/playlists/$kind")
            PlaylistEdit.parseHead(obj) ?: throw IllegalStateException("неожиданный ответ сервиса")
        }

        override suspend fun insert(kind: Long, revision: Long, track: Track): Boolean = withContext(Dispatchers.IO) {
            val form = FormBody.Builder()
                .add("kind", kind.toString())
                .add("revision", revision.toString())
                .add("diff", PlaylistEdit.insertDiff(track))
                .build()
            http.newCall(formRequest(token, "$API_BASE/users/$uid/playlists/$kind/change", form)).execute().use { resp ->
                when {
                    resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                    // 412 wrong-revision: плейлист успели изменить, ревизию надо перечитать.
                    resp.code == 412 -> false
                    !resp.isSuccessful -> throw HttpStatusException(resp.code)
                    else -> true
                }
            }
        }
    }

    /**
     * Новый приватный плейлист (`POST /users/{uid}/playlists/create`, поля `title`, `visibility`).
     * Возвращает его номер (`kind`). Запись в аккаунт — только по нажатию пользователя.
     */
    suspend fun createPlaylist(token: String, uid: Long, title: String): Long = withContext(Dispatchers.IO) {
        val form = FormBody.Builder()
            .add("title", title)
            .add("visibility", PlaylistEdit.NEW_VISIBILITY)
            .build()
        http.newCall(formRequest(token, "$API_BASE/users/$uid/playlists/create", form)).execute().use { resp ->
            val text = resp.body?.string().orEmpty()
            when {
                resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                !resp.isSuccessful -> throw HttpStatusException(resp.code)
                else -> PlaylistEdit.parseCreatedKind(json.parseToJsonElement(text) as? JsonObject)
                    ?: throw IllegalStateException("неожиданный ответ сервиса")
            }
        }
    }

    /** Альбом трека для листа «О треке»: год, жанр, лейбл. Непохожий номер — пустые поля. */
    suspend fun trackDetails(token: String, trackId: String): TrackDetails = withContext(Dispatchers.IO) {
        if (!plausibleId(trackId)) return@withContext TrackDetails(null, null, null)
        val text = postTracks(token, listOf(trackId)) ?: return@withContext TrackDetails(null, null, null)
        TrackDetails.parse(json.parseToJsonElement(text) as? JsonObject)
    }

    // -------------------------------------------------------------- треки

    /**
     * Метаданные треков пачками (как `load_tracks` на десктопе). Сервис отвечает 400 на всю
     * пачку с плохим id: такую пачку делим пополам (бюджет делений [SPLIT_BUDGET]). Больше
     * [MAX_REJECTED_BEFORE_SUCCESS] отказов до первого успеха или ни одного успеха при
     * нескольких id — ошибка. Результат в порядке `ids`, без повторов (первый id побеждает:
     * одинаковый ключ в списке роняет экран). Нет трека — заглушка ([placeholders]), 401 и 403 —
     * [UnauthorizedException], прочие коды и сбои сети — исключением наружу.
     */
    suspend fun tracks(token: String, ids: List<String>, placeholders: Boolean = true): List<Track> {
        if (ids.isEmpty()) return emptyList()
        return withContext(Dispatchers.IO) {
            val valid = ids.filter(::plausibleId)
            val queue = ArrayDeque<List<String>>()
            valid.chunked(TRACKS_BATCH).forEach(queue::addLast)
            val found = HashMap<String, Track>()
            var rejected = 0
            var splits = 0
            var accepted = false
            while (queue.isNotEmpty()) {
                val batch = queue.removeFirst()
                val text = postTracks(token, batch)
                if (text == null) {
                    rejected++
                    if (!accepted && rejected > MAX_REJECTED_BEFORE_SUCCESS) {
                        throw IllegalStateException("сервис отклонил запрос")
                    }
                    // Один id делить некуда, а бюджет кончился: такие id станут заглушками.
                    val half = batch.size / 2
                    if (half > 0 && splits < SPLIT_BUDGET) {
                        splits++
                        queue.addFirst(batch.drop(half))
                        queue.addFirst(batch.take(half))
                    }
                    continue
                }
                accepted = true
                val result = json.parseToJsonElement(text).jsonObject["result"] as? JsonArray
                    ?: throw IllegalStateException("неожиданный ответ сервиса")
                for (element in result) {
                    // Битый элемент пропускаем, остальные треки остаются (как на десктопе).
                    val track = parseTrackSafe(element) ?: continue
                    found.putIfAbsent(track.id, track)
                }
            }
            if (!accepted && valid.size > 1) throw IllegalStateException("сервис отклонил запрос")
            val seen = HashSet<String>()
            ids.filter { seen.add(it) }.mapNotNull { id ->
                found[id] ?: if (placeholders) missingTrack(id) else null
            }
        }
    }

    /** Заглушка вместо трека, которого сервис не вернул (как `Track::missing` на десктопе). */
    private fun missingTrack(id: String) = Track(
        id = id,
        sourceTitle = "Без названия",
        sourceArtists = emptyList(),
        albumId = null,
        albumTitle = null,
        durationMs = null,
        available = false,
        sourceCoverUri = null,
    )

    /**
     * Год выхода и номер трека в альбоме для тегов скачанного файла (как `fetch_track_meta`
     * на десктопе, `docs/api/android-download.md`, 1.2). Чего сервис не сказал или непохожий id —
     * пустые поля. 401/403 — [UnauthorizedException], прочие коды и сбои сети — исключением.
     */
    suspend fun trackMeta(token: String, trackId: String): TrackMeta = withContext(Dispatchers.IO) {
        if (!plausibleId(trackId)) return@withContext TrackMeta(null, null)
        val text = postTracks(token, listOf(trackId)) ?: return@withContext TrackMeta(null, null)
        parseTrackMeta(json.parseToJsonElement(text) as? JsonObject)
    }

    internal fun parseTrackMeta(root: JsonObject?): TrackMeta {
        val album = ((root?.get("result") as? JsonArray)?.firstOrNull() as? JsonObject)
            ?.get("albums").let { it as? JsonArray }?.firstOrNull() as? JsonObject
        fun number(vararg keys: String): Int? = album?.str(*keys)?.trim()?.toLongOrNull()
            ?.takeIf { it in 1..Int.MAX_VALUE }?.toInt()
        return TrackMeta(
            // Годы вне разумных границ в тег не пишем.
            year = number("year")?.takeIf { it in 1000..9999 },
            number = number("trackPosition", "index"),
        )
    }

    /** Тело ответа `/tracks`; `null` — сервис ответил 400 (плохой id в пачке). */
    private fun postTracks(token: String, batch: List<String>): String? {
        val body = FormBody.Builder()
            .add("track-ids", batch.joinToString(","))
            .add("with-positions", "false")
            .build()
        val response = http.newCall(
            Request.Builder()
                .url("$API_BASE/tracks")
                .header("Authorization", "OAuth $token")
                .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                .post(body).build()
        ).execute()
        return response.use { resp ->
            when {
                resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                resp.code == 400 -> null
                !resp.isSuccessful -> throw HttpStatusException(resp.code)
                else -> resp.body?.string().orEmpty()
            }
        }
    }

    /**
     * Поиск `GET /search`: вкладка «Всё» (`type=all`) или один тип со страницами.
     * Страница не больше 99 (дальше сервер отвечает 400), пустой запрос не шлём.
     */
    suspend fun search(token: String, kind: SearchKind, query: String, page: Int = 0): SearchResult =
        withContext(Dispatchers.IO) {
            if (query.isBlank() || page !in 0..SEARCH_MAX_PAGE) return@withContext SearchResult()
            val url = "$API_BASE/search?type=${kind.apiType}&page=$page&nocorrect=false" +
                "&text=${urlEncode(query)}"
            parseSearch(get(token, url), kind, page)
        }

    /**
     * Разбор ответа поиска. Нет `result` или он строка (`"text-is-empty"`) —
     * пустой результат; битый элемент списка и неизвестный тип лучшего
     * результата пропускаются, остальное остаётся.
     */
    internal fun parseSearch(obj: JsonObject, kind: SearchKind, page: Int): SearchResult {
        val result = obj["result"] as? JsonObject ?: return SearchResult()
        fun block(name: String): JsonObject? = result[name] as? JsonObject
        fun items(name: String): JsonArray = (block(name)?.get("results") as? JsonArray) ?: JsonArray(emptyList())
        val tracks = items("tracks")
        val albums = items("albums")
        val artists = items("artists")
        val playlists = items("playlists")
        val best = (result["best"] as? JsonObject)?.let { b ->
            val r = b["result"] ?: return@let null
            when (b.str("type")) {
                "track" -> parseTrackSafe(r)?.let { SearchBest.TrackHit(it) }
                "album" -> parseAlbumCard(r)?.let { SearchBest.AlbumHit(it) }
                "artist" -> parseArtistCard(r)?.let { SearchBest.ArtistHit(it) }
                "playlist" -> parsePlaylistCard(r, liked = false)?.let { SearchBest.PlaylistHit(it) }
                else -> null
            }
        }
        // Блок выбранного типа: общее число и размер страницы для подгрузки.
        val own = block(kind.apiType + "s")
        val total = own?.str("total")?.toIntOrNull() ?: 0
        val perPage = own?.str("perPage")?.toIntOrNull() ?: 0
        val rawCount = when (kind) {
            SearchKind.Track -> tracks.size
            SearchKind.Album -> albums.size
            SearchKind.Artist -> artists.size
            SearchKind.Playlist -> playlists.size
            SearchKind.All -> 0
        }
        return SearchResult(
            best = best,
            tracks = tracks.mapNotNull { parseTrackSafe(it) },
            // Повтор в одной странице сломал бы ключи ленивых списков: первое вхождение остаётся.
            albums = albums.mapNotNull(::parseAlbumCard).distinctBy { it.id },
            artists = artists.mapNotNull(::parseArtistCard).distinctBy { it.id },
            playlists = playlists.mapNotNull { parsePlaylistCard(it, liked = false) }
                .distinctBy { it.uid to it.kind },
            hasNext = kind != SearchKind.All && rawCount > 0 && perPage > 0 &&
                (page + 1) * perPage < total && page < SEARCH_MAX_PAGE,
            corrected = parseCorrected(result),
        )
    }

    /**
     * Исправление запроса: `misspellCorrected` — настоящий `true` (не строка), `misspellResult`
     * — непустая строка. Как `parse_search` на десктопе.
     */
    internal fun parseCorrected(result: JsonObject): String? {
        val flag = result["misspellCorrected"] as? JsonPrimitive ?: return null
        if (flag.isString || flag.content != "true") return null
        val text = result["misspellResult"] as? JsonPrimitive ?: return null
        if (!text.isString) return null
        return text.content.trim().takeIf { it.isNotEmpty() }
    }

    // -------------------------------------------------------------- поток

    /**
     * Ссылка на звук трека: `get-file-info` (AAC/FLAC, HMAC-подпись), при
     * неудаче — запасной путь `download-info` (MP3, MD5-подпись). Как в
     * десктопном клиенте.
     */
    suspend fun streamUrl(
        token: String,
        trackId: String,
        quality: AudioQuality = AudioQuality.Normal,
        mp3Only: Boolean = false,
    ): StreamResult =
        withContext(Dispatchers.IO) {
            // Трека из списка FckCensor в Яндексе нет: его номер не спрашиваем.
            if (ownTrack(trackId)) return@withContext StreamResult.Unavailable
            // Повтор после ошибки формата: сразу MP3 через download-info, как на десктопе.
            if (mp3Only) return@withContext fallbackMp3Url(token, trackId)
            val primary = fileInfoUrl(token, trackId, quality)
            if (primary is StreamResult.Url || primary == StreamResult.Unauthorized) return@withContext primary
            val fallback = fallbackMp3Url(token, trackId)
            when {
                fallback is StreamResult.Url || fallback == StreamResult.Unavailable -> fallback
                // Сбой сети важнее причины в треке: запрос стоит повторить.
                fallback is StreamResult.Error && fallback.network -> fallback
                else -> primary
            }
        }

    /** Ответ сервера с неуспешным кодом (текст без адреса: только код). */
    class HttpStatusException(val code: Int) : IllegalStateException("сервер ответил $code")

    /** Сбой сети или сервера, который имеет смысл повторить (а не причина в самом треке). */
    private fun isTransient(e: Exception): Boolean =
        e is java.io.IOException ||
            (e is HttpStatusException && (e.code >= 500 || e.code == 408 || e.code == 429))

    /** Описание сбоя без текста исключения: у него бывает адрес запроса. */
    private fun describe(e: Exception): String =
        if (e is HttpStatusException) "сервер ответил ${e.code}" else e.javaClass.simpleName

    private fun fileInfoUrl(token: String, trackId: String, audio: AudioQuality): StreamResult {
        val ts = (System.currentTimeMillis() / 1000).toString()
        // Один и тот же `quality` и `codecs` идут и в подпись, и в запрос.
        val quality = audio.level
        val codecs = audio.codecs
        val message = "$ts$trackId$quality${codecs.replace(",", "")}$TRANSPORT"
        val mac = Mac.getInstance("HmacSHA256").apply {
            init(SecretKeySpec(SIGN_KEY.toByteArray(), "HmacSHA256"))
        }
        val sign = java.util.Base64.getEncoder()
            .encodeToString(mac.doFinal(message.toByteArray()))
            .trimEnd('=')
        return try {
            val obj = getStream(
                token,
                "$API_BASE/get-file-info?ts=$ts&trackId=$trackId&quality=$quality" +
                    "&codecs=${urlEncode(codecs)}&transports=$TRANSPORT&sign=$sign",
            )
            val info = obj["result"]?.jsonObject?.get("downloadInfo")?.jsonObject
                ?: return StreamResult.Error("нет downloadInfo")
            if (info["key"]?.jsonPrimitive?.content != null) return StreamResult.Error("поток зашифрован")
            val url = info["url"]?.jsonPrimitive?.content ?: return StreamResult.Error("нет ссылки")
            if (!allowedUrl(url)) return StreamResult.Error("чужой хост")
            StreamResult.Url(
                url = url,
                kbps = info["bitrate"]?.jsonPrimitive?.content?.toIntOrNull() ?: 0,
                codec = info["codec"]?.jsonPrimitive?.content ?: "",
            )
        } catch (e: UnauthorizedException) {
            StreamResult.Unauthorized
        } catch (e: Exception) {
            StreamResult.Error("get-file-info: ${describe(e)}", isTransient(e))
        }
    }

    private fun fallbackMp3Url(token: String, trackId: String): StreamResult {
        return try {
            val obj = getStream(token, "$API_BASE/tracks/$trackId/download-info")
            val arr = obj["result"]?.jsonArray ?: return StreamResult.Unavailable
            val best = arr.mapNotNull { item ->
                val v = item.jsonObject
                val codec = v["codec"]?.jsonPrimitive?.content ?: return@mapNotNull null
                val preview = v["preview"]?.jsonPrimitive?.content == "true"
                val url = v["downloadInfoUrl"]?.jsonPrimitive?.content ?: return@mapNotNull null
                val kbps = v["bitrateInKbps"]?.jsonPrimitive?.content?.toIntOrNull() ?: 0
                if (codec == "mp3" && !preview && allowedUrl(url)) kbps to url else null
            }.maxByOrNull { it.first } ?: return StreamResult.Unavailable

            // XML с полями подписи
            val xml = http.newCall(Request.Builder().url(best.second).build())
                .execute().use { resp ->
                    if (!resp.isSuccessful) throw HttpStatusException(resp.code)
                    resp.body?.string()
                }
                ?: return StreamResult.Error("download-info XML не получен")
            val host = xmlTag(xml, "host") ?: return StreamResult.Error("нет host")
            val path = xmlTag(xml, "path") ?: return StreamResult.Error("нет path")
            val ts = xmlTag(xml, "ts") ?: return StreamResult.Error("нет ts")
            val s = xmlTag(xml, "s") ?: return StreamResult.Error("нет s")
            val md5 = MessageDigest.getInstance("MD5").digest(
                (SIGN_SALT + path.removePrefix("/") + s).toByteArray()
            ).joinToString("") { "%02x".format(it) }
            val url = "https://$host/get-mp3/$md5/$ts$path"
            if (!allowedUrl(url)) return StreamResult.Error("чужой хост")
            StreamResult.Url(url, best.first, "mp3")
        } catch (e: UnauthorizedException) {
            StreamResult.Unauthorized
        } catch (e: HttpStatusException) {
            // 400, 403 и 404: у трека нет потока для этого аккаунта (как на десктопе).
            if (e.code == 400 || e.code == 403 || e.code == 404) {
                StreamResult.Unavailable
            } else {
                StreamResult.Error("download-info: ${describe(e)}", isTransient(e))
            }
        } catch (e: Exception) {
            StreamResult.Error("download-info: ${describe(e)}", isTransient(e))
        }
    }

    /** Блокирующая версия для ResolvingDataSource (открывается в потоке загрузчика). */
    fun streamUrlBlocking(token: String, trackId: String, mp3Only: Boolean = false): StreamResult =
        kotlinx.coroutines.runBlocking { streamUrl(token, trackId, Prefs.quality, mp3Only) }

    // -------------------------------------------------------------- волна

    /** Порция треков «Моей волны». */
    data class WaveBatch(
        val session: String,
        val batchId: String,
        val from: String?,
        val tracks: List<Track>,
    )

    /**
     * Запустить «Мою волну» и получить первую порцию. `seeds` — из выбранных
     * настроек волны ([WaveSettings.seeds]); без них обычная «Моя волна».
     */
    suspend fun startWave(token: String, seeds: List<String> = listOf(WAVE_SEED)): WaveBatch = withContext(Dispatchers.IO) {
        val body = kotlinx.serialization.json.buildJsonObject {
            put("seeds", kotlinx.serialization.json.buildJsonArray { seeds.forEach { add(kotlinx.serialization.json.JsonPrimitive(it)) } })
            put("queue", kotlinx.serialization.json.buildJsonArray {})
            put("includeTracksInResponse", kotlinx.serialization.json.JsonPrimitive(true))
            put("includeWaveModel", kotlinx.serialization.json.JsonPrimitive(true))
            put("interactive", kotlinx.serialization.json.JsonPrimitive(true))
        }
        val text = post(token, "$API_BASE/rotor/session/new", body)
        parseBatch(text, null) ?: throw IllegalStateException("волна не началась")
    }

    /** Занятия для настроек волны: станции типа `activity` из `GET /rotor/wave/settings`. */
    suspend fun waveActivities(token: String): List<WaveActivity> = withContext(Dispatchers.IO) {
        val obj = get(token, "$API_BASE/rotor/wave/settings?language=ru")
        WaveSettings.parseActivities(obj) ?: throw IllegalStateException("неожиданный ответ")
    }

    /** Следующая порция. `null` — сессия протухла: нужна новая. */
    suspend fun waveTracks(token: String, session: String, queueIds: List<String>): WaveBatch? =
        withContext(Dispatchers.IO) {
            val recent = queueIds.takeLast(WAVE_QUEUE_LEN)
            val body = kotlinx.serialization.json.buildJsonObject {
                put(
                    "queue",
                    kotlinx.serialization.json.buildJsonArray {
                        recent.forEach { add(kotlinx.serialization.json.JsonPrimitive(it)) }
                    },
                )
                put("feedbacks", kotlinx.serialization.json.buildJsonArray {})
            }
            val text = post(token, "$API_BASE/rotor/session/$session/tracks", body)
            parseBatch(text, session)
        }

    /** Событие волны (radioStarted / trackStarted / trackFinished / skip). Ошибки не критичны. */
    suspend fun waveFeedback(
        token: String,
        session: String,
        batchId: String,
        from: String?,
        type: String,
        trackId: String? = null,
        playedSeconds: Double? = null,
    ) = withContext(Dispatchers.IO) {
        // О треке из списка FckCensor волна не знает.
        if (trackId != null && ownTrack(trackId.substringBefore(':'))) return@withContext
        try {
            val stamp = java.text.SimpleDateFormat("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'", java.util.Locale.US)
                .apply { timeZone = java.util.TimeZone.getTimeZone("UTC") }
                .format(java.util.Date())
            val body = kotlinx.serialization.json.buildJsonObject {
                put(
                    "event",
                    kotlinx.serialization.json.buildJsonObject {
                        put("type", kotlinx.serialization.json.JsonPrimitive(type))
                        put("timestamp", kotlinx.serialization.json.JsonPrimitive(stamp))
                        from?.let { put("from", kotlinx.serialization.json.JsonPrimitive(it)) }
                        trackId?.let { put("trackId", kotlinx.serialization.json.JsonPrimitive(it)) }
                        playedSeconds?.let { put("totalPlayedSeconds", kotlinx.serialization.json.JsonPrimitive(it)) }
                    },
                )
                put("batchId", kotlinx.serialization.json.JsonPrimitive(batchId))
            }
            post(token, "$API_BASE/rotor/session/$session/feedback", body)
        } catch (_: Exception) {
            // Как на десктопе: воспроизведение от обратной связи не зависит.
        }
    }

    /** Идентификатор трека для событий и очереди волны: `id:albumId`. */
    fun waveTrackId(track: Track): String =
        if (track.albumId != null) "${track.id}:${track.albumId}" else track.id

    // ------------------------------------------------- полки коллекции

    /** «Встречали в Моей волне»: `GET /landing-blocks/artists` (ответ без обёртки `result`). */
    suspend fun metArtists(token: String): List<ArtistCard> = withContext(Dispatchers.IO) {
        parseMetArtists(get(token, "$API_BASE/landing-blocks/artists?count=$MET_ARTISTS"))
    }

    /** Новые релизы для пользователя: `GET /landing-blocks/new-releases`. */
    suspend fun newReleases(token: String): List<AlbumCard> = withContext(Dispatchers.IO) {
        parseNewReleases(get(token, "$API_BASE/landing-blocks/new-releases?count=$NEW_RELEASES"))
    }

    /** «Собираем для вас» с описаниями: `GET /landing-blocks/personal-playlists`. */
    suspend fun personalShelf(token: String): List<PlaylistCard> = withContext(Dispatchers.IO) {
        parsePersonalShelf(get(token, "$API_BASE/landing-blocks/personal-playlists?count=10"))
    }

    /** Разбор `{"items":[{"data":{"artist":…}}]}`; повтор исполнителя пропускается (ключи списка). */
    internal fun parseMetArtists(root: JsonObject): List<ArtistCard> {
        val body = root["result"] as? JsonObject ?: root
        return (body["items"] as? JsonArray).orEmpty().mapNotNull { item ->
            val data = (item as? JsonObject)?.get("data") as? JsonObject ?: return@mapNotNull null
            data["artist"]?.let(::parseArtistCard)
        }.distinctBy { it.id }
    }

    /**
     * Разбор `{"newReleases":[{"album":{…"albumType","cover":{"uri"}},"artists":[…],"releaseDate":…}]}`:
     * у альбома `albumType` вместо `type`, обложка в `cover.uri`, исполнители рядом с ним.
     */
    internal fun parseNewReleases(root: JsonObject): List<AlbumCard> {
        val body = root["result"] as? JsonObject ?: root
        return (body["newReleases"] as? JsonArray).orEmpty().mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val album = obj["album"] as? JsonObject ?: return@mapNotNull null
            val id = album.str("id")?.takeIf(::isNumericId) ?: return@mapNotNull null
            val title = album.str("title")?.takeIf { it.isNotBlank() } ?: return@mapNotNull null
            val artists = ((obj["artists"] as? JsonArray) ?: (album["artists"] as? JsonArray)).orEmpty()
                .mapNotNull { r ->
                    val o = r as? JsonObject ?: return@mapNotNull null
                    ArtistRef(o.str("id"), o.str("name") ?: return@mapNotNull null)
                }
            AlbumCard(
                id = id,
                sourceTitle = title,
                version = album.str("version")?.takeIf { it.isNotBlank() },
                year = obj.str("releaseDate")?.take(4)?.toIntOrNull(),
                kind = when (album.str("albumType") ?: album.str("type")) {
                    "single" -> AlbumKind.Single
                    "compilation" -> AlbumKind.Compilation
                    else -> AlbumKind.Album
                },
                sourceArtists = artists,
                sourceCoverUri = (album.str("cover", "uri") ?: album.str("coverUri"))?.takeIf { it.contains("%%") },
                trackCount = 0,
            )
        }.distinctBy { it.id }
    }

    /** Разбор `{"items":[{"data":{"playlist":…,"description":…}}]}`: карточка плейлиста и его описание. */
    internal fun parsePersonalShelf(root: JsonObject): List<PlaylistCard> {
        val body = root["result"] as? JsonObject ?: root
        return (body["items"] as? JsonArray).orEmpty().mapNotNull { item ->
            val data = (item as? JsonObject)?.get("data") as? JsonObject ?: return@mapNotNull null
            val card = data["playlist"]?.let { parsePlaylistCard(it, liked = false) } ?: return@mapNotNull null
            card.copy(note = data.str("description")?.takeIf { it.isNotBlank() })
        }.distinctBy { it.uid to it.kind }
    }

    // ------------------------------------------------------------ топ месяца

    /** Исполнители топа месяца: `GET /personal/top/artists/month` (ответ без обёртки `result`). */
    suspend fun topArtists(token: String): List<TopArtist> = withContext(Dispatchers.IO) {
        parseTopArtists(get(token, "$API_BASE/personal/top/artists/month"))
    }

    /**
     * Страница «Топ месяца»: исполнители и треки. Ошибка любого из двух запросов —
     * ошибка страницы. Треки догружаются по идентификаторам в порядке топа; не
     * догрузившийся пропускается вместе со своим числом прослушиваний.
     */
    suspend fun monthTop(token: String): MonthTop = withContext(Dispatchers.IO) {
        val artists = parseTopArtists(get(token, "$API_BASE/personal/top/artists/month"))
        val entries = parseTopTrackEntries(get(token, "$API_BASE/personal/top/tracks/month"))
        val loaded = tracks(token, entries.map { it.first }).associateBy { it.id }
        val tracks = mutableListOf<Track>()
        val plays = mutableListOf<Int>()
        for ((id, count) in entries) {
            val track = loaded[id] ?: continue
            tracks += track
            plays += count
        }
        MonthTop(artists, tracks, plays)
    }

    /**
     * Разбор `{"artists":[{"artist":…,"listenTimeSeconds":…,"top":{"position":…,"progress":…}}]}`.
     * Элемент без годной карточки исполнителя пропускается, остальное терпимо.
     */
    internal fun parseTopArtists(root: JsonObject): List<TopArtist> {
        val body = root["result"] as? JsonObject ?: root
        return (body["artists"] as? JsonArray).orEmpty().mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val card = parseArtistCard(obj["artist"] ?: return@mapNotNull null) ?: return@mapNotNull null
            val top = obj["top"] as? JsonObject
            TopArtist(
                card = card,
                position = (top?.get("position") as? JsonPrimitive)?.content?.toIntOrNull(),
                trend = when ((top?.get("progress") as? JsonPrimitive)?.content) {
                    "up" -> Trend.Up
                    "down" -> Trend.Down
                    "same" -> Trend.Same
                    "new" -> Trend.New
                    else -> null
                },
                listenedSeconds = ((obj["listenTimeSeconds"] as? JsonPrimitive)?.content?.toLongOrNull() ?: 0L)
                    .coerceAtLeast(0L),
            )
            // Повтор исполнителя сломал бы ключи списка: оставляем первое вхождение.
        }.distinctBy { it.card.id }
    }

    /**
     * Разбор `{"tracks":[{"track":{"track":{"id":…}},"playCount":8}]}`: пары
     * «идентификатор, число прослушиваний». Элемент без годного числового
     * идентификатора пропускается, нет `playCount` — 0.
     */
    internal fun parseTopTrackEntries(root: JsonObject): List<Pair<String, Int>> {
        val body = root["result"] as? JsonObject ?: root
        return (body["tracks"] as? JsonArray).orEmpty().mapNotNull { item ->
            val obj = item as? JsonObject ?: return@mapNotNull null
            val inner = (obj["track"] as? JsonObject)?.get("track") as? JsonObject
            val id = (inner?.get("id") as? JsonPrimitive)?.content?.takeIf(::isNumericId)
                ?: return@mapNotNull null
            val count = (obj["playCount"] as? JsonPrimitive)?.content?.toIntOrNull()?.coerceAtLeast(0) ?: 0
            id to count
        }
    }

    /** Треки подборки: `GET /users/{uid}/playlists/{kind}`. */
    suspend fun playlistTracks(token: String, ownerUid: Long, kind: Long): List<Track> =
        playlistDetails(token, ownerUid, kind).tracks

    /** Плейлист целиком (карточка, описание, треки) одним запросом `GET /users/{uid}/playlists/{kind}`. */
    suspend fun playlistDetails(token: String, ownerUid: Long, kind: Long): PlaylistDetails =
        withContext(Dispatchers.IO) {
            val obj = get(token, "$API_BASE/users/$ownerUid/playlists/$kind")
            parsePlaylistDetails(obj["result"] as? JsonObject, ownerUid, kind)
        }

    /**
     * Разбор плейлиста. Нет `result` или карточка не читается — карточка из аргументов
     * (uid, kind) и того, что есть: страница не падает.
     */
    internal fun parsePlaylistDetails(result: JsonObject?, ownerUid: Long, kind: Long): PlaylistDetails {
        // Недоступные треки остаются в списке (серые), в очередь их отсеивает плеер.
        val tracks = (result?.get("tracks") as? JsonArray).orEmpty()
            .mapNotNull { item -> (item as? JsonObject)?.get("track")?.let { parseTrackSafe(it) } }
        val card = result?.let { parsePlaylistCard(it, liked = false) }
            ?: PlaylistCard(
                uid = ownerUid,
                kind = kind,
                title = result?.str("title")?.takeIf { it.isNotBlank() } ?: "Плейлист",
                coverUri = null,
                trackCount = tracks.size,
            )
        val description = result?.str("description")?.trim()?.takeIf { it.isNotEmpty() }
        return PlaylistDetails(card, description, tracks)
    }

    // ------------------------------------------------------------ коллекция

    /**
     * Свои плейлисты (без «Мне нравится», `kind` 3) и понравившиеся чужие.
     * Один из двух запросов не удался — берём второй; оба — ошибка.
     */
    suspend fun userPlaylists(token: String, uid: Long): List<PlaylistCard> =
        withContext(Dispatchers.IO) {
            val own = runCatching {
                val arr = get(token, "$API_BASE/users/$uid/playlists/list")["result"]?.jsonArray
                    ?: throw IllegalStateException("нет result у плейлистов")
                arr.mapNotNull { parsePlaylistCard(it, liked = false) }
                    .filter { it.kind != LIKED_PLAYLIST_KIND }
                    .distinctBy { it.uid to it.kind }
            }
            val liked = runCatching {
                val arr = get(token, "$API_BASE/users/$uid/likes/playlists")["result"]?.jsonArray
                    ?: throw IllegalStateException("нет result у понравившихся плейлистов")
                // Недавно отмеченные первыми, как на десктопе.
                recentFirst(arr, "playlist").mapNotNull { parsePlaylistCard(it, liked = true) }
                    .distinctBy { it.uid to it.kind }
            }
            // Ошибка авторизации важнее частичного результата.
            (own.exceptionOrNull() as? UnauthorizedException)?.let { throw it }
            (liked.exceptionOrNull() as? UnauthorizedException)?.let { throw it }
            if (own.isFailure && liked.isFailure) {
                throw own.exceptionOrNull() ?: IllegalStateException("плейлисты не получены")
            }
            val mine = own.getOrDefault(emptyList())
            mine + liked.getOrDefault(emptyList()).filter { l ->
                mine.none { it.uid == l.uid && it.kind == l.kind }
            }
        }

    /** Только свои плейлисты (для выбора при добавлении трека): без «Мне нравится» и чужих. */
    suspend fun ownPlaylists(token: String, uid: Long): List<PlaylistCard> = withContext(Dispatchers.IO) {
        val arr = get(token, "$API_BASE/users/$uid/playlists/list")["result"] as? JsonArray
            ?: throw IllegalStateException("нет result у плейлистов")
        PlaylistEdit.ownPlaylists(
            arr.mapNotNull { parsePlaylistCard(it, liked = false) }.distinctBy { it.uid to it.kind },
            uid,
        )
    }

    /** Понравившиеся альбомы, недавние первыми. */
    suspend fun likedAlbums(token: String, uid: Long): List<AlbumCard> = withContext(Dispatchers.IO) {
        val arr = get(token, "$API_BASE/users/$uid/likes/albums?rich=true")["result"] as? JsonArray
            ?: throw IllegalStateException("нет result у альбомов")
        recentFirst(arr, "album").mapNotNull(::parseAlbumCard).distinctBy { it.id }
    }

    /** Понравившиеся исполнители, недавние первыми. */
    suspend fun likedArtists(token: String, uid: Long): List<ArtistCard> = withContext(Dispatchers.IO) {
        val arr = get(token, "$API_BASE/users/$uid/likes/artists?with-timestamps=true")["result"] as? JsonArray
            ?: throw IllegalStateException("нет result у исполнителей")
        recentFirst(arr, "artist").mapNotNull(::parseArtistCard).distinctBy { it.id }
    }

    /** Альбом с треками: диски склеиваются по порядку. */
    suspend fun albumWithTracks(token: String, id: String): AlbumDetails = withContext(Dispatchers.IO) {
        if (!isNumericId(id)) throw NotFoundException()
        val result = get(token, "$API_BASE/albums/$id/with-tracks")["result"] as? JsonObject
            ?: throw IllegalStateException("нет result у альбома")
        val card = parseAlbumCard(result) ?: throw NotFoundException()
        val tracks = (result["volumes"] as? JsonArray).orEmpty().flatMap { volume ->
            (volume as? JsonArray).orEmpty().mapNotNull { parseTrackSafe(it) }
        }
        AlbumDetails(card, tracks)
    }

    /**
     * Исполнитель: `brief-info` (шапка, популярные треки, первые альбомы). Если
     * в нём ровно 9 альбомов, а всего больше, догружается `direct-albums`.
     */
    suspend fun artistBrief(token: String, id: String): ArtistDetails = withContext(Dispatchers.IO) {
        if (!isNumericId(id)) throw NotFoundException()
        val result = get(token, "$API_BASE/artists/$id/brief-info")["result"] as? JsonObject
            ?: throw IllegalStateException("нет result у исполнителя")
        val card = (result["artist"] as? JsonObject)?.let(::parseArtistCard)
            ?: throw NotFoundException()
        val popular = (result["popularTracks"] as? JsonArray).orEmpty().mapNotNull { parseTrackSafe(it) }
        var albums = (result["albums"] as? JsonArray).orEmpty().mapNotNull(::parseAlbumCard)
        if (albums.size == BRIEF_ALBUMS && card.albumsCount > albums.size) {
            try {
                directAlbums(token, id, card.albumsCount).takeIf { it.isNotEmpty() }?.let { albums = it }
            } catch (_: Exception) {
                // Дозагрузка не удалась: остаются первые альбомы из brief-info.
            }
        }
        // На стыке страниц direct-albums альбом может повториться: ключи списка должны быть уникальны.
        ArtistDetails(card, popular, albums.distinctBy { it.id }, parseListeners(result))
    }

    /** `stats.lastMonthListeners`: только настоящее целое неотрицательное число (не строка, не дробь). */
    internal fun parseListeners(result: JsonObject): Long? {
        val p = (result["stats"] as? JsonObject)?.get("lastMonthListeners") as? JsonPrimitive ?: return null
        if (p.isString) return null
        return p.content.toLongOrNull()?.takeIf { it >= 0 }
    }

    /**
     * Страница «Все треки» исполнителя: `GET /artists/{id}/tracks?page=N&page-size=100`,
     * `page` с нуля. Ответ `{"result":{"pager":{"total":N},"tracks":[Track]}}`; элемент
     * без годных данных пропускается, остальное терпимо.
     */
    suspend fun artistTracks(token: String, id: String, page: Int): ArtistTracksPage =
        withContext(Dispatchers.IO) {
            if (!isNumericId(id)) throw NotFoundException()
            val result = get(token, "$API_BASE/artists/$id/tracks?page=$page&page-size=$ARTIST_TRACKS_PAGE")["result"]
                as? JsonObject ?: throw IllegalStateException("нет result у треков исполнителя")
            parseArtistTracks(result)
        }

    internal fun parseArtistTracks(result: JsonObject): ArtistTracksPage {
        val raw = (result["tracks"] as? JsonArray).orEmpty()
        val tracks = raw.mapNotNull { parseTrackSafe(it) }
        val total = (result.str("pager", "total") ?: result.str("total"))?.toIntOrNull() ?: 0
        return ArtistTracksPage(tracks, maxOf(total, tracks.size), raw.size)
    }

    /** Все альбомы исполнителя страницами по 100, не больше 10 страниц. */
    private fun directAlbums(token: String, id: String, expected: Int): List<AlbumCard> {
        val out = mutableListOf<AlbumCard>()
        for (page in 0 until MAX_ALBUM_PAGES) {
            val obj = get(token, "$API_BASE/artists/$id/direct-albums?page=$page&page-size=100&sort-by=year")
            val items = ((obj["result"] as? JsonObject)?.get("albums") as? JsonArray)
                .orEmpty().mapNotNull(::parseAlbumCard)
            out += items
            if (items.isEmpty() || out.size >= expected) break
        }
        return out
    }

    /** Элементы списка коллекции: распаковка обёртки и сортировка по `timestamp` (новые первыми). */
    private fun recentFirst(arr: JsonArray, wrapper: String): List<JsonObject> =
        arr.mapNotNull { it as? JsonObject }
            .sortedByDescending { it.str("timestamp") ?: "" }
            .map { (it[wrapper] as? JsonObject) ?: it }

    internal fun parseTrackSafe(element: kotlinx.serialization.json.JsonElement): Track? =
        try {
            parseTrack(element)
        } catch (_: Exception) {
            null
        }

    private fun hasError(obj: JsonObject): Boolean =
        obj["error"].let { it != null && it !is kotlinx.serialization.json.JsonNull }

    internal fun parseAlbumCard(element: kotlinx.serialization.json.JsonElement): AlbumCard? {
        val a = element as? JsonObject ?: return null
        if (hasError(a)) return null
        val id = a.str("id")?.takeIf(::isNumericId) ?: return null
        val title = a.str("title")?.takeIf { it.isNotBlank() } ?: return null
        val artists = (a["artists"] as? JsonArray).orEmpty().mapNotNull { r ->
            val o = r as? JsonObject ?: return@mapNotNull null
            ArtistRef(o.str("id"), o.str("name") ?: return@mapNotNull null)
        }
        return AlbumCard(
            id = id,
            sourceTitle = title,
            version = a.str("version")?.takeIf { it.isNotBlank() },
            year = a.str("year")?.toIntOrNull(),
            kind = when (a.str("type")) {
                "single" -> AlbumKind.Single
                "compilation" -> AlbumKind.Compilation
                else -> AlbumKind.Album
            },
            sourceArtists = artists,
            sourceCoverUri = (a.str("coverUri") ?: a.str("ogImage"))?.takeIf { it.contains("%%") },
            trackCount = a.str("trackCount")?.toIntOrNull() ?: 0,
        )
    }

    internal fun parseArtistCard(element: kotlinx.serialization.json.JsonElement): ArtistCard? {
        val a = element as? JsonObject ?: return null
        if (hasError(a)) return null
        val id = a.str("id")?.takeIf(::isNumericId) ?: return null
        val name = a.str("name")?.takeIf { it.isNotBlank() } ?: return null
        return ArtistCard(
            id = id,
            name = name,
            coverUri = (a.str("cover", "uri") ?: a.str("ogImage"))?.takeIf { it.contains("%%") },
            albumsCount = a.str("counts", "directAlbums")?.toIntOrNull() ?: 0,
            tracksCount = a.str("counts", "tracks")?.toIntOrNull()?.takeIf { it >= 0 },
        )
    }

    // ------------------------------------------------------------- история

    /**
     * Сообщение о прослушивании: `POST /play-audio` (форма). Поля — как у
     * десктопа. Токен только в заголовке. Ошибка — исключение с кодом ответа
     * (без токена и адреса); вызывающий её глотает.
     */
    suspend fun playAudio(
        token: String,
        uid: Long,
        trackId: String,
        albumId: String?,
        playId: String,
        lengthSeconds: Int?,
        playedSeconds: Int,
        startedAtMs: Long,
    ) {
        withContext(Dispatchers.IO) {
            if (!isNumericId(trackId) || ownTrack(trackId)) return@withContext
            val form = FormBody.Builder()
                .add("track-id", trackId)
                .add("from-cache", "false")
                .add("from", PLAY_FROM)
                .add("play-id", playId)
                .add("uid", uid.toString())
                .add("timestamp", utcStamp(startedAtMs))
                .add("client-now", utcStamp(System.currentTimeMillis()))
                .add("total-played-seconds", playedSeconds.toString())
                .add("end-position-seconds", playedSeconds.toString())
            albumId?.takeIf(::isNumericId)?.let { form.add("album-id", it) }
            lengthSeconds?.let { form.add("track-length-seconds", it.toString()) }
            http.newCall(
                Request.Builder()
                    .url("$API_BASE/play-audio")
                    .header("Authorization", "OAuth $token")
                    .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                    .post(form.build()).build(),
            ).execute().use { resp ->
                if (!resp.isSuccessful) throw IllegalStateException("play-audio: ответ ${resp.code}")
            }
        }
    }

    /** Трек из ответа истории: полная модель или только идентификатор. */
    internal class RawSlot(val track: Track?, val id: String?)
    internal class RawGroup(val context: HistoryContext, val slots: List<RawSlot>)
    internal class RawDay(val date: java.time.LocalDate?, val groups: List<RawGroup>)

    /**
     * История с сервера: `GET /music-history`. Дни свежие первыми; полные модели
     * есть у первых треков, остальные догружаются пачкой. Не больше 30 дней и 300
     * треков. Форма ответа проверена вживую 2026-12-05 (десктопный `history-check`);
     * прослушиваний Plastinka сервер здесь не показывает — их переносит
     * `datasync/HistorySync.kt`.
     */
    suspend fun history(token: String): List<HistoryDay> = withContext(Dispatchers.IO) {
        val rawDays = parseHistory(get(token, "$API_BASE/music-history?fullModelsCount=$HISTORY_FULL_MODELS"))
        val missing = rawDays.flatMap { d -> d.groups.flatMap { g -> g.slots } }
            .mapNotNull { it.id }.distinct()
        val loaded = if (missing.isEmpty()) emptyMap() else tracks(token, missing).associateBy { it.id }
        buildHistory(rawDays, loaded)
    }

    /** Сборка дней: недоступные и не найденные (без названия) отбрасываются, пустые группы и дни — тоже. */
    internal fun buildHistory(rawDays: List<RawDay>, loaded: Map<String, Track>): List<HistoryDay> =
        rawDays.mapNotNull { day ->
            val groups = day.groups.mapNotNull { g ->
                val tracks = g.slots.mapNotNull { it.track ?: it.id?.let(loaded::get) }
                    .filter { it.title.isNotBlank() }
                tracks.takeIf { it.isNotEmpty() }?.let { HistoryGroup(g.context, it) }
            }
            groups.takeIf { it.isNotEmpty() }?.let { HistoryDay(day.date, it) }
        }

    /**
     * Разбор ответа `/music-history` без сети. Нет `result` или `historyTabs` —
     * исключение («непонятный ответ»). Группа с неразобранным контекстом не
     * выбрасывается: её треки идут с подписью «Прослушивания».
     */
    internal fun parseHistory(root: JsonObject): List<RawDay> {
        val result = root["result"] as? JsonObject
            ?: throw IllegalStateException("нет result у истории")
        val tabs = result["historyTabs"] as? JsonArray
            ?: throw IllegalStateException("нет historyTabs у истории")
        var budget = HISTORY_MAX_TRACKS
        val rawDays = mutableListOf<RawDay>()
        for (tab in tabs.take(HISTORY_MAX_DAYS)) {
            if (budget <= 0) break
            val tabObj = tab as? JsonObject ?: continue
            val date = tabObj.str("date")?.take(10)?.let { runCatching { java.time.LocalDate.parse(it) }.getOrNull() }
            val groups = mutableListOf<RawGroup>()
            for (item in (tabObj["items"] as? JsonArray).orEmpty()) {
                if (budget <= 0) break
                val itemObj = item as? JsonObject ?: continue
                val context = parseHistoryContext(itemObj["context"]) ?: HistoryContext.Other(HISTORY_OTHER_TITLE)
                val slots = (itemObj["tracks"] as? JsonArray).orEmpty()
                    .mapNotNull(::parseHistorySlot).take(budget)
                budget -= slots.size
                if (slots.isNotEmpty()) groups += RawGroup(context, slots)
            }
            if (groups.isNotEmpty()) rawDays += RawDay(date, groups)
        }
        return rawDays
    }

    /** `{type, data:{itemId, fullModel}}` у трека. */
    private fun parseHistorySlot(element: kotlinx.serialization.json.JsonElement): RawSlot? {
        val data = (element as? JsonObject)?.get("data") as? JsonObject ?: return null
        (data["fullModel"] as? JsonObject)?.let { parseTrackSafe(it) }?.let { return RawSlot(it, null) }
        val id = (data["itemId"] as? JsonObject)?.str("trackId") ?: return null
        return RawSlot(null, id)
    }

    /**
     * `{type, data:{itemId, fullModel}}` у контекста. `fullModel` — обёртка
     * (`{album}`, `{artist}`, `{playlist}`), запасной путь — поля на её верхнем
     * уровне. Не разобралось — `null`.
     */
    private fun parseHistoryContext(element: kotlinx.serialization.json.JsonElement?): HistoryContext? {
        val o = element as? JsonObject ?: return null
        val kind = o.str("type") ?: return null
        val data = o["data"] as? JsonObject
        val itemId = data?.get("itemId")
        val full = data?.get("fullModel") as? JsonObject
        val idObj = itemId as? JsonObject
        // Идентификатор — в itemId (строкой или объектом {id}) или в самой модели.
        fun single(modelKey: String): String? = (
            idObj?.str("id")
                ?: (itemId as? JsonPrimitive)?.takeIf { it !is kotlinx.serialization.json.JsonNull }?.content
                ?: full?.str(modelKey, "id")
                ?: full?.str("id")
            )?.takeIf(::isNumericId)
        return when (kind) {
            "album" -> HistoryContext.Album(
                single("album") ?: return null,
                full?.str("album", "title") ?: full?.str("title") ?: "Альбом",
            )
            "artist" -> HistoryContext.Artist(
                single("artist") ?: return null,
                full?.str("artist", "name") ?: full?.str("name") ?: "Исполнитель",
            )
            "playlist" -> {
                val uid = (
                    idObj?.str("uid") ?: full?.str("playlist", "owner", "uid") ?: full?.str("playlist", "uid")
                        ?: full?.str("owner", "uid") ?: full?.str("uid")
                    )?.takeIf(::isNumericId) ?: return null
                val plKind = (idObj?.str("kind") ?: full?.str("playlist", "kind") ?: full?.str("kind"))
                    ?.takeIf(::isNumericId) ?: return null
                HistoryContext.Playlist(uid, plKind, full?.str("playlist", "title") ?: full?.str("title") ?: "Плейлист")
            }
            "wave" -> HistoryContext.Wave
            else -> HistoryContext.Other(full?.str("title") ?: full?.str("name") ?: "Подборка")
        }
    }

    /** Плейлист из списка: элемент либо сам плейлист, либо обёртка `{playlist}`. */
    internal fun parsePlaylistCard(element: kotlinx.serialization.json.JsonElement, liked: Boolean): PlaylistCard? {
        val outer = (element as? JsonObject) ?: return null
        val pl = (outer["playlist"] as? JsonObject) ?: outer
        val uid = (pl.str("uid") ?: pl.str("owner", "uid"))?.toLongOrNull() ?: return null
        val kind = pl.str("kind")?.toLongOrNull() ?: return null
        val title = pl.str("title") ?: return null
        val cover = pl["cover"] as? JsonObject
        val coverUri = cover?.str("uri")?.takeIf { it.contains("%%") }
            ?: (cover?.get("itemsUri") as? kotlinx.serialization.json.JsonArray)
                ?.firstNotNullOfOrNull { (it as? JsonPrimitive)?.content?.takeIf { s -> s.contains("%%") } }
            ?: pl.str("ogImage")?.takeIf { it.contains("%%") }
        return PlaylistCard(
            uid = uid,
            kind = kind,
            title = title,
            coverUri = coverUri,
            trackCount = pl.str("trackCount")?.toIntOrNull() ?: 0,
            liked = liked,
            ownerName = (pl.str("owner", "name")?.trim()?.takeIf { it.isNotEmpty() }
                ?: pl.str("owner", "login")?.trim()?.takeIf { it.isNotEmpty() }),
        )
    }

    private fun parseBatch(text: String, fallbackSession: String?): WaveBatch? {
        val result = json.parseToJsonElement(text).jsonObject["result"]?.jsonObject
            ?: throw IllegalStateException("нет result у волны")
        if (result["unknownSession"]?.jsonPrimitive?.content == "true") return null
        val session = result["radioSessionId"]?.jsonPrimitive?.content ?: fallbackSession
            ?: throw IllegalStateException("нет radioSessionId")
        val batchId = result["batchId"]?.jsonPrimitive?.content
            ?: throw IllegalStateException("нет batchId")
        val from = result["wave"]?.jsonObject?.get("idForFrom")?.jsonPrimitive?.content
        val tracks = result["sequence"]?.jsonArray
            ?.filter { it.jsonObject["type"]?.jsonPrimitive?.content != "nontrack" }
            ?.mapNotNull { element ->
                val item = element.jsonObject
                val track = item["track"]?.let(::parseTrack) ?: return@mapNotNull null
                if (!track.available) return@mapNotNull null
                // VibeColorizer: derivedColors и hue из ответа волны.
                val colors = item["track"]?.jsonObject?.get("derivedColors")?.jsonObject
                val vibe = ru.plastinka.data.VibeColors(
                    accent = colors?.get("accent")?.jsonPrimitive?.content?.takeIf { it.startsWith("#") },
                    average = colors?.get("average")?.jsonPrimitive?.content?.takeIf { it.startsWith("#") },
                    hue = item["trackParameters"]?.jsonObject?.get("hue")
                        ?.jsonPrimitive?.content?.toDoubleOrNull(),
                )
                track.copy(
                    vibe = vibe.takeIf { it.accent != null || it.average != null || it.hue != null },
                )
            }
            .orEmpty()
        return WaveBatch(session, batchId, from, tracks)
    }

    // ------------------------------------------------------------- служебное

    private fun post(
        token: String,
        url: String,
        body: kotlinx.serialization.json.JsonObject,
    ): String {
        val request = Request.Builder()
            .url(url)
            .header("Authorization", "OAuth $token")
            .header("X-Yandex-Music-Client", MUSIC_CLIENT)
            .post(
                body.toString()
                    .toRequestBody("application/json; charset=utf-8".toMediaType()),
            )
            .build()
        val response = http.newCall(request).execute()
        return response.use { resp ->
            when {
                resp.code == 401 || resp.code == 403 -> throw UnauthorizedException()
                !resp.isSuccessful -> throw HttpStatusException(resp.code)
                else -> resp.body?.string().orEmpty()
            }
        }
    }

    /** Токен не принят (401/403): нужен повторный вход. */
    open class UnauthorizedException : Exception("вход больше не действует")

    /** 403: для потока и входа то же, что 401, но в каталоге значит «не показывают» ([isGone]). */
    class ForbiddenException : UnauthorizedException()

    /**
     * GET потоковых методов (`get-file-info`, `download-info`). Токен не принят только при 401;
     * 403 у потока значит «нет прав на трек» (как на десктопе), поэтому это обычный код ответа.
     */
    private fun getStream(token: String, url: String): JsonObject {
        val response = http.newCall(
            Request.Builder()
                .url(url)
                .header("Authorization", "OAuth $token")
                .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                .get().build()
        ).execute()
        return response.use { resp ->
            val text = resp.body?.string().orEmpty()
            when {
                resp.code == 401 -> throw UnauthorizedException()
                !resp.isSuccessful -> throw HttpStatusException(resp.code)
                else -> json.parseToJsonElement(text).jsonObject
            }
        }
    }

    /** Запрос каталога. Гостевой ([GUEST]) уходит вовсе без входа: ни токена, ни uid. */
    internal fun catalogRequest(token: String, url: String): Request {
        val request = Request.Builder()
            .url(url)
            .header("X-Yandex-Music-Client", MUSIC_CLIENT)
        if (token != GUEST) request.header("Authorization", "OAuth $token")
        return request.get().build()
    }

    private fun get(token: String, url: String): JsonObject {
        val response = http.newCall(catalogRequest(token, url)).execute()
        return response.use { resp ->
            val text = resp.body?.string().orEmpty()
            when {
                resp.code == 403 -> throw ForbiddenException()
                resp.code == 401 -> throw UnauthorizedException()
                !resp.isSuccessful -> throw HttpStatusException(resp.code)
                else -> json.parseToJsonElement(text).jsonObject
            }
        }
    }

    private fun parseTrack(element: kotlinx.serialization.json.JsonElement): Track? {
        val t = element.jsonObject
        val id = t["id"]?.jsonPrimitive?.content ?: return null
        val artists = t["artists"]?.jsonArray?.mapNotNull { a ->
            val obj = a.jsonObject
            ArtistRef(
                id = obj["id"]?.jsonPrimitive?.content,
                name = obj["name"]?.jsonPrimitive?.content ?: return@mapNotNull null,
            )
        }.orEmpty()
        val album = t["albums"]?.jsonArray?.firstOrNull()?.jsonObject
        return Track(
            id = id,
            sourceTitle = t["title"]?.jsonPrimitive?.content ?: "",
            sourceArtists = artists,
            albumId = album?.get("id")?.jsonPrimitive?.content,
            albumTitle = album?.get("title")?.jsonPrimitive?.content,
            durationMs = t["durationMs"]?.jsonPrimitive?.content?.toLongOrNull(),
            available = t["available"]?.jsonPrimitive?.content != "false",
            sourceCoverUri = album?.get("coverUri")?.jsonPrimitive?.content
                ?: t["coverUri"]?.jsonPrimitive?.content,
            loudness = parseLoudness(t["r128"]),
            explicit = (t["contentWarning"] as? JsonPrimitive)?.content == "explicit",
            clean = (t["contentWarning"] as? JsonPrimitive)?.content == "clean",
            version = (t["version"] as? JsonPrimitive)?.takeIf { it.isString }?.content?.takeIf { it.isNotBlank() },
            lyrics = LyricsHint.parse(t),
        )
    }

    /** `r128`: `{"i": -9.4, "tp": 0.2}`; без обоих конечных чисел — `null`. */
    private fun parseLoudness(element: kotlinx.serialization.json.JsonElement?): Loudness? {
        val obj = element as? JsonObject ?: return null
        fun number(key: String): Double? =
            (obj[key] as? JsonPrimitive)?.content?.toDoubleOrNull()?.takeIf { it.isFinite() }
        return Loudness(number("i") ?: return null, number("tp") ?: return null)
    }

    companion object {
        const val API_BASE = "https://api.music.yandex.net"
        const val OAUTH_BASE = "https://oauth.yandex.ru"
        const val AVATAR_INFO_URL = "https://login.yandex.ru/info?format=json"
        private const val AVATAR_MAX_BODY = 64L * 1024
        private const val AVATAR_MAX_ID = 128
        const val MUSIC_CLIENT = "YandexMusicAndroid/24023621"
        const val CLIENT_ID = "23cabbbdc6cd418abb4b39c32c41195d"
        const val CLIENT_SECRET = "53bc75238f0c4d08a118e51fe9203300"
        const val SIGN_KEY = "p93jhgh689SBReK6ghtw62"
        const val SIGN_SALT = "XGRlBW9FXlekgbPrRHuSiA"
        const val TRANSPORT = "raw"
        const val WAVE_SEED = "user:onyourwave"
        const val WAVE_QUEUE_LEN = 5

        /** `kind` плейлиста «Мне нравится»: у него свой раздел. */
        const val LIKED_PLAYLIST_KIND = 3L

        /** Сколько альбомов отдаёт `brief-info` и сколько страниц `direct-albums` читаем. */
        private const val BRIEF_ALBUMS = 9
        /** Треков на страницу «Все треки» (как на десктопе). */
        const val ARTIST_TRACKS_PAGE = 100
        /** Сколько просить у полок коллекции (как на десктопе). */
        private const val MET_ARTISTS = 16
        private const val NEW_RELEASES = 30
        private const val MAX_ALBUM_PAGES = 10

        /** Последняя страница поиска: на больших номерах сервер отвечает 400. */
        const val SEARCH_MAX_PAGE = 99

        /** Откуда играем (поле `from`): наш клиент, без личных данных. */
        private const val PLAY_FROM = "plastinka"

        private val STAMP = java.time.format.DateTimeFormatter
            .ofPattern("yyyy-MM-dd'T'HH:mm:ss.SSS'Z'")
            .withZone(java.time.ZoneOffset.UTC)

        /** RFC 3339 UTC с миллисекундами. */
        fun utcStamp(ms: Long): String = STAMP.format(java.time.Instant.ofEpochMilli(ms))

        /** Пределы истории: полные модели в ответе, дни и треки. */
        private const val HISTORY_FULL_MODELS = 50
        private const val HISTORY_MAX_DAYS = 30
        private const val HISTORY_MAX_TRACKS = 300
        private const val HISTORY_OTHER_TITLE = "Прослушивания"

        /** Идентификатор для адреса запроса: только цифры. */
        fun isNumericId(id: String): Boolean = id.length in 1..20 && id.all { it in '0'..'9' }

        /** Запрос «Нравится» исполнителю; `null`, если id не число. */
        internal fun artistLikeRequest(token: String, uid: Long, artistId: String, like: Boolean): Request? {
            if (!isNumericId(artistId)) return null
            val action = if (like) "add-multiple" else "remove"
            return Request.Builder()
                .url("$API_BASE/users/$uid/likes/artists/$action")
                .header("Authorization", "OAuth $token")
                .header("X-Yandex-Music-Client", MUSIC_CLIENT)
                .post(FormBody.Builder().add("artist-ids", artistId).build())
                .build()
        }

        private const val TRACKS_BATCH = 250
        private const val MAX_REJECTED_BEFORE_SUCCESS = 32
        private const val SPLIT_BUDGET = 128

        /**
         * Сервис принимает число от 1 до `Int.MAX_VALUE` или UUID (так выглядят загруженные
         * пользователем треки). Остальное ломает всю пачку (как `plausible_id` на десктопе).
         */
        fun plausibleId(id: String): Boolean {
            if (id.isNotEmpty() && id.all { it in '0'..'9' }) return (id.toIntOrNull() ?: 0) > 0
            return id.length == 36 && id.all { it in '0'..'9' || it in 'a'..'f' || it in 'A'..'F' || it == '-' }
        }
        private val ALLOWED_HOSTS = listOf(
            "oauth.yandex.ru", "oauth.yandex.com", "ya.ru", "yandex.ru", "yandex.com",
        )

        /**
         * Только https и только хосты Яндекса. Хост берётся разбором адреса,
         * а не подстрокой: `https://чужой.хост?x=.yandex.net` не проходит.
         */
        fun allowedUrl(url: String): Boolean {
            val parsed = url.toHttpUrlOrNull() ?: return false
            if (!parsed.isHttps) return false
            val host = parsed.host.lowercase()
            return host.endsWith(".yandex.net") || host.endsWith(".yandex.ru")
        }

        fun urlEncode(text: String): String =
            java.net.URLEncoder.encode(text, Charsets.UTF_8.name())

        fun xmlTag(xml: String, tag: String): String? {
            val open = "<$tag>"
            val close = "</$tag>"
            val start = xml.indexOf(open)
            if (start < 0) return null
            val end = xml.indexOf(close, start)
            if (end < 0) return null
            return xml.substring(start + open.length, end).trim()
        }

        fun defaultHttp(): OkHttpClient = OkHttpClient.Builder()
            .connectTimeout(15, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .build()
    }
}
