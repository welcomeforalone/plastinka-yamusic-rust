package ru.plastinka.data

/**
 * «Поделиться» треком: ссылка на страницу Яндекс Музыки и текст для отправки.
 * В сеть не ходит; всё — чистые функции.
 */
object TrackShare {
    /** Куда ведёт «Сообщить о проблеме». */
    const val REPORT_URL = "https://github.com/welcomeforalone/plastinka-yamusic-rust/issues/new"

    private const val SITE = "https://music.yandex.ru"

    /** Номер для адреса: только цифры, не длиннее 20 знаков. */
    private fun digits(id: String?): String? = id?.takeIf { YandexApi.isNumericId(it) }

    /**
     * Ссылка на трек: с альбомом `/album/{albumId}/track/{trackId}`, без него (или с непохожим
     * номером альбома) `/track/{trackId}`. У трека с нецифровым номером (свой загруженный файл)
     * ссылки нет — `null`.
     */
    fun url(track: Track): String? {
        // Трека из списка FckCensor на сайте Яндекса нет: ссылка никуда не вела бы.
        val id = digits(track.id)?.takeIf { !ownTrack(it) } ?: return null
        val album = digits(track.albumId)
        return if (album != null) "$SITE/album/$album/track/$id" else "$SITE/track/$id"
    }

    /** Текст для «Отправить…»: «Исполнитель — Название» и ссылка с новой строки; без ссылки — `null`. */
    fun sendText(track: Track): String? {
        val link = url(track) ?: return null
        val artists = track.artistNames
        val title = track.displayTitle.ifEmpty { "Без названия" }
        val head = if (artists.isEmpty()) title else "$artists — $title"
        return "$head\n$link"
    }

    /**
     * Название для буфера: формат плагина CopyTrackName, если плагин включён, иначе
     * формат по умолчанию «Исполнитель — Название».
     */
    fun copyName(track: Track, pluginOn: Boolean, format: String): String =
        CopyName.format(if (pluginOn) format else CopyName.DEFAULT_FORMAT, track)
}
