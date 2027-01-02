package ru.plastinka.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.R
import ru.plastinka.data.TrackFilter
import ru.plastinka.offline.NetworkMonitor
import ru.plastinka.offline.OfflineHolder
import ru.plastinka.offline.OfflineState
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

private const val DOWNLOADED_TITLE = "Скачанное"

/** «Коллекция → Скачанное»: офлайн-копии, новые сверху. Работает и без сети. */
@Composable
fun DownloadedScreen(model: AppViewModel, player: PlayerController?, onBack: () -> Unit) {
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    val status by OfflineHolder.status.collectAsStateWithLifecycle()
    val soundOn = player?.isPlaying?.collectAsStateWithLifecycle()?.value ?: false
    val currentId = queue.currentTrack()?.id
    val tracks = OfflineState.tracks
    var query by rememberSaveable { mutableStateOf("") }
    val haystacks = remember(tracks) { tracks.map(TrackFilter::haystack) }
    val found = remember(tracks, haystacks, query) {
        TrackFilter.matching(haystacks, query)?.mapNotNull { tracks.getOrNull(it) }
    }
    val shown = found ?: tracks
    // Восстановленный по файлам индекс не знает названий: дозагружаем при сети.
    LaunchedEffect(tracks.size, NetworkMonitor.online) { OfflineHolder.fillMetadata() }

    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 16.dp)) {
        item { BackBar(onBack, DETAIL_BAR_HEIGHT) }
        item {
            TracksHeader(
                cover = {
                    Box(
                        Modifier.size(HEADER_COVER).clip(RoundedCornerShape(Radius.card)).background(Pl.surface3),
                        contentAlignment = Alignment.Center,
                    ) { PlIcon(R.drawable.ic_download, 52.dp, Pl.accentText) }
                },
                kind = "Офлайн",
                title = DOWNLOADED_TITLE,
                totalMs = tracks.sumOf { it.durationMs ?: 0L },
                count = tracks.size,
                onPlay = { player?.playList(tracks, DOWNLOADED_TITLE) },
                onShuffle = { player?.playList(tracks, DOWNLOADED_TITLE, shuffle = true) },
            )
        }
        if (status.pending > 0) {
            item(key = "pending") {
                PlText(
                    offlineProgressText(status),
                    PlType.secondary,
                    Pl.text2,
                    Modifier.padding(horizontal = PAGE_INSET, vertical = 4.dp),
                )
            }
        }
        if (tracks.isEmpty()) {
            item {
                EmptyState(
                    R.drawable.ic_download,
                    "Пока ничего не скачано",
                    "Нажмите «Скачать» в меню трека или включите скачивание в «Настройки → Офлайн»",
                )
            }
        } else {
            item(key = "search") {
                SearchField(query, { query = it }, placeholder = "Поиск трека")
                Spacer(Modifier.height(8.dp))
            }
            if (shown.isEmpty()) {
                item(key = "nothing") {
                    EmptyState(R.drawable.ic_search, "Ничего не нашлось", "Среди скачанного нет треков по запросу «${query.trim()}».")
                }
            }
            items(shown.size, key = { shown.getOrNull(it)?.id ?: it.toString() }) { index ->
                val playFromList = rememberListPlayer(player)
                shown.getOrNull(index)?.let { track ->
                    TrackRow(
                        track,
                        current = track.id == currentId,
                        soundOn = soundOn,
                        liked = liked.contains(track.id),
                        onClick = { playFromList(shown, index, DOWNLOADED_TITLE, null) },
                        onLike = { model.toggleLike(track) },
                    )
                }
            }
        }
    }
}

/** Строка раздела в «Коллекции»: видна, когда есть копии или очередь загрузки. */
@Composable
internal fun DownloadedRow(onOpen: () -> Unit) {
    val status by OfflineHolder.status.collectAsStateWithLifecycle()
    val count = OfflineState.tracks.size
    if (count == 0 && status.pending == 0) return
    SettingsRow(R.drawable.ic_download, DOWNLOADED_TITLE, "${tracksCount(count)} · ${sizeText(status.used)}", onOpen)
}
