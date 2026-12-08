package ru.plastinka.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ShuffleOrdersTest {
    @Test
    fun startIsFirstAndOrderIsPermutation() {
        for (seed in 0L..20L) {
            val order = shuffleOrderWithFirst(10, 6, seed)
            assertEquals(10, order.size)
            assertEquals(6, order[0])
            assertEquals((0 until 10).toList(), order.sorted())
        }
    }

    @Test
    fun restIsActuallyShuffled() {
        val orders = (0L..10L).map { shuffleOrderWithFirst(8, 0, it).toList() }.toSet()
        assertTrue(orders.size > 1)
    }

    @Test
    fun emptyAndSingle() {
        assertEquals(0, shuffleOrderWithFirst(0, 0, 1).size)
        assertEquals(listOf(0), shuffleOrderWithFirst(1, 0, 1).toList())
    }

    @Test
    fun indexOutOfListGivesPlainPermutation() {
        val order = shuffleOrderWithFirst(5, 9, 3)
        assertEquals((0 until 5).toList(), order.sorted())
        assertEquals(5, order.size)
    }
}
