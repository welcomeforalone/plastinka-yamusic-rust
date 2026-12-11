package ru.plastinka.playback

import androidx.media3.common.C
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.playback.PlayLoadErrorPolicy.Companion.retryDelayMs

/**
 * Решения политики повторов без Android (адреса и LoadErrorInfo в JVM-тесте не собрать):
 * проверяется чистая функция [retryDelayMs], на которую опирается политика.
 */
@androidx.annotation.OptIn(androidx.media3.common.util.UnstableApi::class)
class PlayLoadErrorPolicyTest {
    private val io = java.io.IOException("нет связи с сервером")

    @Test
    fun retriesAreUnlimited() {
        assertEquals(Int.MAX_VALUE, PlayLoadErrorPolicy { }.getMinimumLoadableRetryCount(C.DATA_TYPE_MEDIA))
    }

    @Test
    fun backoffGrowsThenStaysAtEightSeconds() {
        assertEquals(1_000L, retryDelayMs(io, null, 1, false))
        assertEquals(2_000L, retryDelayMs(io, null, 2, false))
        assertEquals(4_000L, retryDelayMs(io, null, 3, false))
        assertEquals(8_000L, retryDelayMs(io, null, 4, false))
        assertEquals(8_000L, retryDelayMs(io, null, 20, false))
    }

    @Test
    fun serverErrorsAndNetworkNeverStop() {
        for (code in listOf(500, 503, 408, 429, 418)) {
            assertEquals(8_000L, retryDelayMs(io, code, 20, false))
        }
        assertEquals(8_000L, retryDelayMs(java.io.IOException("обрыв"), null, 20, false))
    }

    @Test
    fun staleLinkAndRangeErrorStopAfterRelinks() {
        for (code in listOf(401, 403, 404, 410, 416)) {
            assertTrue(retryDelayMs(io, code, PlayLoadErrorPolicy.MAX_RELINKS, false) != C.TIME_UNSET)
            assertEquals(C.TIME_UNSET, retryDelayMs(io, code, PlayLoadErrorPolicy.MAX_RELINKS + 1, false))
        }
    }

    @Test
    fun trackAndAuthErrorsAreNotRetried() {
        assertEquals(C.TIME_UNSET, retryDelayMs(TrackUnavailableException("недоступен"), null, 1, false))
        assertEquals(C.TIME_UNSET, retryDelayMs(StreamAuthException(), null, 1, false))
    }

    @Test
    fun baseDecisionToStopIsKept() {
        assertEquals(C.TIME_UNSET, retryDelayMs(io, null, 1, true))
    }

    @Test
    fun logsFirstAndEveryTenthFailureOnly() {
        val logged = (1..25).filter { PlayLoadErrorPolicy.shouldLog(it) }
        assertEquals(listOf(1, 10, 20), logged)
    }
}
