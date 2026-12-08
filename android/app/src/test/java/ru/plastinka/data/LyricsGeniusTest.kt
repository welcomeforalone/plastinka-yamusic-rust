package ru.plastinka.data

import okhttp3.HttpUrl.Companion.toHttpUrl
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

/** Genius: поиск, выбор песни, разбор страницы. Зеркало тестов `src/lyrics/genius.rs`. */
class LyricsGeniusTest {
    private fun hit(title: String, vararg primary: String) = GeniusHit(
        title = title,
        url = "https://genius.com/${title.replace(' ', '-')}-lyrics",
        primary = primary.toList(),
        featured = emptyList(),
        instrumental = false,
        complete = true,
    )

    private fun pick(hits: List<GeniusHit>, artist: String, title: String) = pickGeniusHit(hits, title, artist)

    @Test
    fun searchResponseIsParsed() {
        val body = """{"meta":{"status":200},"response":{"hits":[
            {"type":"song","index":"song","result":{"title":"Song A","url":"https://genius.com/a-lyrics",
             "lyrics_state":"complete","instrumental":false,
             "primary_artist":{"name":"Artist"},"primary_artists":[{"name":"Artist"}],
             "featured_artists":[{"name":"Guest"}]}},
            {"type":"artist","result":{"title":"x","url":"https://genius.com/x"}},
            {"type":"song","result":{"title":"Song B","url":"https://genius.com/b-lyrics",
             "lyrics_state":"unreleased","primary_artist":{"name":"Artist"}}},
            {"type":"song","result":{"url":"https://genius.com/no-title"}}
        ]}}"""
        val hits = parseGeniusHits(body)
        assertEquals(2, hits.size)
        assertEquals("Song A", hits[0].title)
        assertEquals(listOf("Guest"), hits[0].featured)
        assertTrue(hits[0].complete)
        assertFalse(hits[1].complete)
        assertBad { parseGeniusHits("не json") }
        assertBad { parseGeniusHits("""{"response":{}}""") }
        assertBad { parseGeniusHits("""{"response":{"hits":"x"}}""") }
    }

    @Test
    fun hitFlagsAreStrict() {
        val body = """{"response":{"hits":[
            {"type":"song","result":{"title":"A","url":"https://genius.com/a","instrumental":"true","hidden":"true"}},
            {"type":"song","result":{"title":"B","url":"https://genius.com/b","instrumental":true,"hidden":true}}
        ]}}"""
        val hits = parseGeniusHits(body)
        // Строки «true» — не булевы: не инструментал и не скрыт.
        assertFalse(hits[0].instrumental)
        assertTrue(hits[0].complete)
        assertTrue(hits[1].instrumental)
        assertFalse(hits[1].complete)
    }

    private fun assertBad(block: () -> Unit) {
        try {
            block()
            fail("ожидалась LyricsException")
        } catch (e: LyricsException) {
            assertEquals(LYRICS_BAD_ANSWER, e.message)
        }
    }

    @Test
    fun englishHitIsPicked() {
        val hits = listOf(hit("Other Song", "Artist"), hit("Song", "Someone Else"), hit("Song", "Artist"))
        val picked = pick(hits, "Artist", "Song")
        assertEquals(listOf("Artist"), picked?.primary)
        assertEquals("Song", picked?.title)
    }

    @Test
    fun russianTitleWithLatinInBrackets() {
        assertNotNull(pick(listOf(hit("Название (Name)", "Исполнитель (Artist)")), "Исполнитель", "Название"))
        // Нормализация: регистр, «ё», знаки препинания.
        val more = listOf(hit("ЕЩЁ? (More)", "АРТИСТ"))
        assertNotNull(pick(more, "артист", "Еще"))
        assertNotNull(pick(more, "артист", "ещё?"))
        // Латинское название из скобок совпадает с нашим латинским.
        assertNotNull(pick(listOf(hit("Название (Name)", "Исполнитель (Artist)")), "Artist", "Name"))
    }

    @Test
    fun translationsAreDropped() {
        val hits = listOf(
            hit("Artist - Song (English Translation)", "Genius English Translations"),
            hit("Song", "Genius Romanizations"),
        )
        assertNull(pick(hits, "Artist", "Song"))
        val all = hits + hit("Song", "Artist")
        assertEquals(listOf("Artist"), pick(all, "Artist", "Song")?.primary)
    }

    @Test
    fun otherVersionsAreDropped() {
        val hits = listOf(hit("Song (Remix)", "Artist"), hit("Song (Live)", "Artist"), hit("Song (2011)", "Artist"))
        assertNull(pick(hits, "Artist", "Song"))
        // Нашей версии с пометкой версия без пометки не подходит.
        assertNull(pick(listOf(hit("Song", "Artist")), "Artist", "Song (Remix)"))
        assertNotNull(pick(listOf(hit("Song (Remix)", "Artist")), "Artist", "Song (Remix)"))
        // Безвредные пометки не мешают.
        val plain = listOf(hit("Song", "Artist"))
        assertNotNull(pick(plain, "Artist", "Song (Remastered 2011)"))
        assertNotNull(pick(plain, "Artist", "Song (feat. Guest)"))
    }

    @Test
    fun nothingSuitableIsNull() {
        val hits = listOf(hit("Song", "Artist"))
        assertNull(pick(hits, "Artist", "Another"))
        assertNull(pick(hits, "Nobody", "Song"))
        assertNull(pick(emptyList(), "Artist", "Song"))
        assertNull(pick(listOf(hit("Song", "Artist").copy(complete = false)), "Artist", "Song"))
    }

