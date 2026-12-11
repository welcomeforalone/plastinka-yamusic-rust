package ru.plastinka.playback

import androidx.media3.common.C
import androidx.media3.datasource.DataSourceException
import androidx.media3.datasource.HttpDataSource
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import ru.plastinka.Diagnostics

/**
 * Поток трека не получить по причине самого трека (недоступен, зашифрован, чужой хост,
 * нет ссылки, проблема файла замены). Повторять бесполезно: сервис покажет причину и
 * включит следующий трек. [reason] — по-русски, без адресов и токенов. [replacementFile] —
 * причина в своём файле замены FckCensor (удалён, доступ потерян).
 */
class TrackUnavailableException(
    val reason: String,
    val replacementFile: Boolean = false,
    /** Недоступный трек, копии которого в другом релизе нет: пропускается молча, как на десктопе. */
    val noCopy: Boolean = false,
) : java.io.IOException(reason)

/** Яндекс отказал в доступе (токен не принят): нужен повторный вход, повторять нечего. */
class StreamAuthException : java.io.IOException("вход устарел")

/** Результат решения адреса трека: ссылка либо ошибка с причиной (её увидит плеер). */
sealed interface ResolvedSound {
    data class Url(val url: String) : ResolvedSound
    data class Failed(val error: java.io.IOException) : ResolvedSound
}

/**
 * События, которые сервис воспроизведения отправляет приложению. Сейчас одно: токен не
 * принят, нужен повторный вход. Без подписчиков событие теряется (оно повторится с
 * ближайшей ошибкой).
 */
object AuthEvents {
    private val _relogin = MutableSharedFlow<Unit>(extraBufferCapacity = 1, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    val relogin: SharedFlow<Unit> = _relogin

    fun needRelogin() {
        _relogin.tryEmit(Unit)
    }
}

/**
 * Повторы загрузки без предела числа попыток (как бесконечная загрузка в официальном клиенте):
 * паузы 1, 2, 4, 8 с, дальше всегда 8 с. Плеер при этом остаётся в буферизации (на кнопке Play
 * спиннер) и сам продолжает, когда сеть вернётся. Повторы идут для 5xx, 408, 429, прочих HTTP-кодов
 * и любых сбоев ввода-вывода (нет сети, обрыв). Без повторов остаются ошибки самого трека и
 * авторизации, а также ошибки разбора и «файл не найден» (решение базовой политики). Протухшая
 * ссылка (HTTP 401/403/404/410) и ответ 416 (смещение не подошло к файлу) повторяются не больше
 * [MAX_RELINKS] раз подряд: [PlastinkaDataSource] при таком ответе сбрасывает закрепление ссылки,
 * и следующее открытие решает её заново. Дальше ошибка уходит плееру ([PlaybackService] тихо
 * откроет трек заново с той же секунды, а после трёх таких попыток пропустит трек).
 * [log] получает короткую строку для журнала: без адресов и текста исключений.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class PlayLoadErrorPolicy(
    private val log: (String) -> Unit = Diagnostics::event,
) : DefaultLoadErrorHandlingPolicy() {

    // Иначе Loader.maybeThrowError отдаст ошибку плееру после N сбоев, хотя повторы идут.
    override fun getMinimumLoadableRetryCount(dataType: Int): Int = Int.MAX_VALUE

    override fun getRetryDelayMsFor(loadErrorInfo: LoadErrorHandlingPolicy.LoadErrorInfo): Long {
        val error = loadErrorInfo.exception
        val count = loadErrorInfo.errorCount
        val httpCode = httpCodeOf(error)
        logFailure(error, httpCode, count)
        // Решение базовой политики: «без повторов» для разбора, ненайденного файла и чтения за концом.
        val baseStops = super.getRetryDelayMsFor(loadErrorInfo) == C.TIME_UNSET
        return retryDelayMs(error, httpCode, count, baseStops)
    }

    /** В журнал — первый сбой и каждый десятый (кольцо на 150 строк): код HTTP или тип исключения. */
    private fun logFailure(error: java.io.IOException, httpCode: Int?, count: Int) {
        if (!shouldLog(count)) return
        val what = if (httpCode != null) "HTTP $httpCode" else error.javaClass.simpleName
        log("загрузка звука: сбой $count, $what")
    }

    companion object {
        /** Писать ли сбой номер [count] в журнал: первый и каждый десятый. */
        fun shouldLog(count: Int): Boolean = count == 1 || count % LOG_EVERY == 0

        /** Код HTTP, если он есть в цепочке причин ошибки загрузки. */
        fun httpCodeOf(error: Throwable): Int? =
            generateSequence(error) { it.cause }.take(10)
                .filterIsInstance<HttpDataSource.InvalidResponseCodeException>().firstOrNull()?.responseCode

        /**
         * Пауза перед повтором, мс, либо [C.TIME_UNSET] — не повторять. [baseStops] — базовая
         * политика Media3 решила «без повторов» (разбор, файл не найден, чтение за концом).
         */
        fun retryDelayMs(error: java.io.IOException, httpCode: Int?, count: Int, baseStops: Boolean): Long = when {
            error is TrackUnavailableException || error is StreamAuthException -> C.TIME_UNSET
            httpCode != null ->
                when {
                    DataSourceException.isCausedByPositionOutOfRange(error) || httpCode == HTTP_RANGE_NOT_SATISFIABLE ->
                        if (count > MAX_RELINKS) C.TIME_UNSET else backoff(count)
                    httpCode in STALE_LINK_CODES && count > MAX_RELINKS -> C.TIME_UNSET
                    else -> backoff(count)
                }
            baseStops -> C.TIME_UNSET
            else -> backoff(count)
        }

        private fun backoff(errorCount: Int): Long =
            BACKOFF_MS.getOrElse(errorCount - 1) { BACKOFF_MS.last() }

        /** Сколько раз подряд повторять при протухшей ссылке или ответе 416. */
        const val MAX_RELINKS = 3

        /** Паузы перед повтором, мс; последняя повторяется бесконечно. */
        val BACKOFF_MS = longArrayOf(1_000, 2_000, 4_000, 8_000)

        /** Ответы хранилища, по которым ссылка считается протухшей. */
        val STALE_LINK_CODES = setOf(401, 403, 404, 410)

        /** HTTP 416: запрошенное смещение не подходит к файлу. */
        const val HTTP_RANGE_NOT_SATISFIABLE = 416

        private const val LOG_EVERY = 10
    }
}
