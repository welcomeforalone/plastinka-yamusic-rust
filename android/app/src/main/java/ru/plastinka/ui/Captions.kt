package ru.plastinka.ui

import ru.plastinka.data.AlbumCard
import ru.plastinka.data.AlbumKind
import ru.plastinka.data.ArtistCard
import ru.plastinka.data.PlaylistCard

/** Русское склонение: 1 — [one], 2–4 — [few], остальное и 11–14 — [many]. */
private fun plural(n: Long, one: String, few: String, many: String): String {
    val mod100 = n % 100
    val mod10 = n % 10
    return when {
        mod100 in 11..14 -> many
        mod10 == 1L -> one
        mod10 in 2..4 -> few
        else -> many
    }
}

/** «1 альбом / 2 альбома / 5 альбомов». */
internal fun albumsCount(n: Int): String = "$n ${plural(n.toLong(), "альбом", "альбома", "альбомов")}"

/** Короткое число для подписи: «980», «12 тыс.», «2,1 млн». Как `compact_number` на десктопе. */
internal fun compactNumber(value: Long): String {
    if (value < 10_000) return value.toString()
    if (value < 1_000_000) return "${value / 1000} тыс."
    // Одна цифра после запятой, без округления.
    val tenths = value / 100_000
    val whole = tenths / 10
    val fraction = tenths % 10
    return if (fraction == 0L || whole >= 100) "$whole млн" else "$whole,$fraction млн"
}

/** «N слушателей в месяц»: до 9 999 со склонением, дальше «12 тыс. слушателей в месяц». */
internal fun listenersText(value: Long): String {
    val word = if (value < 10_000) plural(value, "слушатель", "слушателя", "слушателей") else "слушателей"
    return "${compactNumber(value)} $word в месяц"
}

/**
 * Подпись карточки альбома: «тип · год · исполнители». Тип — только если не обычный альбом.
 * Как `album_card` на десктопе.
 */
internal fun albumCaption(card: AlbumCard, withArtists: Boolean): String =
    listOfNotNull(
        card.kind.takeIf { it != AlbumKind.Album }?.title,
        card.year?.toString(),
        card.artistNames.takeIf { withArtists && it.isNotEmpty() },
    ).joinToString(" · ")

/**
 * Подпись карточки плейлиста: заметка подборки, иначе автор; затем «N треков». У Android
 * `trackCount` 0 значит и «поля нет», и пустой плейлист, поэтому 0 не показываем.
 */
internal fun playlistCaption(card: PlaylistCard): String =
    listOfNotNull(
        (card.note ?: card.ownerName)?.takeIf { it.isNotBlank() },
        tracksCount(card.trackCount).takeIf { card.trackCount > 0 },
    ).joinToString(" · ")

/** Подпись исполнителя: «N треков», если сервис прислал, иначе «Исполнитель». */
internal fun artistNote(card: ArtistCard): String =
    card.tracksCount?.takeIf { it > 0 }?.let { tracksCount(it) } ?: "Исполнитель"

/**
 * Вторая строка шапки альбома: «Альбом · 2020 · 12 треков · 45 мин». Тип виден всегда
 * (как на странице альбома на десктопе); части без данных пропускаются.
 */
internal fun albumHeaderCaption(kind: AlbumKind, year: Int?, count: Int, totalMs: Long): String =
    listOfNotNull(
        kind.title,
        year?.toString(),
        tracksCount(count).takeIf { count > 0 },
        durationText(totalMs).takeIf { count > 0 },
    ).joinToString(" · ")

/**
 * Подпись шапки исполнителя: «219 треков · 16 альбомов · 2,1 млн слушателей в месяц».
 * Альбомы — из карточки, иначе по загруженному списку; неизвестное пропускается.
 */
internal fun artistStatsText(card: ArtistCard?, loadedAlbums: Int, listeners: Long?): String {
    val albums = card?.albumsCount?.takeIf { it > 0 } ?: loadedAlbums.takeIf { it > 0 }
    return listOfNotNull(
        card?.tracksCount?.takeIf { it > 0 }?.let { tracksCount(it) },
        albums?.let { albumsCount(it) },
        listeners?.let { listenersText(it) },
    ).joinToString(" · ")
}

/** «N треков · длительность» для шапки плейлиста; пустой список — `null`. */
internal fun playlistStatsText(count: Int, totalMs: Long): String? =
    if (count > 0) "${tracksCount(count)} · ${durationText(totalMs)}" else null
