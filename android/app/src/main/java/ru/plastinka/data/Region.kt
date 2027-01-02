package ru.plastinka.data

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.async
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.SerializationException
import okhttp3.CookieJar
import okhttp3.OkHttpClient
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.TimeUnit

/*
 * Музыка, которую Яндекс прячет по региону аккаунта (как `src/region.rs`).
 *
 * Каталог с токеном показывает то, что разрешено в регионе аккаунта, а без токена — то, что
 * разрешено по IP-адресу. Если аккаунт из одной страны, а человек в другой, часть альбомов в
 * поиске пропадает, хотя звук многих из них Яндекс отдаёт. Поэтому тот же запрос шлём ещё раз
 * как гость и добавляем то, чего не хватает.
 *
 * Отдадут ли звук, каталог не говорит: у гостя всё `available = true`. Поэтому добавленный трек
 * недоступен, пока звук не дали с аккаунтом. Первые проверяем здесь, остальные — [Relink], когда
 * их видно. Гостевой запрос только помогает: его ошибка или долгий ответ обычному не мешают.
 */

/** «Токен» гостевого запроса: [YandexApi] тогда не ставит заголовок `Authorization`. */
const val GUEST = ""

/** Сколько всего ждать гостевой ответ. */
private const val GUEST_WAIT_MS = 3_000L

/** Сколько добавленных треков проверяем до показа, сколько сразу и как долго. */
private const val CHECK_TRACKS = 24
private const val CHECK_PARALLEL = 8
private const val CHECK_WAIT_MS = 2_000L

/** Треки гостя недоступны, пока звук не проверен. */
internal fun unchecked(tracks: List<Track>): List<Track> = tracks.map { it.copy(available = false) }

/** Ставит в [items] то, что есть только у гостя, на те же места. [known] — номера с прошлых страниц. */
internal fun <T> mergeGuest(items: List<T>, guest: List<T>, known: Set<String>, id: (T) -> String): List<T> {
    val out = items.toMutableList()
    val seen = out.mapTo(HashSet()) { id(it) }
    guest.forEachIndexed { place, item ->
        if (id(item) !in known && seen.add(id(item))) out.add(minOf(place, out.size), item)
    }
    return out
}

/** Слияние поиска. Плейлисты гостя не берём. */
internal fun mergeSearch(kind: SearchKind, main: SearchResult, guest: SearchResult, known: Set<String>): SearchResult {
    if (kind == SearchKind.Playlist) return main
    var best = main.best
    if (kind == SearchKind.All) {
        // Лучший результат гостя берём, только если с аккаунтом его нет.
        val missing = when (val hit = guest.best) {
            is SearchBest.TrackHit -> main.tracks.none { it.id == hit.track.id }
            is SearchBest.AlbumHit -> main.albums.none { it.id == hit.card.id }
            is SearchBest.ArtistHit -> main.artists.none { it.id == hit.card.id }
            is SearchBest.PlaylistHit, null -> false
        }
        if (best == null || missing) {
            best = when (val hit = guest.best) {
                is SearchBest.TrackHit -> SearchBest.TrackHit(hit.track.copy(available = false))
                null -> main.best
                else -> hit
            }
        }
    }
    return main.copy(
        best = best,
        tracks = mergeGuest(main.tracks, unchecked(guest.tracks), known) { it.id },
        albums = mergeGuest(main.albums, guest.albums, known) { it.id },
        artists = mergeGuest(main.artists, guest.artists, known) { it.id },
        hasNext = main.hasNext || guest.hasNext,
    )
}

internal fun mergeArtist(main: ArtistDetails, guest: ArtistDetails): ArtistDetails {
    val a = main.card
    val b = guest.card
    val tracksCount = listOfNotNull(a.tracksCount, b.tracksCount).maxOrNull()
    return main.copy(
        card = a.copy(
            tracksCount = tracksCount,
            albumsCount = maxOf(a.albumsCount, b.albumsCount),
            coverUri = a.coverUri ?: b.coverUri,
        ),
        popular = mergeGuest(main.popular, unchecked(guest.popular), emptySet()) { it.id },
        albums = mergeGuest(main.albums, guest.albums, emptySet()) { it.id },
    )
}

internal fun mergeTracksPage(main: ArtistTracksPage, guest: ArtistTracksPage, known: Set<String>) = ArtistTracksPage(
    tracks = mergeGuest(main.tracks, unchecked(guest.tracks), known) { it.id },
    total = maxOf(main.total, guest.total),
    // 0 значит «страницы кончились»: пока хоть один из двух что-то прислал, это не так.
    fetched = maxOf(main.fetched, guest.fetched),
)

/** Ошибка каталога значит «этого нет»: 403, 404, 410 или непонятный ответ. */
internal fun isGone(e: Throwable): Boolean = when (e) {
    is CancellationException -> false
    is NotFoundException, is YandexApi.ForbiddenException, is SerializationException -> true
    is YandexApi.HttpStatusException -> e.code == 404 || e.code == 410
    // `result` нет в ответе.
    is IllegalStateException -> true
    else -> false
}

/** Отдаёт ли Яндекс этому аккаунту звук трека целиком; `null` — не узнали (сеть, тайм-аут). */
internal suspend fun YandexApi.playable(token: String, id: String): Boolean? =
    when (streamUrl(token, id)) {
        is StreamResult.Url -> true
        StreamResult.Unavailable -> false
        else -> null
    }

/**
 * Каталог с дополнением от гостя. [enabled] — переключатель «Показывать скрытое в регионе» и
 * наличие сети; [playable] — проверка звука с аккаунтом.
 */
