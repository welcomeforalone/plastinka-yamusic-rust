package ru.plastinka.offline

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import kotlinx.coroutines.flow.MutableStateFlow
import ru.plastinka.data.Track

/**
 * То, что об офлайне нужно экранам и фильтрам очереди (состояние Compose). Пишет только
 * [OfflineHolder]; без Android и корутин, чтобы функции экранов проверялись тестами.
 */
object OfflineState {
    /** Номера треков с копией. */
    var ids: Set<String> by mutableStateOf(emptySet())

    /** Из них те, что лежат только как прослушанное: их может вытеснить предел. */
    var playedOnly: Set<String> by mutableStateOf(emptySet())

    /** Скачанное, новые сверху (страница «Скачанное», «Перемешать скачанное»). */
    var tracks: List<Track> by mutableStateOf(emptyList())

    /** Режим без сети по записи о проверке Плюса: для повторной проверки, когда есть сеть. */
    val passFlow = MutableStateFlow(false)

    private var pass by mutableStateOf(false)

    var passMode: Boolean
        get() = pass
        set(value) {
            pass = value
            passFlow.value = value
        }

    /** «Играют скачанные треки»: режим без сети или сети нет, а копии есть. */
    val offline: Boolean get() = passMode || (!NetworkMonitor.online && ids.isNotEmpty())
}
