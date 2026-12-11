package ru.plastinka.playback

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class StreamLinksTest {
    private fun url(text: String) = ResolvedSound.Url(text)

    @Test
    fun putAndGet() {
        val links = StreamLinks()
        assertNull(links.get("1"))
        links.put("1", url("a"))
        assertEquals(url("a"), links.get("1"))
        // Повторное закрепление заменяет ссылку.
        links.put("1", url("b"))
        assertEquals(url("b"), links.get("1"))
    }

    @Test
    fun dropOne() {
        val links = StreamLinks()
        links.put("1", url("a"))
        links.put("2", url("b"))
        links.drop("1")
        assertNull(links.get("1"))
        assertEquals(url("b"), links.get("2"))
        // Сброс незакреплённого трека безвреден.
        links.drop("nope")
        assertEquals(1, links.size)
    }

    @Test
    fun clearAll() {
        val links = StreamLinks()
        links.put("1", url("a"))
        links.put("2", url("b"))
        links.clear()
        assertEquals(0, links.size)
    }

    @Test
    fun retainOnlyGivenIds() {
        val links = StreamLinks()
        links.put("1", url("a"))
        links.put("2", url("b"))
        links.put("3", url("c"))
        links.retainOnly(setOf("2", "3", "9"))
        assertNull(links.get("1"))
        assertEquals(url("b"), links.get("2"))
        assertEquals(url("c"), links.get("3"))
        links.retainOnly(emptySet())
        assertEquals(0, links.size)
    }
}
