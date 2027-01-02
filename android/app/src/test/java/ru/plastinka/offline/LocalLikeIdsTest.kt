package ru.plastinka.offline

import org.junit.Assert.assertEquals
import org.junit.Test
import ru.plastinka.data.FckSound
import ru.plastinka.data.LocalLikes

class LocalLikeIdsTest {
    private val own = "600000000000001"

    private fun index(vararg entries: OfflineEntry) = OfflineIndex(entries = entries.associateBy { it.id })

    private fun entry(id: String, rank: Int) =
        OfflineEntry(id = id, reasons = setOf(Reason.Like), size = 1, likeRank = rank)

    @Test
    fun localLikesAreNotTakenForRemovedOnes() {
        val local = LocalLikes().set(1, own, true, listOf("a"))
        assertEquals(listOf(own, "a"), likeIdsWithLocal(listOf("a"), 1, local, index()))
        // Чужой аккаунт чужих сердец не видит.
        assertEquals(listOf("a"), likeIdsWithLocal(listOf("a"), 2, local, index()))
    }

    @Test
    fun unreadFileKeepsWhatIsAlreadyStored() {
        assertEquals(listOf("a", own, "b"), likeIdsWithLocal(listOf("a", "b"), 1, null, index(entry(own, 1))))
        // Сервис номеров списка не присылает: из его списка они не берутся.
        assertEquals(listOf("a"), likeIdsWithLocal(listOf("a", own), 1, null, index()))
    }

    @Test
    fun copyIsTheOnlySoundWithoutTheList() {
        assertEquals(CopyUse.Use, copyUse("direct", FckSound.Yandex(own), own, false))
    }
}
