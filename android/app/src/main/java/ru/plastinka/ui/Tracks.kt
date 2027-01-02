package ru.plastinka.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyListScope
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableDoubleStateOf
import androidx.compose.runtime.remember
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import kotlin.math.abs
import kotlin.math.sin
import kotlinx.coroutines.delay
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import ru.plastinka.R
import ru.plastinka.data.FckCensor
import ru.plastinka.data.Relink
import ru.plastinka.offline.OfflineState
import ru.plastinka.data.Track

/** Длительность `м:сс`. */
fun formatDuration(ms: Long): String {
    val total = (ms / 1000).coerceAtLeast(0)
    return "${total / 60}:${(total % 60).toString().padStart(2, '0')}"
}

/** «1 трек / 2 трека / 5 треков». */
fun tracksCount(n: Int): String {
    val mod100 = n % 100
    val mod10 = n % 10
    val word = when {
        mod100 in 11..14 -> "треков"
        mod10 == 1 -> "трек"
        mod10 in 2..4 -> "трека"
        else -> "треков"
    }
    return "$n $word"
}

/** Скорость и сдвиг фазы каждого столбика. */
private val EQ_WAVES = listOf(2.9 to 0.0, 3.9 to 1.1, 2.4 to 2.3)

/** Высоты столбиков на паузе. */
private val EQ_PAUSED = listOf(0.6f, 1f, 0.45f)

/** Высота столбика [index] (доля поля) в момент [seconds]. */
internal fun eqBarHeight(index: Int, seconds: Double): Float {
    val (speed, phase) = EQ_WAVES.getOrNull(index) ?: return 0f
    return (0.3 + 0.7 * abs(sin(seconds * speed + phase))).toFloat()
}

/**
 * Три столбика «играет» в поле 13×16 по центру квадрата [size]: качаются, пока звук идёт, на
 * паузе стоят.
 */
@Composable
fun EqBars(size: Dp, color: Color, animated: Boolean, modifier: Modifier = Modifier) {
    val seconds = remember { mutableDoubleStateOf(0.0) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    // 30 раз в секунду хватает; на паузе и вне экрана кадры не рисуются вовсе.
    LaunchedEffect(animated, lifecycle) {
        if (!animated) return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                seconds.doubleValue = System.nanoTime() / 1e9
                delay(33)
            }
        }
    }
    // Время читается только при отрисовке: перекомпозиции на каждом шаге нет.
    Canvas(modifier.size(size)) {
        val bar = 3.dp.toPx()
        val height = 16.dp.toPx()
        val left = (this.size.width - 13.dp.toPx()) / 2f
        val bottom = (this.size.height + height) / 2f
        EQ_PAUSED.forEachIndexed { index, paused ->
            val h = height * if (animated) eqBarHeight(index, seconds.doubleValue) else paused
            drawRoundRect(
                color,
                topLeft = Offset(left + index * 5.dp.toPx(), bottom - h),
                size = Size(bar, h),
                cornerRadius = CornerRadius(bar / 2f),
            )
        }
    }
}

/**
 * Строка трека: высота 64, обложка 48. `current` — трек очереди, `soundOn` —
 * звук идёт (столбики качаются). У играющей строки снизу дорожка. Недоступный трек
 * нажимается: нажатие решает [playFromList] (копия или подсказка).
 */
