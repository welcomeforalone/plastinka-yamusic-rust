package ru.plastinka.download.platform

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import ru.plastinka.data.FckCensor
import ru.plastinka.data.Relink
import ru.plastinka.data.Track
import ru.plastinka.data.YandexApi
import ru.plastinka.data.ownTrack
import ru.plastinka.download.DownloadJob
import ru.plastinka.download.DownloadName
import ru.plastinka.download.SoundChoice
import ru.plastinka.download.Tags
import ru.plastinka.download.chooseSource

/** Что вышло из постановки трека в очередь. */
sealed interface JobPlan {
    class Ready(val job: DownloadJob) : JobPlan

    /** Звука нет: свой файл FckCensor или недоступный трек без копии. */
    data object Skipped : JobPlan
    data class Failed(val text: String) : JobPlan
    data object Unauthorized : JobPlan
}

/**
 * Задание из трека, как `download_job` на ПК. Имя и теги — как трек показан: название и
 * исполнители с подменой FckCensor ([Track.displayTitle], [Track.artistNames]), альбом,
 * шаблон обложки [Track.coverUri]. Источник решает FckCensor без записи «что играет»
 * ([FckCensor.soundForDownload]), недоступному треку ищется копия ([Relink]). Блокирующие
 * поиски идут на `Dispatchers.IO`. Нет токена — [JobPlan.Unauthorized].
 *
 * Правило 2 (подтверждённый Плюс) проверяет вызывающий до этого вызова.
 */
suspend fun planJob(
    track: Track,
    token: String?,
    api: YandexApi,
    fck: FckCensor,
    relink: Relink,
): JobPlan {
    if (token == null) return JobPlan.Unauthorized
    // Трек из списка без плагина звука не имеет.
    if (ownTrack(track.id) && !FckCensor.enabled) return JobPlan.Skipped
    return withContext(Dispatchers.IO) {
        val sound = fck.soundForDownload(api, token, track.id, track)
        when (val choice = chooseSource(sound, track, relink::copyOf, relink::lookupBlocking)) {
            SoundChoice.Skip -> JobPlan.Skipped
            is SoundChoice.Failed -> JobPlan.Failed(choice.text)
            is SoundChoice.Use -> {
                val artists = track.artistNames
                val title = track.displayTitle
                JobPlan.Ready(
                    DownloadJob(
                        id = track.id,
                        source = choice.source,
                        label = if (artists.isBlank()) title else "$artists — $title",
                        stem = DownloadName.fileStem(artists, title),
                        tags = Tags(title = title, artist = artists, album = track.albumTitle),
                        cover = track.coverUri,
                    ),
                )
            }
        }
    }
}
