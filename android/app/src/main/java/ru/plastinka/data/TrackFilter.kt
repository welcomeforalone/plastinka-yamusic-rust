package ru.plastinka.data

/**
 * Поиск трека в списке «Мне нравится»: фильтр по названию и исполнителю прямо в памяти
 * (как `src/ui/filter.rs` на десктопе).
 */
object TrackFilter {
    /**
     * Строка, в которой ищем: название с версией (то, что видит пользователь, с подменой FckCensor)
     * и исполнители, в нижнем регистре и с «е» вместо «ё».
     */
    fun haystack(track: Track): String =
        normalize((listOf(track.displayTitle) + track.artists.map { it.name }).joinToString(" "))

    /** Нижний регистр, «ё» → «е»: «Ёлка» находится по «елка». */
    fun normalize(text: String): String = text.lowercase().replace('ё', 'е')

    /** Номера строк, где есть все слова запроса, по порядку. `null` — запрос пустой, показываем всё. */
    fun matching(haystacks: List<String>, query: String): List<Int>? {
        val words = normalize(query).split(' ', '\t', '\n').filter { it.isNotBlank() }
        if (words.isEmpty()) return null
        return haystacks.indices.filter { i -> haystacks.getOrNull(i)?.let { text -> words.all(text::contains) } == true }
    }
}
