package ru.plastinka.download

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Порт тестов `name.rs` десктопа. */
class DownloadNameTest {
    @Test
    fun joinsArtistAndTitle() {
        assertEquals("Король и Шут — Дурак и молния", DownloadName.fileStem("Король и Шут", "Дурак и молния"))
        assertEquals("A — B.mp3", DownloadName.fileName("A — B", "mp3"))
    }

    @Test
    fun replacesForbiddenCharacters() {
        assertEquals("AC_DC — Who Made Who_", DownloadName.fileStem("AC/DC", "Who Made Who?"))
        assertEquals("A — a_b_c_d_e_f_g_h_i_j", DownloadName.fileStem("A", "a<b>c:d\"e/f\\g|h?i*j"))
        // Управляющие знаки и лишние пробелы.
        assertEquals("A__ — B C", DownloadName.fileStem("A\u0000\n", "  B   C "))
    }

    @Test
    fun nonBreakingSpacesAreMergedLikeSpaces() {
        assertEquals("A B — C D", DownloadName.fileStem("A  B", "C　D"))
    }

    @Test
    fun trimsTrailingDotsAndSpaces() {
        assertEquals("A — B", DownloadName.fileStem("A", "B..."))
        assertEquals("A — B", DownloadName.fileStem("A", "B . "))
    }

    @Test
    fun longNamesAreCutOnCharBoundary() {
        val stem = DownloadName.fileStem("Исполнитель", "ж".repeat(500))
        assertTrue(stem.codePointCount(0, stem.length) <= DownloadName.MAX_CHARS)
        assertTrue(stem.toByteArray(Charsets.UTF_8).size <= DownloadName.MAX_BYTES)
        assertTrue(stem.startsWith("Исполнитель — ж"))
        // Лишь латиница: упирается в предел символов, а не байтов.
        val ascii = DownloadName.fileStem("A", "x".repeat(500))
        assertEquals(DownloadName.MAX_CHARS, ascii.length)
    }

    @Test
    fun cutNeverSplitsSurrogatePair() {
        // Эмодзи занимает 4 байта и две единицы UTF-16: разрыв дал бы одинокий суррогат.
        val stem = DownloadName.fileStem("A", "🎵".repeat(100))
        assertTrue(stem.toByteArray(Charsets.UTF_8).size <= DownloadName.MAX_BYTES)
        assertEquals(stem, String(stem.toByteArray(Charsets.UTF_8), Charsets.UTF_8))
    }

    @Test
    fun emptyInputStillGivesAName() {
        val stem = DownloadName.fileStem("", "")
        assertTrue(stem.isNotEmpty())
        assertFalse(stem.endsWith(" "))
    }
}
