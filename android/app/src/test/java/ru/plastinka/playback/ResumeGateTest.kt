package ru.plastinka.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ResumeGateTest {
    @Test
    fun receiverStartsOnlyWithSnapshotTokenAndNoKnownRefusal() {
        assertTrue(shouldStartResume(hasSnapshot = true, hasToken = true, plusKnown = true))
        // Подписку ещё не проверяли: службу поднимаем, проверит она (по сети).
        assertTrue(shouldStartResume(hasSnapshot = true, hasToken = true, plusKnown = null))
        assertFalse(shouldStartResume(hasSnapshot = false, hasToken = true, plusKnown = true))
        assertFalse(shouldStartResume(hasSnapshot = true, hasToken = false, plusKnown = true))
        assertFalse(shouldStartResume(hasSnapshot = true, hasToken = true, plusKnown = false))
    }

    @Test
    fun playOnlyAfterSuccessfulPlusCheck() {
        assertEquals(ResumeDecision.Play(7), resumeDecision(true, true, PlusCheck.Plus(7)))
    }

    @Test
    fun networkCheckSkippedOnlyForWindowWithConfirmedAccount() {
        assertEquals(PlusCheck.Plus(5), trustedPlusCheck(fromWindow = true, uid = 5))
        // Окно, но подписка ещё не подтверждена: проверка по сети.
        assertEquals(null, trustedPlusCheck(fromWindow = true, uid = null))
        // Наушники: всегда по сети, даже если uid остался в памяти процесса.
        assertEquals(null, trustedPlusCheck(fromWindow = false, uid = 5))
        assertEquals(null, trustedPlusCheck(fromWindow = false, uid = null))
    }

    @Test
    fun restoreOnOpenOnlyWhenNothingIsThere() {
        assertTrue(shouldRestoreOnOpen(playerItems = 0, queueEmpty = true, isSlave = false))
        assertFalse(shouldRestoreOnOpen(playerItems = 3, queueEmpty = true, isSlave = false))
        assertFalse(shouldRestoreOnOpen(playerItems = 0, queueEmpty = false, isSlave = false))
        assertFalse(shouldRestoreOnOpen(playerItems = 0, queueEmpty = true, isSlave = true))
    }

    @Test
    fun withoutNetworkOnlyStoredCopiesPlay() {
        assertEquals(
            ResumeDecision.Play(7, offline = true),
            resumeDecision(true, true, PlusCheck.Offline(7, 1, hasCopies = true)),
        )
        assertTrue(resumeDecision(true, true, PlusCheck.Offline(7, 1, hasCopies = false)) is ResumeDecision.Refuse)
        assertTrue(resumeDecision(true, true, PlusCheck.ServerError) is ResumeDecision.Refuse)
        assertTrue(resumeDecision(true, false, PlusCheck.Offline(7, 1, hasCopies = true)) is ResumeDecision.Refuse)
        assertEquals(2, offlineStart(listOf("a", "b", "c"), 1, setOf("a", "c")))
        assertEquals(0, offlineStart(listOf("a", "b"), 1, setOf("a")))
        assertEquals(null, offlineStart(listOf("a"), 0, emptySet()))
        assertEquals(null, offlineStart(emptyList(), -1, setOf("a")))
    }

    @Test
    fun everyOtherOutcomeRefusesWithRussianMessage() {
        fun refuse(d: ResumeDecision) = (d as ResumeDecision.Refuse).message
        assertEquals("Нужна подписка Плюс", refuse(resumeDecision(true, true, PlusCheck.NoPlus)))
        assertEquals(
            "Нет сети: не удалось проверить подписку",
            refuse(resumeDecision(true, true, PlusCheck.Network)),
        )
        assertTrue(refuse(resumeDecision(true, true, PlusCheck.Unauthorized)).contains("войдите"))
        assertTrue(refuse(resumeDecision(true, true, PlusCheck.Skipped)).isNotEmpty())
        assertTrue(resumeDecision(false, true, PlusCheck.Plus(1)) is ResumeDecision.Refuse)
        assertTrue(resumeDecision(true, false, PlusCheck.Plus(1)) is ResumeDecision.Refuse)
    }
}
