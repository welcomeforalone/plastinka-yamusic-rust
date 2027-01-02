package ru.plastinka.download

import ru.plastinka.data.CopyRef
import ru.plastinka.data.FckSound
import ru.plastinka.data.Lookup
import ru.plastinka.data.Track
import ru.plastinka.data.ownTrack

/** Откуда качать трек (решение FckCensor и копий недоступных треков). */
sealed interface SoundChoice {
    data class Use(val source: SoundSource) : SoundChoice

    /** Трек не скачивается: свой файл FckCensor не копируем, копии у недоступного нет. */
    data object Skip : SoundChoice
    data class Failed(val text: String) : SoundChoice
}

/**
 * Выбор источника по решению FckCensor ([sound]), как `download_job` на ПК:
 * - прямая ссылка из хранилища списка — качаем её;
 * - свой файл пользователя — пропуск;
 * - трек Яндекса с тем же номером у недоступного трека — его копия в другом релизе:
 *   известна ([copyOf]) — берём; поиск ([lookup], блокирующий) не нашёл — пропуск, не вышел — «нет связи»;
 * - иначе трек Яндекса с этим номером (замена, найденная explicit-версия, сам трек).
 */
fun chooseSource(
    sound: FckSound,
    track: Track,
    copyOf: (String) -> CopyRef?,
    lookup: (Track) -> Lookup,
): SoundChoice = when (sound) {
    is FckSound.Direct -> SoundChoice.Use(SoundSource.Direct(sound.url))
    is FckSound.File -> SoundChoice.Skip
    is FckSound.Yandex -> yandexChoice(sound.id, track, copyOf, lookup)
    FckSound.Pending -> yandexChoice(track.id, track, copyOf, lookup)
}

private fun yandexChoice(id: String, track: Track, copyOf: (String) -> CopyRef?, lookup: (Track) -> Lookup): SoundChoice {
    // Трек только из списка, а прямой ссылки нет: список ещё не получен.
    if (ownTrack(id)) return SoundChoice.Failed("список FckCensor не загружен")
    if (id != track.id || track.available) return SoundChoice.Use(SoundSource.Track(id))
    copyOf(track.id)?.let { return SoundChoice.Use(SoundSource.Track(it.id)) }
    return when (val found = lookup(track)) {
        is Lookup.Found -> SoundChoice.Use(SoundSource.Track(found.copy.id))
        Lookup.Playable -> SoundChoice.Use(SoundSource.Track(track.id))
        Lookup.Missing -> SoundChoice.Skip
        Lookup.Failed -> SoundChoice.Failed(DownloadTexts.NO_NETWORK)
    }
}
