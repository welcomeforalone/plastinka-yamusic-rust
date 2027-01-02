package ru.plastinka.download.platform

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import okhttp3.OkHttpClient
import okhttp3.Request
import ru.plastinka.data.AudioQuality
import ru.plastinka.data.StreamResult
import ru.plastinka.data.YandexApi
import ru.plastinka.download.Cover
import ru.plastinka.download.DownloadNet
import ru.plastinka.download.HttpReply
import ru.plastinka.download.LinkResult
import ru.plastinka.download.MAX_COVER_BYTES
import ru.plastinka.download.MetaResult
import ru.plastinka.download.SoundSource
import ru.plastinka.download.coverUrlOf
import ru.plastinka.download.isCoverHost
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.util.concurrent.TimeUnit

/**
 * Сеть скачивания на OkHttp. Звук и обложки идут отдельным клиентом [audioHttp] без заголовка
 * `Authorization`: токен уходит только в запросы к API Яндекс Музыки (ссылка на звук, метаданные).
 */
class OkHttpDownloadNet(
    private val api: YandexApi,
    private val tokens: () -> String?,
    private val audioHttp: OkHttpClient = defaultAudioHttp(),
    private val quality: () -> AudioQuality,
) : DownloadNet {

    override suspend fun soundLink(source: SoundSource): LinkResult = when (source) {
        is SoundSource.Direct -> LinkResult.Url(source.url, null)
        is SoundSource.Track -> {
            val token = tokens()
            if (token == null) {
                LinkResult.Unauthorized
            } else {
                when (val result = api.streamUrl(token, source.id, quality())) {
                    is StreamResult.Url -> LinkResult.Url(result.url, result.codec.ifBlank { null }, result.kbps)
                    StreamResult.Unavailable -> LinkResult.Unavailable
                    StreamResult.Unauthorized -> LinkResult.Unauthorized
                    is StreamResult.Error -> LinkResult.Error(result.network)
                }
            }
        }
    }

    override suspend fun open(url: String, from: Long): HttpReply = withContext(Dispatchers.IO) {
        // Только https: прямые ссылки списка уже проверены, но запрос по чужой схеме не шлём.
        if (!url.startsWith("https://")) throw IOException("ссылка не https")
        val request = try {
            Request.Builder().url(url).apply { if (from > 0) header("Range", "bytes=$from-") }.get().build()
        } catch (e: IllegalArgumentException) {
            throw IOException("ссылка не разобрана")
        }
        val response = audioHttp.newCall(request).execute()
        val body = response.body
        if (body == null) {
            response.close()
            throw IOException("пустой ответ")
        }
        HttpReply(
            status = response.code,
            contentRange = response.header("Content-Range"),
            contentType = response.header("Content-Type"),
            contentLength = body.contentLength(),
            body = body.byteStream(),
            onClose = { response.close() },
        )
    }

    override suspend fun trackMeta(trackId: String): MetaResult {
        val token = tokens() ?: return MetaResult.Unauthorized
        return try {
            MetaResult.Ok(api.trackMeta(token, trackId))
        } catch (e: CancellationException) {
            throw e
        } catch (e: YandexApi.UnauthorizedException) {
            MetaResult.Unauthorized
        } catch (e: Exception) {
            MetaResult.Failed
        }
    }

    override suspend fun cover(template: String): Cover? = withContext(Dispatchers.IO) {
        val first = coverUrlOf(template) ?: return@withContext null
        try {
            fetchCover(first)
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            null
        }
    }

    /** Редиректы руками: после каждого хост проверяется заново. Тело читается до [MAX_COVER_BYTES]. */
    private fun fetchCover(start: String): Cover? {
        val client = audioHttp.newBuilder().followRedirects(false).followSslRedirects(false).build()
        var url = start
        repeat(MAX_REDIRECTS + 1) {
            client.newCall(Request.Builder().url(url).get().build()).execute().use { response ->
                if (response.isRedirect) {
                    val next = response.header("Location")?.let { response.request.url.resolve(it) } ?: return null
                    if (!next.isHttps || !isCoverHost(next.host)) return null
                    url = next.toString()
                    return@use
                }
                if (!response.isSuccessful) return null
                val body = response.body ?: return null
                if (body.contentLength() > MAX_COVER_BYTES) return null
                val out = ByteArrayOutputStream()
                val buffer = ByteArray(16 * 1024)
                body.byteStream().use { input ->
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        if (out.size() + n > MAX_COVER_BYTES) return null
                        out.write(buffer, 0, n)
                    }
                }
                return Cover.fromBytes(out.toByteArray())
            }
        }
        return null
    }

    companion object {
        private const val MAX_REDIRECTS = 3

        /**
         * Без `Authorization`, чтение до 30 с, общего таймаута вызова нет (файл может качаться долго).
         * Один клиент на приложение: у каждого клиента свои пул соединений и потоки, а задание
         * создаётся на каждый трек.
         */
        private val sharedAudioHttp: OkHttpClient by lazy {
            OkHttpClient.Builder()
                .connectTimeout(15, TimeUnit.SECONDS)
                .readTimeout(30, TimeUnit.SECONDS)
                .callTimeout(0, TimeUnit.SECONDS)
                .build()
        }

        fun defaultAudioHttp(): OkHttpClient = sharedAudioHttp
    }
}