class RegionCatalog(
    private val api: YandexApi,
    private val guest: YandexApi,
    private val enabled: () -> Boolean,
    private val playable: suspend (token: String, id: String) -> Boolean?,
) {
    /** Своя область: опоздавший блокирующий запрос никого не задерживает и бросается. */
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)

    /** Обычный запрос и гостевой одновременно. Гостевой `null` — не удался или опоздал. */
    private suspend fun <T> both(main: suspend () -> T, other: suspend () -> T): Pair<Result<T>, T?> = coroutineScope {
        val request = scope.async { runCatching { other() }.getOrNull() }
        val late = async { withTimeoutOrNull(GUEST_WAIT_MS) { request.await() } }
        val found = try {
            Result.success(main())
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Result.failure<T>(e)
        }
        found to late.await()
    }

    private suspend fun openIds(token: String, ids: List<String>): Set<String> {
        val open = ConcurrentHashMap.newKeySet<String>()
        val limit = Semaphore(CHECK_PARALLEL)
        val checks = ids.take(CHECK_TRACKS).map { id ->
            scope.launch {
                limit.withPermit { if (playable(token, id) == true) open.add(id) }
            }
        }
        withTimeoutOrNull(CHECK_WAIT_MS) { checks.joinAll() }
        checks.forEach { it.cancel() }
        return open.toSet()
    }

    /** Проверяет звук треков, которых не было в ответе с аккаунтом ([had]). */
    private suspend fun check(token: String, tracks: List<Track>, had: Set<String>): List<Track> {
        val added = tracks.filter { !it.available && it.id !in had }.map { it.id }
        if (added.isEmpty()) return tracks
        val open = openIds(token, added)
        return tracks.map { if (it.id in open) it.copy(available = true) else it }
    }

    /** Поиск. [known] — номера, которые уже на экране. */
    suspend fun search(token: String, kind: SearchKind, text: String, page: Int, known: Set<String>): SearchResult {
        if (kind == SearchKind.Playlist || !enabled()) return api.search(token, kind, text, page)
        val (main, other) = both({ api.search(token, kind, text, page) }, { guest.search(GUEST, kind, text, page) })
        val found = main.getOrThrow()
        if (other == null) return found
        val had = found.tracks.mapTo(HashSet()) { it.id }
        val merged = mergeSearch(kind, found, other, known)
        val tracks = check(token, merged.tracks, had)
        var best = merged.best
        val hit = best as? SearchBest.TrackHit
        if (hit != null && !hit.track.available) {
            val open = tracks.firstOrNull { it.id == hit.track.id }?.available
                ?: (withTimeoutOrNull(CHECK_WAIT_MS) { playable(token, hit.track.id) } == true)
            best = SearchBest.TrackHit(hit.track.copy(available = open))
        }
        return merged.copy(best = best, tracks = tracks)
    }

    /** Альбом. Гостем спрашиваем, только если с аккаунтом его нет или он пуст. */
    suspend fun album(token: String, id: String): AlbumDetails {
        val found = try {
            Result.success(api.albumWithTracks(token, id))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            Result.failure(e)
        }
        val hidden = found.exceptionOrNull()?.let(::isGone) ?: found.getOrNull()?.tracks.isNullOrEmpty()
        if (!hidden || !enabled()) return found.getOrThrow()
        val request = scope.async { runCatching { guest.albumWithTracks(GUEST, id) }.getOrNull() }
        val other = withTimeoutOrNull(GUEST_WAIT_MS) { request.await() } ?: return found.getOrThrow()
        return other.copy(tracks = check(token, unchecked(other.tracks), emptySet()))
    }

    /** Страница исполнителя вместе со скрытыми альбомами. */
    suspend fun artist(token: String, id: String): ArtistDetails {
        if (!enabled()) return api.artistBrief(token, id)
        val (main, other) = both({ api.artistBrief(token, id) }, { guest.artistBrief(GUEST, id) })
        if (other == null) return main.getOrThrow()
        val found = main.getOrNull()
        val merged = when {
            found != null -> mergeArtist(found, other)
            main.exceptionOrNull()?.let(::isGone) == true -> other.copy(popular = unchecked(other.popular))
            else -> return main.getOrThrow()
        }
        val had = found?.popular.orEmpty().mapTo(HashSet()) { it.id }
        return merged.copy(popular = check(token, merged.popular, had))
    }

    /** Страница «Все треки» исполнителя. */
    suspend fun artistTracks(token: String, id: String, page: Int, known: Set<String>): ArtistTracksPage {
        if (!enabled()) return api.artistTracks(token, id, page)
        val (main, other) = both({ api.artistTracks(token, id, page) }, { guest.artistTracks(GUEST, id, page) })
        if (other == null) return main.getOrThrow()
        val found = main.getOrNull()
        val merged = when {
            found != null -> mergeTracksPage(found, other, known)
            main.exceptionOrNull()?.let(::isGone) == true -> other.copy(tracks = unchecked(other.tracks))
            else -> return main.getOrThrow()
        }
        val had = found?.tracks.orEmpty().mapTo(HashSet()) { it.id }
        return merged.copy(tracks = check(token, merged.tracks, had))
    }

    companion object {
        /** Клиент гостевых запросов: без cookie и кэша, с общим пределом времени. */
        fun guestHttp(http: OkHttpClient): OkHttpClient = http.newBuilder()
            .cookieJar(CookieJar.NO_COOKIES)
            .cache(null)
            .callTimeout(GUEST_WAIT_MS, TimeUnit.MILLISECONDS)
            .build()
    }
}
