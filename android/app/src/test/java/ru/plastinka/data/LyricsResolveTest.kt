package ru.plastinka.data

import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** Таблица порядка источников (`docs/api/android-lyrics.md`, 2.2) и кэш. */
class LyricsResolveTest {
    /** Фальшивый источник: один заранее заданный ответ и счётчик вызовов. */
    private class Fake(val result: LyricsResult?, val error: LyricsException? = null) {
        var calls = 0

        suspend fun call(): LyricsResult {
            calls++
            return result ?: throw error ?: LyricsException("?")
        }
    }

    private fun found(source: LyricsSource, synced: Boolean) = LyricsResult.Found(
        Lyrics(source, if (synced) listOf(LyricLine(0, "a")) else null, if (synced) null else "a"),
    )

    private val ys = Fake(found(LyricsSource.Yandex, true))
    private val yp = Fake(found(LyricsSource.Yandex, false))
    private val ym = Fake(LyricsResult.Missing)
    private val ye = Fake(null, LyricsException("ошибка Яндекса"))
    private val yu = Fake(null, LyricsException(LYRICS_RELOGIN, relogin = true))
    private val ls = Fake(found(LyricsSource.LrcLib, true))
    private val lp = Fake(found(LyricsSource.LrcLib, false))
    private val li = Fake(LyricsResult.Instrumental)
    private val lm = Fake(LyricsResult.Missing)
    private val le = Fake(null, LyricsException("ошибка LRCLib"))
    private val gf = Fake(found(LyricsSource.Genius, false))
    private val gi = Fake(LyricsResult.Instrumental)
    private val gm = Fake(LyricsResult.Missing)
    private val ge = Fake(null, LyricsException("ошибка Genius"))

    private fun fresh(f: Fake) = Fake(f.result, f.error)

    /** Прогон одного случая; `null` у [l] и [g] — источник выключен. */
    private fun check(y: Fake, l: Fake?, g: Fake?, expect: Any, calls: String, hint: LyricsHint? = null) {
        val yy = fresh(y)
        val ll = l?.let(::fresh)
        val gg = g?.let(::fresh)
        val unused = Fake(LyricsResult.Missing)
        val run = runBlocking {
            resolveRun(hint, ll != null, gg != null, yy::call, (ll ?: unused)::call, (gg ?: unused)::call)
        }
        val label = "y=${y.tag()} l=${l?.tag()} g=${g?.tag()}"
        when (expect) {
            is LyricsResult -> {
                assertEquals(label, expect, run.result)
                assertNull(label, run.error)
            }
            is LyricsException -> {
                assertNull(label, run.result)
                assertEquals(label, expect.message, run.error?.message)
                assertEquals(label, expect.relogin, run.error?.relogin)
            }
        }
        val actual = (if (yy.calls > 0) "Y" else "") + (if ((ll?.calls ?: 0) > 0) "L" else "") +
            (if ((gg?.calls ?: 0) > 0) "G" else "")
        assertEquals(label, calls, actual)
        // Каждый источник — не больше одного раза.
        assertTrue(label, yy.calls <= 1 && (ll?.calls ?: 0) <= 1 && (gg?.calls ?: 0) <= 1)
    }

    private fun Fake.tag(): String = (result ?: error?.message).toString().take(40)

    private val anyG = listOf<Fake?>(null, gf, gi, gm, ge)
    private val anyL = listOf<Fake?>(null, ls, lp, li, lm, le)

    /** Итог-«ответ» источника: сам результат или его ошибка. */
    private fun Fake.out(): Any = result ?: error!!

    @Test
    fun yandexSyncedIsFinal() {
        for (l in anyL) for (g in anyG) check(ys, l, g, ys.out(), "Y")
    }

    @Test
    fun yandexPlainWaitsForSyncedLrclib() {
        for (g in anyG) check(yp, ls, g, ls.out(), "YL")
        for (l in listOf(lp, li, lm, le)) for (g in anyG) check(yp, l, g, yp.out(), "YL")
        for (g in anyG) check(yp, null, g, yp.out(), "Y")
    }

    @Test
    fun yandexMissing() {
        for (l in listOf(ls, lp)) for (g in anyG) check(ym, l, g, l.out(), "YL")
        for (g in anyG) check(ym, li, g, LyricsResult.Instrumental, "YL")
        check(ym, lm, null, LyricsResult.Missing, "YL")
        for (g in listOf(gf, gi)) check(ym, lm, g, g.out(), "YLG")
        check(ym, lm, gm, LyricsResult.Missing, "YLG")
        check(ym, lm, ge, ge.out(), "YLG")
        check(ym, le, null, le.out(), "YL")
        for (g in listOf(gf, gi)) check(ym, le, g, g.out(), "YLG")
        check(ym, le, gm, le.out(), "YLG")
        check(ym, le, ge, le.out(), "YLG")
        check(ym, null, null, LyricsResult.Missing, "Y")
        for (g in listOf(gf, gi)) check(ym, null, g, g.out(), "YG")
        check(ym, null, gm, LyricsResult.Missing, "YG")
        check(ym, null, ge, ge.out(), "YG")
    }

    @Test
    fun yandexError() {
        for (l in listOf(ls, lp)) for (g in anyG) check(ye, l, g, l.out(), "YL")
        for (g in anyG) check(ye, li, g, LyricsResult.Instrumental, "YL")
        check(ye, lm, null, ye.out(), "YL")
        for (g in listOf(gf, gi)) check(ye, lm, g, g.out(), "YLG")
        for (g in listOf(gm, ge)) check(ye, lm, g, ye.out(), "YLG")
        check(ye, le, null, ye.out(), "YL")
        for (g in listOf(gf, gi)) check(ye, le, g, g.out(), "YLG")
        for (g in listOf(gm, ge)) check(ye, le, g, ye.out(), "YLG")
        check(ye, null, null, ye.out(), "Y")
        for (g in listOf(gf, gi)) check(ye, null, g, g.out(), "YG")
        for (g in listOf(gm, ge)) check(ye, null, g, ye.out(), "YG")
    }

