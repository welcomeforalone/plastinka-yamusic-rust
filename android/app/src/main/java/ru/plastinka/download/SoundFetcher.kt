package ru.plastinka.download

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import java.io.IOException
import java.io.OutputStream

/*
 * Загрузка звука одного трека: ссылка, повторы и докачка. Общая для «Сохранить файлом»
 * ([DownloadRunner]) и офлайн-копий (`ru.plastinka.offline`): пишет в [Sink] байты как пришли.
 */

/** Чем кончилась загрузка звука. */
sealed interface Fetched {
    data class Ok(val codec: String?, val kbps: Int = 0) : Fetched
    data class Stop(val outcome: DownloadOutcome) : Fetched
}

/** Итог одного запроса звука. */
private sealed interface Step {
    data object Done : Step
    data class Retry(val text: String) : Step
    data class Fatal(val outcome: DownloadOutcome) : Step
}

/** Файл-приёмник источника: открытый поток и сколько байт уже записано. */
class Sink(var file: FolderFile, var out: OutputStream, val recreate: () -> FolderFile) {
    var written = 0L

    /** Очистить источник и качать сначала: открыть на усечение, не вышло — удалить и создать заново. */
    fun restart() {
        try {
            out.close()
        } catch (_: IOException) {
            // Поток уже сломан: файл всё равно очищается.
        }
        out = try {
            file.openWrite(WriteMode.Truncate)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            try {
                file.delete()
            } catch (_: Exception) {
                // Старый файл останется в списке на удаление.
            }
            file = recreate()
            file.openWrite(WriteMode.Truncate)
        }
        written = 0
    }
}

/** Один источник звука: ссылка решается заново на каждый повтор. */
class SoundFetcher(
    private val net: DownloadNet,
    private val backoffMs: List<Long> = listOf(1000L, 2000L, 4000L),
    private val maxBytes: Long = MAX_DOWNLOAD_BYTES,
    private val log: (String) -> Unit = {},
) {
    /** Скачивает звук [source] в [sink]; приёмник в конце закрывается. [id] — только для журнала. */
    suspend fun fetch(id: String, source: SoundSource, sink: Sink): Fetched {
        var codec: String? = null
        var kbps = 0
        var last = DownloadTexts.NO_NETWORK
        try {
            for (attempt in 0..backoffMs.size) {
                val pause = backoffMs.getOrNull(attempt - 1) ?: 0L
                // Каждый повтор — отмена возможна и при нулевой паузе.
                if (pause > 0) delay(pause) else currentCoroutineContext().ensureActive()
                val url = when (val link = net.soundLink(source)) {
                    is LinkResult.Url -> {
                        codec = link.codec
                        kbps = link.kbps
                        link.url
                    }
                    LinkResult.Unavailable -> return Fetched.Stop(DownloadOutcome.Skipped)
                    LinkResult.Unauthorized -> return Fetched.Stop(DownloadOutcome.Unauthorized)
                    is LinkResult.Error -> {
                        if (!link.network) return Fetched.Stop(DownloadOutcome.Failed(DownloadTexts.NO_LINK))
                        last = DownloadTexts.NO_NETWORK
                        continue
                    }
                }
                when (val step = transfer(url, sink)) {
                    Step.Done -> {
                        return Fetched.Ok(codec, kbps)
                    }
                    is Step.Retry -> {
                        log("трек $id: повтор, ${step.text}")
                        last = step.text
                    }
                    is Step.Fatal -> return Fetched.Stop(step.outcome)
                }
            }
        } finally {
            try {
                sink.out.close()
            } catch (_: IOException) {
                // Закрытие после ошибки: файл удаляется (или итог уже решён).
            }
        }
        return Fetched.Stop(DownloadOutcome.Failed(DownloadTexts.retries(backoffMs.size, last)))
    }

    /** Один запрос: докачивает источник с места [Sink.written]. */
    private suspend fun transfer(url: String, sink: Sink): Step {
        val reply = try {
            net.open(url, sink.written)
        } catch (e: IOException) {
            return Step.Retry(DownloadTexts.NO_NETWORK)
        }
        reply.use {
            val status = reply.status
            when {
                // Сервер отдал файл целиком: прежние байты не нужны.
                status == 200 -> if (sink.written > 0) sink.restart()
                status == 206 -> {
                    val start = rangeStart(reply.contentRange)
                    if (start != sink.written) {
                        sink.restart()
                        return Step.Retry(DownloadTexts.WRONG_PLACE)
                    }
                }
                status >= 500 || status in RETRY_STATUSES -> return Step.Retry(DownloadTexts.storage(status))
                else -> return Step.Fatal(DownloadOutcome.Failed(DownloadTexts.unexpected(status)))
            }
            val kind = reply.contentType.orEmpty().lowercase()
            if (kind.startsWith("text/") || kind.contains("json") || kind.contains("xml")) {
                return Step.Fatal(DownloadOutcome.Failed(FormatTexts.NOT_AUDIO))
            }
            val expected = if (reply.contentLength >= 0) sink.written + reply.contentLength else -1L
            val buffer = ByteArray(CHUNK)
            while (true) {
                currentCoroutineContext().ensureActive()
                val count = try {
                    reply.body.read(buffer)
                } catch (e: IOException) {
                    return Step.Retry(DownloadTexts.NO_NETWORK)
                }
                if (count < 0) break
                if (sink.written + count > maxBytes) return Step.Fatal(DownloadOutcome.Failed(DownloadTexts.TOO_BIG))
                // Ошибка записи — сбой папки, а не сети: наружу, без повтора.
                sink.out.write(buffer, 0, count)
                sink.written += count
            }
            sink.out.flush()
            return when {
                expected >= 0 && sink.written < expected -> Step.Retry(DownloadTexts.INTERRUPTED)
                sink.written == 0L -> Step.Retry(DownloadTexts.EMPTY)
                else -> Step.Done
            }
        }
    }

    companion object {
        private val RETRY_STATUSES = setOf(401, 403, 404, 410, 429)
        private const val CHUNK = 64 * 1024

        /** Начало диапазона из `bytes 100-199/1000`. */
        internal fun rangeStart(value: String?): Long? {
            val rest = value?.trim()?.removePrefix("bytes ")?.takeIf { value.trim().startsWith("bytes ") } ?: return null
            val range = rest.substringBefore('/', "")
            return range.substringBefore('-', "").trim().toLongOrNull()
        }
    }
}
