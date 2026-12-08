package ru.plastinka.download

/**
 * Ошибка разбора чужих байтов (контейнер повреждён, формат неизвестен). [message] —
 * готовый текст для пользователя. Стека нет: ошибка ожидаемая, а не сбой программы.
 */
class FormatException(message: String) : Exception(message, null, false, false)

/** Тексты ошибок формата (как `FlacError` и `DownloadError::Format` на десктопе). */
object FormatTexts {
    const val NOT_AUDIO = "хранилище прислало не звук или неизвестный формат"
    const val NO_TRACK = "в файле нет дорожки FLAC"
    const val NO_FRAMES = "в файле нет кадров FLAC"
    const val BAD_FRAME = "кадр FLAC повреждён: так сохранять нельзя"
    const val NO_PARAMS = "в параметрах FLAC не хватает данных"
    const val TRUNCATED = "файл оборван или повреждён"
    const val BAD_ID3 = "заголовок ID3 в файле повреждён"
    const val INTERNAL = "не удалось разобрать файл"

    fun container(detail: String) = "не удалось прочитать контейнер FLAC: $detail"
}
