package ru.plastinka.ui

import android.widget.Toast
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.launch
import ru.plastinka.PlastinkaApp
import ru.plastinka.R
import ru.plastinka.data.AddResult
import ru.plastinka.data.PlaylistCard
import ru.plastinka.data.PlaylistEdit
import ru.plastinka.data.Track
import ru.plastinka.data.YandexApi
import ru.plastinka.playback.AccountHolder
import ru.plastinka.playback.AuthEvents
import ru.plastinka.playback.TrackActions

/** Что изменилось в плейлистах пользователя: коллекция и открытая страница обновляются сами. */
data class PlaylistChange(
    val uid: Long,
    val kind: Long,
    /** Название нового плейлиста; `null` — плейлист уже был. */
    val createdTitle: String? = null,
)

/** Шина изменений плейлистов: пишет [PlaylistActions], читает [AppViewModel]. */
object PlaylistChanges {
    private val _events = MutableSharedFlow<PlaylistChange>(extraBufferCapacity = 8)
    val events: SharedFlow<PlaylistChange> = _events

    fun emit(change: PlaylistChange) {
        _events.tryEmit(change)
    }
}

/**
 * Запись в плейлисты: только по нажатию пользователя и только при подтверждённом Плюсе. Работает в
 * своей области, а не в области листа: смахнули лист, пока запрос идёт, — запись всё равно
 * закончится и покажет итог. Выход из аккаунта отменяет запрос ([AccountHolder.track]).
 */
object PlaylistActions {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    private fun toast(app: PlastinkaApp, text: String) {
        Toast.makeText(app, text, Toast.LENGTH_SHORT).show()
    }