    @Test
    fun featuredArtistMatches() {
        assertNotNull(pick(listOf(hit("Song", "Main").copy(featured = listOf("Guest"))), "Guest", "Song"))
    }

    @Test
    fun shortestTitleWinsFirstOnTie() {
        val a = hit("Song (Name)", "Artist")
        val b = hit("Song", "Artist")
        val c = hit("Song", "Artist").copy(url = "https://genius.com/second")
        assertEquals(b, pick(listOf(a, b, c), "Artist", "Song"))
    }

    @Test
    fun queryHasNoBracketsOrFeat() {
        assertEquals("song artist", geniusSearchQuery("Song (Remix) feat. Guest", "Artist, Other"))
        assertEquals("", geniusSearchQuery("", ""))
    }

    @Test
    fun pageUrlsAreChecked() {
        assertTrue(isGeniusPageUrl("https://genius.com/Artist-song-lyrics"))
        assertFalse(isGeniusPageUrl("http://genius.com/Artist-song-lyrics"))
        assertFalse(isGeniusPageUrl("https://evil.example/genius.com"))
        assertFalse(isGeniusPageUrl("https://genius.com.evil.example/x"))
        assertFalse(isGeniusPageUrl("https://user@genius.com/x"))
        assertFalse(isGeniusPageUrl("https://genius.com:8443/x"))
        assertFalse(isGeniusPageUrl("не адрес"))
        // Редирект проверяется после разбора относительно текущего адреса.
        val base = "https://genius.com/a".toHttpUrl()
        assertTrue(base.resolve("/b")?.let(::isGeniusPage) == true)
        assertFalse(base.resolve("http://genius.com/b")?.let(::isGeniusPage) == true)
        assertFalse(base.resolve("https://other.example/b")?.let(::isGeniusPage) == true)
    }

    @Test
    fun extractFromSyntheticPage() {
        val html = listOf(
            "<html><body><div class=\"top\">не текст</div>",
            "<div data-lyrics-container=\"true\" class=\"c\">",
            "<div data-exclude-from-selection=\"true\"><div>Contributors</div><svg></svg></div>",
            "[Текст песни «Заглушка»]<br/>",
            "[Verse 1]<br>",
            "Первая <b>строка</b> &amp; слово<br/>",
            "<a href=\"/x\" data-ignore-on-click-outside=\"true\"><span class=\"s\">Вторая <i>строка</i></span></a>",
            "<span tabindex=\"0\" style=\"opacity:0\"></span><br/><br/><br/>",
            "<div class=\"inner\">Третья &#39;строка&#x27; &lt;3</div><br />",
            "</div>",
            "<div data-lyrics-container=\"true\"><div data-exclude-from-selection=\"true\">реклама</div></div>",
            "<div data-lyrics-container=\"true\">[Chorus]<BR>Четвёртая строка&nbsp;тут&#9731;</div>",
            "<footer>не текст</footer></body></html>",
        ).joinToString("")
        assertEquals(
            "Первая строка & слово\nВторая строка\n\nТретья 'строка' <3\n\nЧетвёртая строка тут☃",
            extractGeniusLyrics(html),
        )
    }

    @Test
    fun extractHandlesEmptyAndBrokenPages() {
        assertNull(extractGeniusLyrics(""))
        assertNull(extractGeniusLyrics("<html><body>This song is an instrumental</body></html>"))
        // Только шапка и метки.
        assertNull(
            extractGeniusLyrics(
                "<div data-lyrics-container=\"true\"><div data-exclude-from-selection=\"true\">x</div>" +
                    "[Intro]<br/>[Текст песни «x»]</div>",
            ),
        )
        // Оборванная страница не роняет разбор.
        assertEquals("Строка\nЕщё", extractGeniusLyrics("<div data-lyrics-container=\"true\">Строка<br/>Ещё"))
        assertNull(extractGeniusLyrics("<div data-lyrics-container=\"true\""))
        assertEquals("A", extractGeniusLyrics("<div data-lyrics-container=\"true\">A<div"))
    }

    @Test
    fun entitiesAreDecodedOnce() {
        assertEquals(
            "a & b < c > d \"e\" 'f' дя",
            decodeEntities("a &amp; b &lt; c &gt; d &quot;e&quot; &#39;f&#x27; &#1076;&#x44F;"),
        )
        // Двойное экранирование раскрывается только на один уровень.
        assertEquals("&lt;", decodeEntities("&amp;lt;"))
        // Незнакомое и битое остаётся как есть.
        val broken = "&unknown; & &#xZZ; &#99999999999; AT&T; &"
        assertEquals(broken, decodeEntities(broken))
        // Суррогат и значение за пределом Юникода не раскрываются.
        assertEquals("&#xD800; &#x110000;", decodeEntities("&#xD800; &#x110000;"))
    }

    @Test
    fun statusErrorsAreRussian() {
        assertTrue(geniusStatusError(429).message.orEmpty().contains("ограничил"))
        assertTrue(geniusStatusError(502).message.orEmpty().contains("недоступен"))
        assertEquals("Genius ответил неожиданно (код 418)", geniusStatusError(418).message)
        assertFalse(geniusStatusError(429).relogin)
    }

    @Test
    fun throttleWaitsTwoSeconds() {
        assertEquals(0L, GeniusThrottle.wait(null, 5))
        assertEquals(2000L, GeniusThrottle.wait(1000, 1000))
        assertEquals(1500L, GeniusThrottle.wait(1000, 1500))
        assertEquals(0L, GeniusThrottle.wait(1000, 3000))
        assertEquals(0L, GeniusThrottle.wait(1000, 9000))
    }
}