    @Test
    fun unauthorizedNeverAsksGenius() {
        for (l in listOf(ls, lp)) for (g in anyG) check(yu, l, g, l.out(), "YL")
        for (g in anyG) check(yu, li, g, LyricsResult.Instrumental, "YL")
        for (l in listOf(lm, le)) for (g in anyG) check(yu, l, g, yu.out(), "YL")
        for (g in anyG) check(yu, null, g, yu.out(), "Y")
    }

    @Test
    fun emptyHintSkipsYandex() {
        val none = LyricsHint(synced = false, text = false)
        // Как у «Яндекс: нет текста», но Яндекс не вызывается.
        check(ye, ls, null, ls.out(), "L", none)
        check(ye, li, gf, LyricsResult.Instrumental, "L", none)
        check(ye, lm, null, LyricsResult.Missing, "L", none)
        check(ye, lm, gf, gf.out(), "LG", none)
        check(ye, le, gm, le.out(), "LG", none)
        check(ye, null, null, LyricsResult.Missing, "", none)
        check(ye, null, ge, ge.out(), "G", none)
        // Подсказка с форматом (хоть какой) Яндекс не отключает.
        check(ys, null, null, ys.out(), "Y", LyricsHint(synced = true, text = false))
    }

    @Test
    fun cleanFlagOnlyWithoutErrors() {
        fun clean(y: Fake, l: Fake?, g: Fake?, hint: LyricsHint? = null): Boolean = runBlocking {
            val unused = Fake(LyricsResult.Missing)
            resolveRun(hint, l != null, g != null, fresh(y)::call, (l?.let(::fresh) ?: unused)::call, (g?.let(::fresh) ?: unused)::call).clean
        }
        assertTrue(clean(ys, null, null))
        assertTrue(clean(ym, lm, gm))
        assertTrue(clean(yp, lp, null))
        // Ошибка Яндекса, пусть и забытая итогом, делает итог некэшируемым.
        assertFalse(clean(ye, ls, null))
        assertFalse(clean(yp, le, null))
        assertFalse(clean(ym, lm, ge))
        // Genius нашёл текст, но ошибка Яндекса была: итог некэшируемый.
        assertFalse(clean(ye, lm, gf))
        // Подсказка «нет текста»: Яндекс не вызван, ошибки нет.
        assertTrue(clean(ye, null, null, LyricsHint(false, false)))
    }

    @Test
    fun cacheKeyHasBothSwitches() {
        val keys = setOf(
            lyricsCacheKey(true, true, "1"),
            lyricsCacheKey(true, false, "1"),
            lyricsCacheKey(false, true, "1"),
            lyricsCacheKey(false, false, "1"),
        )
        assertEquals(4, keys.size)
        assertEquals("LG:7", lyricsCacheKey(true, true, "7"))
        assertEquals("--:7", lyricsCacheKey(false, false, "7"))
        assertNotEquals(lyricsCacheKey(true, false, "7"), lyricsCacheKey(true, false, "8"))
    }

    private fun resolution(result: LyricsResult?, error: LyricsException? = null, clean: Boolean = true) =
        Resolution(result, error, clean)

    @Test
    fun cacheRepeatsWithoutSources() = runBlocking {
        val cache = LyricsCache(30)
        var runs = 0
        val first = cache.load("k") { runs++; resolution(LyricsResult.Missing) }
        val second = cache.load("k") { runs++; resolution(LyricsResult.Instrumental) }
        assertEquals(1, runs)
        assertSame(first, second)
        assertEquals(LyricsResult.Missing, cache.get("k"))
    }

    @Test
    fun errorsAndUncleanResultsAreNotCached() = runBlocking {
        val cache = LyricsCache(30)
        var runs = 0
        val error = LyricsException("сбой")
        repeat(2) {
            try {
                cache.load("e") { runs++; resolution(null, error, clean = false) }
            } catch (e: LyricsException) {
                assertSame(error, e)
            }
        }
        assertEquals(2, runs)
        assertNull(cache.get("e"))
        // Итог найден, но в прогоне была ошибка: отдаём, но не кэшируем.
        val plain = found(LyricsSource.Yandex, false)
        repeat(2) { assertEquals(plain, cache.load("u") { runs++; resolution(plain, clean = false) }) }
        assertEquals(4, runs)
        assertNull(cache.get("u"))
    }

    @Test
    fun switchChangeDoesNotReturnStaleResult() = runBlocking {
        val cache = LyricsCache(30)
        cache.load(lyricsCacheKey(true, false, "1")) { resolution(LyricsResult.Missing) }
        val withGenius = cache.load(lyricsCacheKey(true, true, "1")) { resolution(found(LyricsSource.Genius, false)) }
        assertEquals(found(LyricsSource.Genius, false), withGenius)
        assertEquals(LyricsResult.Missing, cache.get(lyricsCacheKey(true, false, "1")))
    }

    @Test
    fun cacheEvictsOldest() = runBlocking {
        val cache = LyricsCache(2)
        for (k in listOf("a", "b", "c")) cache.load(k) { resolution(LyricsResult.Missing) }
        assertNull(cache.get("a"))
        assertEquals(LyricsResult.Missing, cache.get("c"))
    }
}