    /** Добавить [track] в плейлист [kind] (название [title] — для тоста). [onDone] — запись закончена. */
    fun add(app: PlastinkaApp, track: Track, kind: Long, title: String, onDone: () -> Unit) {
        val uid = AccountHolder.uid
        val token = app.tokenStore.load()
        if (uid == null || token == null) {
            onDone()
            return
        }
        val job = scope.launch {
            try {
                when (PlaylistEdit.addTrack(app.api.playlistPort(token, uid), kind, track)) {
                    AddResult.Added -> {
                        toast(app, "Добавлено в «$title»")
                        PlaylistChanges.emit(PlaylistChange(uid, kind))
                    }
                    AddResult.AlreadyThere -> toast(app, "Трек уже в этом плейлисте")
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                fail(app, e)
            } finally {
                onDone()
            }
        }
        AccountHolder.track(job)
    }

    /** Создать приватный плейлист [title] и сразу добавить в него [track]. */
    fun createAndAdd(app: PlastinkaApp, track: Track, title: String, onDone: () -> Unit) {
        val uid = AccountHolder.uid
        val token = app.tokenStore.load()
        val clean = PlaylistEdit.cleanTitle(title)
        if (uid == null || token == null || clean == null) {
            onDone()
            return
        }
        val job = scope.launch {
            try {
                val kind = app.api.createPlaylist(token, uid, clean)
                // Плейлист уже создан: даже если вставка не удастся, он появится в коллекции.
                PlaylistChanges.emit(PlaylistChange(uid, kind, createdTitle = clean))
                when (PlaylistEdit.addTrack(app.api.playlistPort(token, uid), kind, track)) {
                    AddResult.Added -> {
                        toast(app, "Добавлено в «$clean»")
                        PlaylistChanges.emit(PlaylistChange(uid, kind))
                    }
                    AddResult.AlreadyThere -> toast(app, "Трек уже в этом плейлисте")
                }
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                fail(app, e)
            } finally {
                onDone()
            }
        }
        AccountHolder.track(job)
    }

    private fun fail(app: PlastinkaApp, e: Exception) {
        if (e is YandexApi.UnauthorizedException) AuthEvents.needRelogin()
        toast(app, "Не удалось добавить в плейлист: ${TrackActions.failureReason(e)}")
    }
}

/** Что показывает лист «Добавить в плейлист». */
private sealed interface PlaylistsUi {
    data object Loading : PlaylistsUi
    data object Failed : PlaylistsUi
    data class Ready(val list: List<PlaylistCard>) : PlaylistsUi
}

/**
 * Лист «Добавить в плейлист»: первая строка «Новый плейлист» (название и «Создать»), ниже свои
 * плейлисты (обложка, название, число треков). Запись идёт только по нажатию; пока она идёт, строки
 * не отзываются на повторные нажатия.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun AddToPlaylistSheet(track: Track, onDismiss: () -> Unit) {
    val context = LocalContext.current
    val app = context.applicationContext as? PlastinkaApp
    var attempt by remember { mutableIntStateOf(0) }
    var ui by remember(attempt) { mutableStateOf<PlaylistsUi>(PlaylistsUi.Loading) }
    var busy by remember { mutableStateOf(false) }
    var creating by remember { mutableStateOf(false) }
    var title by remember { mutableStateOf("") }

    LaunchedEffect(attempt) {
        val token = app?.tokenStore?.load()
        val uid = AccountHolder.uid
        if (app == null || token == null || uid == null) {
            ui = PlaylistsUi.Failed
            return@LaunchedEffect
        }
        ui = try {
            PlaylistsUi.Ready(app.api.ownPlaylists(token, uid))
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            if (e is YandexApi.UnauthorizedException) AuthEvents.needRelogin()
            PlaylistsUi.Failed
        }
    }
    val finish = { busy = false; onDismiss() }
    val maxHeight = (LocalConfiguration.current.screenHeightDp * 0.9f).dp
    PlBottomSheet(onDismiss) {
        Column(Modifier.fillMaxWidth().heightIn(max = maxHeight).imePadding().navigationBarsPadding().padding(bottom = 8.dp)) {
            PlText(
                "Добавить в плейлист",
                PlType.headline,
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, bottom = 12.dp),
                maxLines = 1,
            )
            Column(Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState())) {
                // Первая строка: новый плейлист. Нажатие раскрывает поле названия.
                MenuRow(R.drawable.ic_plus, "Новый плейлист") { if (!busy) creating = !creating }
                if (creating) {
                    NewPlaylistField(title, { title = it }, enabled = !busy && PlaylistEdit.cleanTitle(title) != null) {
                        if (app != null && !busy) {
                            busy = true
                            PlaylistActions.createAndAdd(app, track, title, onDone = finish)
                        }
                    }
                }
                when (val state = ui) {
                    PlaylistsUi.Loading -> LoadingBox()
                    PlaylistsUi.Failed -> ErrorState("Не удалось загрузить плейлисты. Проверьте соединение.") { attempt++ }
                    is PlaylistsUi.Ready -> if (state.list.isEmpty()) {
                        PlText(
                            "Своих плейлистов пока нет. Создайте первый.",
                            PlType.secondary,
                            Pl.text3,
                            Modifier.padding(horizontal = 20.dp, vertical = 16.dp),
                        )
                    } else {
                        for (card in state.list) {
                            PlaylistPickRow(card, enabled = !busy) {
                                if (app != null && !busy) {
                                    busy = true
                                    PlaylistActions.add(app, track, card.kind, card.title, onDone = finish)
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun PlaylistPickRow(card: PlaylistCard, enabled: Boolean, onClick: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .height(64.dp)
            .alpha(if (enabled) 1f else 0.5f)
            .clickable(enabled = enabled, onClick = onClick)
            .padding(horizontal = 20.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Cover(card.coverUrl("100x100"), "${card.uid}:${card.kind}", 48.dp, 8.dp)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            PlText(card.title, PlType.body, maxLines = 1)
            PlText(tracksCount(card.trackCount), PlType.secondary, Pl.text2, maxLines = 1)
        }
    }
}

/** Поле названия нового плейлиста и «Создать». */
@Composable
private fun NewPlaylistField(title: String, onChange: (String) -> Unit, enabled: Boolean, onCreate: () -> Unit) {
    val focus = LocalFocusManager.current
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        BasicTextField(
            value = title,
            onValueChange = { onChange(it.take(PlaylistEdit.MAX_TITLE)) },
            singleLine = true,
            textStyle = PlType.body.copy(color = Pl.text),
            cursorBrush = SolidColor(Pl.accent),
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
            modifier = Modifier.weight(1f),
            decorationBox = { inner ->
                Box(
                    Modifier
                        .fillMaxWidth()
                        .height(48.dp)
                        .clip(CircleShape)
                        .background(Pl.surface2, CircleShape)
                        .border(1.dp, Pl.outline, CircleShape)
                        .padding(horizontal = 18.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (title.isEmpty()) PlText("Название плейлиста", PlType.body, Pl.text3)
                    inner()
                }
            },
        )
        Pill("Создать", kind = PillKind.Primary, height = 44.dp, enabled = enabled, onClick = onCreate)
    }
}
