package ru.plastinka.sync

import kotlin.test.Test
import kotlin.test.assertFalse
import kotlin.test.assertTrue

class SyncRunPolicyTest {
    private val peer = PeerInfo("id", "Имя", "windows")
    private val linked = LinkState.Linked(peer, Role.Responder)

    @Test
    fun runsWhileAnyConditionHolds() {
        assertTrue(SyncRunPolicy.shouldRun(true, false, LinkState.Idle))
        assertTrue(SyncRunPolicy.shouldRun(false, true, LinkState.Idle))
        assertTrue(SyncRunPolicy.shouldRun(false, false, linked))
        assertTrue(SyncRunPolicy.shouldRun(false, false, LinkState.Reconnecting("Имя")))
    }

    @Test
    fun stopsWhenNothingHolds() {
        assertFalse(SyncRunPolicy.shouldRun(false, false, LinkState.Idle))
        assertFalse(SyncRunPolicy.shouldRun(false, false, LinkState.Connecting("Имя")))
    }

    @Test
    fun locksOnlyWhileLinked() {
        assertTrue(SyncRunPolicy.wantWifiLock(linked))
        assertFalse(SyncRunPolicy.wantWifiLock(LinkState.Reconnecting("Имя")))
        assertTrue(SyncRunPolicy.wantWakeLock(false, false, linked))
        assertFalse(SyncRunPolicy.wantWakeLock(true, false, linked))
        assertFalse(SyncRunPolicy.wantWakeLock(false, true, linked))
        assertFalse(SyncRunPolicy.wantWakeLock(false, false, LinkState.Idle))
    }
}
