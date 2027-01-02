package ru.plastinka.offline

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import ru.plastinka.data.FckSound
import ru.plastinka.data.Track

class OfflineRulesTest {
    private fun entry(id: String, vararg reasons: Reason, size: Long = 10, rank: Int = 0, played: Long = 0) =
        OfflineEntry(id, reasons.toSet(), size, likeRank = rank, playedAt = played)

    private fun index(vararg entries: OfflineEntry) = OfflineIndex(entries.associateBy { it.id })

    private fun track(id: String) = Track(id, "Песня $id", emptyList(), null, null, 1000, true, null)

    private val settings = OfflineSettings(likes = true, likesLimit = 2, played = true, playedLimit = 1)

    @Test
    fun evictsPlayedFirstThenOldestLikes() {
        val entries = listOf(
            entry("manual", Reason.Manual),
            entry("newLike", Reason.Like, rank = 0),
            entry("oldLike", Reason.Like, rank = 7),
            entry("recent", Reason.Played, played = 200),
            entry("stale", Reason.Played, played = 100),
        )
        val manual = priorityOf(setOf(Reason.Manual), 0, 0)
        assertEquals(Eviction(true, listOf("stale", "recent", "oldLike")), planEviction(entries, 50, 30, manual, null))
    }

    @Test
    fun lessImportantIncomingRemovesNothing() {
        val entries = listOf(entry("a", Reason.Like, rank = 0), entry("b", Reason.Like, rank = 1))
        val played = priorityOf(setOf(Reason.Played), Int.MAX_VALUE, 100)
        assertEquals(Eviction(false, emptyList()), planEviction(entries, 20, 10, played, null))
    }

    @Test
    fun manualAndPlayingAreNeverEvicted() {
        val entries = listOf(entry("manual", Reason.Manual), entry("playing", Reason.Played))
        val manual = priorityOf(setOf(Reason.Manual), 0, 0)
        assertFalse(planEviction(entries, 20, 10, manual, "playing").fits)
        // Уменьшили предел: ручное и играющее всё равно остаются.
        assertEquals(emptyList<String>(), planEviction(entries, 5, 0, null, "playing").remove)
    }

    @Test
    fun likesLimitUnlikeAndLastReason() {
        val start = index(
            entry("1", Reason.Like),
            entry("2", Reason.Like),
            entry("3", Reason.Like),
            entry("4", Reason.Like, Reason.Manual),
            entry("gone", Reason.Like),
        )
        val next = reconcile(start, listOf("1", "2", "3", "4"), settings, null)
        assertEquals(setOf("3", "gone"), next.removed.toSet())
        assertEquals(setOf(Reason.Manual), next.index.entries["4"]?.reasons)
    }

    @Test
    fun switchedOffLikesKeepCopiesAndUnknownLikesChangeNothing() {
        val start = index(entry("1", Reason.Like), entry("2", Reason.Like))
        val off = reconcile(start, listOf("1"), OfflineSettings(likes = false), null)
        assertEquals(listOf("2"), off.removed)
        assertTrue(reconcile(start, null, settings, null).removed.isEmpty())
    }

    @Test
    fun onlyRecentPlayedStayAndPlayingSurvives() {
        val start = index(entry("old", Reason.Played, played = 1), entry("new", Reason.Played, played = 2))
        assertEquals(listOf("old"), reconcile(start, null, settings, null).removed)
        assertTrue(reconcile(start, null, settings, "old").removed.isEmpty())
    }

    @Test
    fun candidatesOrderManualThenLikesThenPlayed() {
        val index = OfflineIndex(
            entries = mapOf("1" to entry("1", Reason.Like)),
            wanted = mapOf(
                "p" to Wanted("p", setOf(Reason.Played), null, 5),
                "m" to Wanted("m", setOf(Reason.Manual), null),
            ),
            excluded = setOf("3"),
        )
        val likes = listOf(track("1"), track("2"), track("3"), track("4"))
        val all = OfflineSettings(likes = true, likesLimit = 0, played = true)
        assertEquals(listOf("m", "2", "4", "p"), candidates(index, likes, all, emptySet()).map { it.id })
        assertEquals(listOf("m", "2"), candidates(index, likes, settings, setOf("p")).map { it.id })
        assertEquals("1", candidates(index, likes, all, emptySet(), refresh = setOf("1")).first().id)
        assertEquals(listOf("m"), candidates(index, null, OfflineSettings(), emptySet()).map { it.id })
    }

    @Test
    fun copyUseFollowsReplacements() {
        assertEquals(CopyUse.Use, copyUse("yandex:1", null, "1", true))
        assertEquals(CopyUse.Never, copyUse("yandex:1", FckSound.File(""), "1", true))
        assertEquals(CopyUse.Stale, copyUse("yandex:1", FckSound.Yandex("2"), "1", true))
        assertEquals(CopyUse.Stale, copyUse("yandex:1", FckSound.Direct("u"), "1", true))
        assertEquals(CopyUse.Use, copyUse("direct", FckSound.Direct("u"), "1", true))
        // Недоступный трек: в копии звук из другого релиза.
        assertEquals(CopyUse.Use, copyUse("yandex:9", FckSound.Yandex("1"), "1", false))
        assertEquals(CopyUse.Use, copyUse("", FckSound.Yandex("2"), "1", true))
    }

    @Test
    fun passNeedsSameAccountFreshRecordAndHonestClock() {
        val day = 24L * 60 * 60 * 1000
        val record = PassRecord(7, "n", 1_000 * day, 1_005 * day)
        assertTrue(passAllows(record, 7, 1_006 * day))
        assertTrue(passAllows(record, 7, 1_030 * day))
        assertFalse(passAllows(record, 7, 1_030 * day + 1))
        assertFalse(passAllows(record, 8, 1_006 * day))
        assertFalse(passAllows(record, null, 1_006 * day))
        assertFalse(passAllows(null, 7, 1_006 * day))
        // Часы переведены назад: раньше самого позднего виденного или самой проверки.
        assertFalse(passAllows(record, 7, 1_004 * day))
        assertFalse(passAllows(record.copy(seenAt = 0), 7, 999 * day))
    }

    @Test
    fun brokenPassRecordIsRefused() {
        val record = PassRecord(7, "Имя", 10, 20)
        assertEquals(record, PassJson.decode(PassJson.encode(record)))
        assertEquals(null, PassJson.decode("{\"uid\":7}"))
        assertEquals(null, PassJson.decode("мусор"))
    }
}
