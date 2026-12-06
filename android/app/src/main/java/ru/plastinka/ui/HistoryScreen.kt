package ru.plastinka.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.data.PlayLog
import ru.plastinka.data.Prefs
import ru.plastinka.data.Track
import ru.plastinka.data.dayLabel
import ru.plastinka.data.mergeHistory
import ru.plastinka.data.todayLocal
import ru.plastinka.datasync.HistorySyncHolder
import ru.plastinka.datasync.mergeShared

/** Строка экрана истории: подпись дня или трек. */
private sealed interface HistoryRow {
    data class Header(val label: String) : HistoryRow
    data class Item(val track: Track, val queueIndex: Int, val device: String?) : HistoryRow
}

/**
 * Экран «История»: серверная история и локальный журнал, по дням, свежие
 * сверху. Серверная часть обновляется при каждом открытии, возвращении на
 * передний план и жестом «потянуть вниз». Сервер не ответил, а показать есть
 * что — тихая подпись с «Повторить»; полноэкранная ошибка — только если пусто.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun HistoryScreen(model: AppViewModel, player: PlayerController?, onBack: () -> Unit) {
    val server by model.history.collectAsStateWithLifecycle()
    val local by PlayLog.plays.collectAsStateWithLifecycle()
    val shared by HistorySyncHolder.ui.collectAsStateWithLifecycle()
    val models by model.sharedTracks.collectAsStateWithLifecycle()
    val playing = rememberPlayingState(player)
    val syncOn = Prefs.historySync
    // Модели треков чужих журналов догружаются пачкой; повторно не запрашиваются.
    val remoteIds = remember(shared.devices) { shared.devices.flatMap { d -> d.plays.map { it.trackId } }.distinct() }
    LaunchedEffect(remoteIds, syncOn) { if (syncOn) model.loadSharedTracks(remoteIds) }
    // Серверная история — при каждом открытии экрана и возвращении приложения на передний план.
    LifecycleResumeEffect(Unit) {
        model.loadHistory()
        onPauseOrDispose { }
    }

    val journal = remember(local, shared.devices, models, syncOn) {
        if (syncOn) mergeShared(local, shared.devices, models) else local
    }
    val days = remember(server.days, journal) { mergeHistory(server.days.orEmpty(), journal) }
    // Очередь «История» — все треки списка подряд; нажатие играет с выбранного.
    val (rows, queue) = remember(days) {
        val today = todayLocal()
        val rows = mutableListOf<HistoryRow>()
        val queue = mutableListOf<Track>()
        for (day in days) {
            rows += HistoryRow.Header(dayLabel(day.date, today))
            for (group in day.groups) {
                for (track in group.tracks) {
                    rows += HistoryRow.Item(track, queue.size, group.devices[track.id])
                    queue += track
                }
            }
        }
        rows.toList() to queue.toList()
    }

    Column(Modifier.fillMaxSize()) {
        BackBar(onBack)
        PlText("История", PlType.display, modifier = Modifier.padding(horizontal = 20.dp))
        val error = server.error
        val nothing = rows.isEmpty() && server.days == null
        val syncError = shared.error?.takeIf { syncOn }
        if (rows.isNotEmpty() && error != null) {
            Row(
                Modifier.padding(horizontal = 20.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PlText(
                    "Не удалось обновить историю с сервера. $error.",
                    PlType.secondary,
                    Pl.text2,
                    modifier = Modifier.weight(1f, fill = false),
                )
                PlText(
                    "Повторить",
                    PlType.secondary,
                    Pl.accent,
                    modifier = Modifier.clickable { model.loadHistory() }.padding(vertical = 8.dp),
                )
            }
        }
        // Тихая подпись о журналах других устройств: серверная ошибка главнее, строка одна.
        if (rows.isNotEmpty() && error == null && syncError != null) {
            Row(
                Modifier.padding(horizontal = 20.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                PlText(
                    "Не удалось обновить историю с других устройств. ${syncError.text}.",
                    PlType.secondary,
                    Pl.text2,
                    modifier = Modifier.weight(1f, fill = false),
                )
                PlText(
                    "Повторить",
                    PlType.secondary,
                    Pl.accent,
                    modifier = Modifier.clickable { HistorySyncHolder.requestFull() }.padding(vertical = 8.dp),
                )
            }
        }
        when {
            nothing && error != null ->
                ErrorState("Не удалось загрузить историю. $error.") { model.loadHistory() }
            nothing -> LoadingBox()
            else -> PullToRefreshBox(
                isRefreshing = server.loading,
                onRefresh = { model.loadHistory() },
                modifier = Modifier.fillMaxSize(),
            ) {
                if (rows.isEmpty()) {
                    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
                        Centered {
                            PlText("Пока ничего нет", PlType.bodyStrong, textAlign = TextAlign.Center)
                            PlText(
                                "Здесь появятся треки, которые вы слушали",
                                PlType.secondary,
                                Pl.text2,
                                textAlign = TextAlign.Center,
                            )
                        }
                    }
                } else {
                    LazyColumn(Modifier.fillMaxSize()) {
                        items(rows.size, key = { index ->
                            when (val row = rows.getOrNull(index)) {
                                is HistoryRow.Header -> "h$index"
                                is HistoryRow.Item -> "t$index:${row.track.id}"
                                null -> "n$index"
                            }
                        }) { index ->
                            when (val row = rows.getOrNull(index)) {
                                is HistoryRow.Header -> PlText(
                                    row.label,
                                    PlType.title,
                                    modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 6.dp),
                                )
                                is HistoryRow.Item -> TrackRow(
                                    row.track,
                                    current = row.track.id == playing.currentId,
                                    soundOn = playing.soundOn,
                                    liked = playing.liked.contains(row.track.id),
                                    onClick = { player?.playQueue(queue, row.queueIndex, "История") },
                                    onLike = { model.toggleLike(row.track) },
                                    caption = row.device,
                                )
                                null -> Unit
                            }
                        }
                    }
                }
            }
        }
    }
}