@Composable
fun TrackRow(
    track: Track,
    current: Boolean,
    soundOn: Boolean,
    liked: Boolean,
    onClick: () -> Unit,
    onLike: () -> Unit,
    modifier: Modifier = Modifier,
    /** Номер места слева от обложки (топ месяца); `null` — без номера. */
    number: Int? = null,
    /** Мелкая подпись после исполнителей (имя другого устройства в «Истории»); `null` — без подписи. */
    caption: String? = null,
) {
    // Копия недоступного трека: видимые строки просят поиск (`want` сам отсекает лишнее).
    if (!track.available) LaunchedEffect(track.id) { Relink.current?.want(track) }
    val link = trackLink(track)
    val stored = track.id in OfflineState.ids
    // Без сети приглушены все нескачанные; скачанный играет, даже если в каталоге его уже нет.
    val available = if (OfflineState.offline) stored else link != RowLink.Gone || stored
    val playingRow = current && available
    val ai = rememberIsAi(track)
    val links = rememberTrackLinks(track)
    val numberWidth = if (number != null) 28.dp else 0.dp
    Box(
        modifier
            .fillMaxWidth()
            .height(64.dp)
            .rowSurface(playingRow)
            .clickable(onClick = onClick),
    ) {
        Row(
            Modifier.fillMaxSize().padding(horizontal = 10.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (number != null) {
                PlText(
                    number.toString(),
                    PlType.secondary.copy(fontFeatureSettings = "tnum"),
                    Pl.text3,
                    Modifier.width(numberWidth),
                    maxLines = 1,
                )
            }
            Box(Modifier.size(48.dp), contentAlignment = Alignment.Center) {
                Cover(
                    track.artUrl("100x100"),
                    track.id,
                    48.dp,
                    Radius.cover,
                    if (available) Modifier else Modifier.alpha(0.4f),
                )
                if (playingRow) {
                    Box(
                        Modifier
                            .size(48.dp)
                            .clip(RoundedCornerShape(Radius.cover))
                            .background(Color.Black.copy(alpha = 0.5f)),
                    )
                    EqBars(24.dp, Color.White, soundOn)
                }
            }
            Spacer(Modifier.width(12.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                PlText(
                    track.displayTitle,
                    PlType.bodyMedium,
                    when {
                        !available -> Pl.textDisabled
                        current -> Pl.accentText
                        else -> Pl.text
                    },
                    maxLines = 1,
                )
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    if (track.explicit) ExplicitBadge()
                    if (ai) AiTag()
                    if (FckCensor.hasReplacement(track.id)) ReplacedTag()
                    LinkTag(link)
                    if (stored) PlIcon(R.drawable.ic_download, 13.dp, Pl.accentText)
                    PlText(
                        track.artistNames,
                        PlType.secondary,
                        if (available) Pl.text2 else Pl.textDisabled,
                        maxLines = 1,
                        modifier = Modifier.weight(1f, fill = false).then(links.artists),
                    )
                    if (caption != null) {
                        PlText(
                            "· $caption",
                            PlType.caption,
                            Pl.text3,
                            maxLines = 1,
                            modifier = Modifier.widthIn(max = 120.dp),
                        )
                    }
                }
            }
            // Длительность справа от названия. Колонка названия сжимается (weight), длительность и кнопки — нет.
            val durationMs = track.durationMs
            if (durationMs != null) {
                Spacer(Modifier.width(12.dp))
                PlText(
                    formatDuration(durationMs),
                    PlType.caption.copy(fontFeatureSettings = "tnum"),
                    if (available) Pl.text3 else Pl.textDisabled,
                    maxLines = 1,
                )
            }
            // Сердце тихое: акцент только у играющего, пустое — самое бледное.
            Spacer(Modifier.width(6.dp))
            HeartButton(
                liked,
                onLike,
                22.dp,
                Modifier.size(width = 34.dp, height = 48.dp),
                tint = when {
                    !available -> Pl.textDisabled
                    !liked -> Pl.text3
                    playingRow -> Pl.accent
                    else -> Pl.text2
                },
            )
            // «…» есть у каждого трека, в том числе недоступного.
            TrackMoreButton(
                track,
                Modifier.size(width = 32.dp, height = 48.dp),
                iconSize = 20.dp,
                tint = if (available) Pl.text3 else Pl.textDisabled,
            )
        }
        if (playingRow) {
            // Дорожка от начала названия до поля строки.
            ThinRail(
                LocalPlayed.current,
                Modifier.align(Alignment.BottomStart).padding(start = 70.dp + numberWidth, end = 10.dp, bottom = 3.dp),
            )
        }
    }
}

/** Как строка трека показывает доступность (как `Link` в `src/ui/library/copies.rs` на десктопе). */
enum class RowLink {
    /** Доступен или звук даёт FckCensor. */
    Plain,

    /** Недоступен, играет копия из другого релиза. */
    Copy,

    /** Играть нечем: копии нет или поиск ещё не ответил. */
    Gone,
}

/** Состояние строки трека; чтение идёт через снимок Compose: строка перерисуется, когда копия найдётся. */
fun trackLink(track: Track): RowLink = when {
    track.available || FckCensor.hasSound(track.id) -> RowLink.Plain
    Relink.current?.playsItself(track.id) == true -> RowLink.Plain
    Relink.current?.playingCopy(track) != null -> RowLink.Copy
    else -> RowLink.Gone
}

/** Обложка трека, а если её нет — найденной копии (как `art_track`); копия известна целиком только в этом сеансе. */
fun Track.artUrl(size: String): String? =
    coverUrl(size) ?: Relink.current?.let { relink ->
        relink.copyOf(id)?.let { relink.copyTrack(it.id) }?.coverUrl(size)
    }

/** Метка «Копия» акцентом или серая «Недоступен»; у обычного трека её нет. Вид как у [ReplacedTag]. */
@Composable
fun LinkTag(link: RowLink) {
    when (link) {
        RowLink.Plain -> Unit
        RowLink.Copy -> RelinkTag("Копия", Pl.accentText)
        RowLink.Gone -> RelinkTag("Недоступен", Pl.textDisabled)
    }
}

@Composable
fun RelinkTag(text: String, color: Color) {
    val shape = RoundedCornerShape(4.dp)
    Box(
        Modifier
            .height(16.dp)
            .border(1.dp, color.copy(alpha = 0.6f), shape)
            .padding(horizontal = 5.dp),
        contentAlignment = Alignment.Center,
    ) {
        PlText(text, PlType.micro, color, maxLines = 1)
    }
}

/** Значок «E» (explicit): 14 dp, плашка surface4 с радиусом 3 и буква в 9 sp. */
@Composable
fun ExplicitBadge() {
    Box(
        Modifier.size(14.dp).background(Pl.surface4, RoundedCornerShape(3.dp)),
        contentAlignment = Alignment.Center,
    ) {
        PlText("E", PlType.badge, Pl.text2, maxLines = 1)
    }
}

/** Сердце с зоной нажатия не меньше 40 dp. */
@Composable
fun HeartButton(
    liked: Boolean,
    onClick: () -> Unit,
    size: Dp,
    modifier: Modifier = Modifier,
    /** Свой цвет значка (недоступный трек); `null` — обычный: акцент или text2. */
    tint: Color? = null,
) {
    Box(
        modifier
            .size(maxOf(40.dp, size + 12.dp))
            .clip(RoundedCornerShape(Radius.control))
            .clickable(onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        PlIcon(
            if (liked) R.drawable.ic_heart_filled else R.drawable.ic_heart,
            size,
            tint ?: if (liked) Pl.accent else Pl.text2,
        )
    }
}

/** Состояние «что играет»: текущий трек очереди, идёт ли звук и множество лайков. */
class PlayingState(val currentId: String?, val soundOn: Boolean, val liked: Set<String>)

@Composable
fun rememberPlayingState(player: PlayerController?): PlayingState {
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    val soundOn = player?.isPlaying?.collectAsStateWithLifecycle()?.value ?: false
    return PlayingState(queue.currentTrack()?.id, soundOn, liked)
}

/**
 * Строки треков для `LazyColumn`. Недоступные показываются серыми; нажатие
 * идёт через [playFromList]: пауза у играющего, переход в уже собранной очереди,
 * иначе очередь `tracks` с этого трека (недоступные без копии плеер отсеивает сам).
 */
fun LazyListScope.trackItems(
    tracks: List<Track>,
    state: PlayingState,
    player: PlayerController?,
    model: AppViewModel,
    queueTitle: String,
    source: ru.plastinka.data.HistoryContext? = null,
    /** Сколько строк показать; очередь всё равно строится из всего [tracks] (популярные у исполнителя). */
    shown: Int = tracks.size,
) {
    items(shown.coerceIn(0, tracks.size), key = { index -> "$index:${tracks.getOrNull(index)?.id}" }) { index ->
        val playFromList = rememberListPlayer(player)
        tracks.getOrNull(index)?.let { track ->
            TrackRow(
                track,
                current = track.id == state.currentId,
                soundOn = state.soundOn,
                liked = state.liked.contains(track.id),
                onClick = { playFromList(tracks, index, queueTitle, source) },
                onLike = { model.toggleLike(track) },
            )
        }
    }
}
