package ru.plastinka.ui

import android.widget.Toast
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.LocalIndication
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.runtime.Composable
import androidx.compose.runtime.State
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.media3.common.Player
import ru.plastinka.R
import ru.plastinka.data.FckCensor
import ru.plastinka.data.HistoryContext
import ru.plastinka.data.Prefs
import ru.plastinka.data.Track
import ru.plastinka.playback.QualityHolder
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack

/**
 * Вкладка «Волна»: стартовый вид или играющий трек на общем живом фоне. [covered] — поверх открыт
 * полноэкранный плеер: фон и пульсация тогда стоят.
 */
@Composable
fun WaveTab(
    model: AppViewModel,
    player: PlayerController?,
    onOpenPlayer: () -> Unit,
    onOpenSettings: () -> Unit,
    covered: Boolean = false,
) {
    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    val starting by model.waveStarting.collectAsStateWithLifecycle()
    val error by model.waveError.collectAsStateWithLifecycle()
    val track = if (waveScreenShowsTrack(queue, starting, error != null)) queue.currentTrack() else null
    // На стартовом виде трек не передаём: фон цвета акцента, а не чужой обложки.
    val tint = rememberTint(queue, track)
    val playing = player?.playWhenReady?.collectAsStateWithLifecycle()?.value ?: false
    val inPip by Pip.inPip.collectAsStateWithLifecycle()
    val onScreen = LocalTabActive.current && !covered && !inPip
    // Фон один на вкладку: при смене вида он не начинается заново.
    val clock = rememberWaveClock(onScreen && (track == null || playing))
    Box(Modifier.fillMaxSize()) {
        WaveBackdrop(tint, clock, Modifier.matchParentSize())
        if (track != null) {
            WavePlaying(queue, track, tint, player, model, onOpenPlayer, onOpenSettings, foreign = !queue.isWave)
        } else {
            WaveIdle(model, player, onOpenSettings, tint, starting, error, moving = onScreen)
        }
    }
}

/**
 * Показывает ли вкладка «Волна» играющий трек (волну или чужую очередь), а не стартовый вид.
 * Как `screen_for` на десктопе: играет волна — да; не волна — только когда волна не запускается
 * и не в ошибке (пока она грузится, остаётся стартовый вид). Общее условие для `WaveTab` и мини-плеера.
 */
internal fun waveScreenShowsTrack(queue: QueueHolder.State, starting: Boolean, hasError: Boolean): Boolean =
    queue.currentTrack() != null && (queue.isWave || (!starting && !hasError))

/**
 * Подпись источника чужой очереди (как `source_text` на десктопе). Названия берём из контекста
 * очереди; у остальных источников (поиск, «Топ месяца», подборки, история) контекст — `Other` с
 * названием, его и показываем, пустое — «Очередь».
 */
internal fun queueSourceLabel(queue: QueueHolder.State): String = when (val c = queue.context) {
    HistoryContext.Liked -> "Мне нравится"
    is HistoryContext.Album -> "Альбом «${c.title}»"
    is HistoryContext.Playlist -> "Плейлист «${c.title}»"
    is HistoryContext.Artist -> "Исполнитель ${c.name}"
    HistoryContext.Wave -> "Моя волна"
    HistoryContext.History -> "История"
    is HistoryContext.Other -> c.title.ifBlank { "Очередь" }
}

/** Название очереди «Моей волны по треку»: оно же подпись на экране волны и в плеере. */
internal fun waveByTrackTitle(track: Track): String = "Моя волна по треку «${track.displayTitle}»"

/** Подсказка при нажатии на перемешивание в волне (текст десктопа, `ui/library.rs`). */
internal const val WAVE_NO_SHUFFLE_HINT = "В «Моей волне» перемешивания нет"

/**
 * «Назад» доступна, если есть куда: в волне — не на первом треке (как на десктопе, там нечего
 * вернуть), у чужой очереди — всегда (перемотка к началу трека).
 */
internal fun canGoPrevious(foreign: Boolean, current: Int): Boolean = foreign || current > 0

/** Строка «Далее» экрана волны: текст и идёт ли ожидание порции (тогда рядом индикатор). */
internal data class WaveNext(val text: String, val loading: Boolean)

/**
 * Что писать в строке «Далее» (как `wave.rs` на десктопе): ждём порцию — «Загружаем волну…»;
 * есть следующий трек — он; нет, а волна не нашла новых — «пока неизвестно»; иначе «загружаем…».
 */
internal fun waveNextLabel(next: Track?, load: QueueHolder.WaveLoad): WaveNext = when {
    load.waiting -> WaveNext("Загружаем волну…", loading = true)
    next != null -> WaveNext("Далее: ${next.displayTitle} — ${next.artistNames}", loading = false)
    load.blocked -> WaveNext("Далее: пока неизвестно", loading = false)
    else -> WaveNext("Далее: загружаем…", loading = false)
}

/**
 * Сторона обложки, dp: сколько оставляют ширина (поля по 28) и высота за вычетом всего остального
 * ([rest]), но не крупнее 320 и не мельче 120 (дальше экран прокручивается).
 */
internal fun waveCoverSide(width: Float, height: Float, rest: Float): Float =
    minOf(320f, width - 56f, height - rest).coerceAtLeast(120f)

/**
 * Верхний ряд обоих видов: огонёк серии, таблетка настроек или источника по центру, аватар.
 * [label] и [onClose] — для чужой очереди и волны по треку.
 */
@Composable
private fun WaveTopBar(
    model: AppViewModel,
    player: PlayerController?,
    onOpenSettings: () -> Unit,
    modifier: Modifier = Modifier,
    label: String? = null,
    onClose: (() -> Unit)? = null,
) {
    Row(
        modifier.fillMaxWidth().padding(start = PAGE_INSET, end = PAGE_INSET, top = TOP_GAP),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val openRoute = LocalOpenRoute.current
        // Место не уже аватара: без серии таблетка всё равно стоит по центру.
        Box(Modifier.widthIn(min = 36.dp)) {
            // Зазоры даёт сам ряд. Подложка полупрозрачная, чтобы сквозь неё шёл фон волны.
            HeaderStreak(
                fill = Pl.surface1.copy(alpha = WAVE_PLATE_ALPHA),
                trailingGap = 0.dp,
                onOpen = openRoute?.let { open -> { open(CollectionRoute.ListenStats) } },
            )
        }
        Box(Modifier.weight(1f), contentAlignment = Alignment.Center) {
            WaveSettingsButton(model, player, label = label, onClose = onClose)
        }
        Avatar(36.dp, Modifier.clickable(onClick = onOpenSettings))
    }
}

// ---------------------------------------------------------- стартовый вид

/** Круги вокруг Play: радиус, альфа цвета волны и сдвиг фазы пульсации. */
private val WAVE_RINGS = listOf(
    Triple(140.dp, 0.05f, 0.5f),
    Triple(110.dp, 0.08f, 0.25f),
    Triple(80.dp, 0.14f, 0f),
)

/** Масштаб круга: `1 + 0,06 · (0,5 − 0,5 · cos(2π · (фаза + сдвиг)))`, фаза 0…1 за 2,4 с (`PULSE_SCALE` на десктопе). */
private fun waveRingScale(phase: Float, shift: Float): Float =
    1f + 0.06f * (0.5f - 0.5f * kotlin.math.cos(2.0 * Math.PI * (phase + shift)).toFloat())

/** Фаза пульсации; без [moving] анимации нет вовсе, чтобы невидимая вкладка не рисовала кадры. */
@Composable
private fun rememberPulsePhase(moving: Boolean): State<Float> {
    if (!moving) return remember { mutableFloatStateOf(0f) }
    return rememberInfiniteTransition(label = "wavePulse").animateFloat(
        0f,
        1f,
        infiniteRepeatable(tween(2400, easing = LinearEasing)),
        label = "wavePulsePhase",
    )
}

@Composable
private fun WaveIdle(
    model: AppViewModel,
    player: PlayerController?,
    onOpenSettings: () -> Unit,
    tint: Color,
    starting: Boolean,
    error: String?,
    moving: Boolean,
) {
    Column(Modifier.fillMaxSize()) {
        WaveTopBar(model, player, onOpenSettings)
        BoxWithConstraints(Modifier.weight(1f).fillMaxWidth()) {
            // По центру оставшегося места; на низком экране прокручивается.
            Column(
                Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .heightIn(min = maxHeight)
                    .padding(vertical = 16.dp),
                verticalArrangement = Arrangement.Center,
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                if (ru.plastinka.offline.OfflineState.offline) {
                    EmptyState(R.drawable.ic_wave, "Нет сети", "«Моя волна» без сети не играет") {
                        PlButton("Перемешать скачанное", height = 44.dp, icon = R.drawable.ic_shuffle) {
                            player?.playList(ru.plastinka.offline.OfflineHolder.storedTracks(), "Скачанное", shuffle = true)
                        }
                    }
                } else if (error != null && !starting) {
                    EmptyState(R.drawable.ic_wave, "Не удалось запустить волну", error) {
                        PlButton("Повторить", height = 44.dp, icon = R.drawable.ic_retry) { model.startWave(player) }
                    }
                } else {
                    WaveStart(tint, starting, moving) { model.startWave(player) }
                }
            }
        }
    }
}

/** Пульсирующие круги с Play (или индикатором запуска), название и пояснение. */
@Composable
private fun WaveStart(tint: Color, starting: Boolean, moving: Boolean, onStart: () -> Unit) {
    val pulse = rememberPulsePhase(moving)
    Box(Modifier.size(300.dp), contentAlignment = Alignment.Center) {
        Canvas(Modifier.size(300.dp)) {
            // Фаза читается только здесь: на кадре перерисовываются одни круги.
            val phase = pulse.value
            for ((radius, alpha, shift) in WAVE_RINGS) {
                drawCircle(tint.copy(alpha = alpha), radius = radius.toPx() * waveRingScale(phase, shift))
            }
        }
        if (starting) {
            CircularProgressIndicator(Modifier.size(40.dp), color = Pl.accent, strokeWidth = 3.dp)
        } else {
            PlayButton(96.dp, playing = false, onClick = onStart)
        }
    }
    Spacer(Modifier.height(16.dp))
    PlText("Моя волна", PlType.display, textAlign = TextAlign.Center)
    Spacer(Modifier.height(6.dp))
    PlText(
        if (starting) "Загружаем волну…" else "Бесконечный поток музыки под ваш вкус",
        PlType.secondary,
        Pl.tint(0.78f),
        Modifier.fillMaxWidth().padding(horizontal = 24.dp),
        textAlign = TextAlign.Center,
    )
}

// ------------------------------------------------------------ играющий вид

// Высоты играющего вида: из них считается место, оставшееся обложке.
private val TOP_GAP = 12.dp
private val TOP_BAR_HEIGHT = 36.dp
private val COVER_GAP = 12.dp
private val TITLE_GAP = 12.dp
private val TITLE_HEIGHT = 34.dp
private val ARTISTS_HEIGHT = 22.dp
private val TAGS_GAP = 6.dp
private val TAGS_HEIGHT = 22.dp
private val SEEK_GAP = 4.dp
private val CONTROLS_GAP = 6.dp
private val CONTROLS_HEIGHT = 64.dp
private val NEXT_GAP = 12.dp
private val NEXT_HEIGHT = 16.dp
private val BOTTOM_GAP = 8.dp
private val SPECTRUM_HEIGHT = 56.dp

/** Всё, кроме обложки и спектра. */
private val PLAYING_REST = TOP_GAP + TOP_BAR_HEIGHT + COVER_GAP + TITLE_GAP + TITLE_HEIGHT + ARTISTS_HEIGHT +
    TAGS_GAP + TAGS_HEIGHT + SEEK_GAP + SEEK_HEIGHT + CONTROLS_GAP + CONTROLS_HEIGHT +
    NEXT_GAP + NEXT_HEIGHT + BOTTOM_GAP

@Composable
private fun WavePlaying(
    queue: QueueHolder.State,
    track: Track,
    tint: Color,
    player: PlayerController?,
    model: AppViewModel,
    onOpenPlayer: () -> Unit,
    onOpenSettings: () -> Unit,
    // Играет не волна: как на десктопе — вместо «Не нравится» неактивный значок, перемешивание,
    // обычный цикл повтора, источник очереди и крестик «запустить волну».
    foreign: Boolean,
) {
    val playing = player?.playWhenReady?.collectAsStateWithLifecycle()?.value ?: false
    val buffering = player?.buffering?.collectAsStateWithLifecycle()?.value ?: false
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    // Значение здесь не читаем: его берут дорожка и время, иначе экран перерисовывался бы трижды в секунду.
    val progress = rememberProgress(player, track)
    var grabbed by remember { mutableStateOf(false) }
    // Пока тянут дорожку, всё кроме неё и обложки бледнеет; читается только при отрисовке.
    val fade = rememberGrabFade(grabbed)
    val dim = Modifier.graphicsLayer { alpha = fade.value }
    val next = queue.tracks.getOrNull(queue.current + 1)
    val waveLoad by QueueHolder.waveLoad.collectAsStateWithLifecycle()
    val qualities by QualityHolder.state.collectAsStateWithLifecycle()
    val context = LocalContext.current
    var showSound by remember { mutableStateOf(false) }
    val canPrevious = canGoPrevious(foreign, queue.current)
    // Свайп по обложке: влево — следующий (в волне тот же пропуск, что у кнопки), вправо — предыдущий.
    val coverSwipe = rememberSwipeOffset()
    // Повтор и перемешивание — режимы плеера: те же, что у кнопок в полноэкранном плеере.
    val repeat = player?.repeatMode?.collectAsStateWithLifecycle()?.value ?: Player.REPEAT_MODE_OFF
    val shuffle = player?.shuffle?.collectAsStateWithLifecycle()?.value ?: false
    val coverScale = animateFloatAsState(if (playing) 1f else 0.94f, tween(260), label = "wave-cover-scale")
    // Волна по треку: вместо настроек — «Моя волна по треку «…»» и крестик, что возвращает
    // обычную волну; выбор настроек в листе тоже запускает обычную.
    val byTrack = !foreign && queue.waveSeed != null
    val spectrum = Prefs.visualizer

    BoxWithConstraints(Modifier.fillMaxSize()) {
        val rest = if (spectrum) PLAYING_REST + SPECTRUM_HEIGHT else PLAYING_REST
        val side = waveCoverSide(maxWidth.value, maxHeight.value, rest.value).dp
        // Прокрутка — на случай совсем низкого экрана и крупного шрифта.
        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState())) {
            // Не ниже видимой области: спектр стоит у её низа. Внутри прокрутки высота
            // распорки считается от minHeight, а не от бесконечного максимума.
            Column(
                Modifier.fillMaxWidth().heightIn(min = this@BoxWithConstraints.maxHeight),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                WaveTopBar(
                    model,
                    player,
                    onOpenSettings,
                    dim,
                    label = when {
                        foreign -> queueSourceLabel(queue)
                        byTrack -> queue.title
                        else -> null
                    },
                    // Волна по треку может ещё запускаться: крестик отменяет и этот запуск.
                    onClose = if (foreign || byTrack) ({ model.startWave(player, restart = byTrack) }) else null,
                )
                // Лишняя высота делится поровну: над обложкой и над спектром.
                Spacer(Modifier.height(COVER_GAP))
                Spacer(Modifier.weight(1f))
                Box(
                    // Отсюда вылетает обложка полноэкранного плеера.
                    Modifier
                        .flightSource(LocalCoverFlight.current, FlightFrom.Wave, Radius.bigCover) { coverScale.value }
                        .trackSwipe(
                            coverSwipe,
                            canPrevious = player != null && canPrevious,
                            canNext = player != null,
                            onPrevious = { player?.previous() },
                            onNext = { player?.next() },
                        )
                        .size(side),
                ) {
                    Box(
                        Modifier
                            .graphicsLayer {
                                scaleX = coverScale.value
                                scaleY = coverScale.value
                            }
                            .coverShadow(Radius.bigCover)
                            .clip(RoundedCornerShape(Radius.bigCover))
                            .clickable(onClick = onOpenPlayer),
                    ) {
                        Cover(track.coverUrl("600x600"), track.id, side, Radius.bigCover, fadeMs = COVER_FADE_MS)
                    }
                }
                Spacer(Modifier.height(TITLE_GAP))
                // Не помещается — бегущая строка (пауза 2 с, 40 dp/с), как на экране волны десктопа.
                val links = rememberTrackLinks(track)
                Column(Modifier.fillMaxWidth().then(dim), horizontalAlignment = Alignment.CenterHorizontally) {
                    MarqueeText(
                        track.displayTitle,
                        PlType.playerTitle,
                        Pl.text,
                        Modifier.padding(horizontal = 24.dp).then(links.title),
                        textAlign = TextAlign.Center,
                    )
                    MarqueeText(
                        track.artistNames,
                        PlType.subhead,
                        // Фон под именем яркий: обычный второй цвет на нём терялся бы.
                        Pl.tint(0.78f),
                        Modifier.padding(horizontal = 24.dp).then(links.artists),
                        textAlign = TextAlign.Center,
                    )
                }
                // Метки: качество потока, «ИИ», «Замена». Высота ряда занята всегда, чтобы вёрстка
                // не прыгала, пока качество неизвестно (как в полноэкранном плеере).
                Spacer(Modifier.height(TAGS_GAP))
                Row(
                    Modifier.fillMaxWidth().height(TAGS_HEIGHT).then(dim),
                    horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    qualities[track.id]?.label?.let { QualityBadge(it) { showSound = true } }
                    if (rememberIsAi(track)) AiTag(color = Pl.text)
                    if (FckCensor.hasReplacement(track.id)) ReplacedTag()
                }
                Spacer(Modifier.height(SEEK_GAP))
                SeekSection(
                    { progress.value },
                    player,
                    Modifier.padding(horizontal = 32.dp),
                    onGrab = { grabbed = it != null },
                )
                Spacer(Modifier.height(CONTROLS_GAP))
                // Ряд 3 + Play + 3 в обоих режимах, половины зеркальны: «Не нравится», перемешивание,
                // «Назад», Play, «Вперёд», повтор, «Нравится». Половины равной ширины (weight 1): Play
                // точно по центру. Зоны нажатия 40 dp; на экране 360 dp ряд шириной 328 dp: половина
                // 132 dp, кнопки 3 × 40 + зазор у Play 6 dp, остаётся 6 dp на два промежутка.
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 8.dp).then(dim),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    val zone = RoundedCornerShape(Radius.control)
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Box(
                            Modifier
                                .size(40.dp)
                                .clip(zone)
                                .then(if (foreign) Modifier else Modifier.clickable { model.dislikeWaveTrack(player) }),
                            Alignment.Center,
                        ) {
                            // Вне волны «Не нравится» не работает, как в плеере на десктопе.
                            PlIcon(R.drawable.ic_dislike, 26.dp, if (foreign) Pl.textDisabled else Pl.text2)
                        }
                        Spacer(Modifier.weight(1f))
                        // В волне перемешивания нет: значок приглушён, нажатие только говорит об этом.
                        Box(
                            Modifier
                                .size(40.dp)
                                .clip(zone)
                                .clickable {
                                    if (foreign) {
                                        player?.toggleShuffle()
                                    } else {
                                        Toast.makeText(context.applicationContext, WAVE_NO_SHUFFLE_HINT, Toast.LENGTH_SHORT).show()
                                    }
                                },
                            Alignment.Center,
                        ) {
                            PlIcon(
                                R.drawable.ic_shuffle,
                                24.dp,
                                when {
                                    !foreign -> Pl.textDisabled
                                    shuffle -> Pl.accent
                                    else -> Pl.text2
                                },
                            )
                        }
                        Spacer(Modifier.weight(1f))
                        // На первом треке волны «Назад» неактивна: серая и без нажатия.
                        Box(
                            Modifier
                                .size(40.dp)
                                .clip(zone)
                                .then(if (canPrevious) Modifier.clickable { player?.previous() } else Modifier),
                            Alignment.Center,
                        ) {
                            PlIcon(R.drawable.ic_previous_filled, 32.dp, if (canPrevious) Pl.text else Pl.textDisabled)
                        }
                        Spacer(Modifier.width(6.dp))
                    }
                    WavePlayButton(playing, loading = buffering, onClick = { player?.toggle() })
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.CenterVertically) {
                        Spacer(Modifier.width(6.dp))
                        Box(Modifier.size(40.dp).clip(zone).clickable { player?.next() }, Alignment.Center) {
                            PlIcon(R.drawable.ic_next_filled, 32.dp, Pl.text)
                        }
                        Spacer(Modifier.weight(1f))
                        // Повтор: значок без подписи, как в полноэкранном плеере. В волне «выкл ↔ трек»,
                        // у чужой очереди обычный цикл «выкл → очередь → трек».
                        Box(
                            Modifier
                                .size(40.dp)
                                .clip(zone)
                                .clickable { if (foreign) player?.cycleRepeat() else player?.toggleWaveRepeat() },
                            Alignment.Center,
                        ) {
                            PlIcon(
                                if (repeat == Player.REPEAT_MODE_ONE) R.drawable.ic_repeat_one else R.drawable.ic_repeat,
                                24.dp,
                                if (repeat != Player.REPEAT_MODE_OFF) Pl.accent else Pl.text2,
                            )
                        }
                        Spacer(Modifier.weight(1f))
                        HeartButton(liked.contains(track.id), { model.toggleLike(track) }, 26.dp, Modifier.size(40.dp))
                    }
                }
                // «Далее»: место под строку занято всегда, чтобы экран не прыгал, когда придёт порция.
                Spacer(Modifier.height(NEXT_GAP))
                Box(Modifier.fillMaxWidth().height(NEXT_HEIGHT).then(dim), contentAlignment = Alignment.Center) {
                    // У чужой очереди строки «Далее» нет (как на десктопе): порядок зависит от перемешивания.
                    if (!foreign) {
                        val label = waveNextLabel(next, waveLoad)
                        Row(
                            Modifier.padding(horizontal = 24.dp),
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            if (label.loading) {
                                CircularProgressIndicator(Modifier.size(12.dp), color = Pl.text3, strokeWidth = 1.5.dp)
                            }
                            PlText(
                                label.text,
                                PlType.caption,
                                Pl.text3,
                                Modifier.weight(1f, fill = false),
                                textAlign = TextAlign.Center,
                                maxLines = 1,
                            )
                        }
                    }
                }
                Spacer(Modifier.height(BOTTOM_GAP))
                Spacer(Modifier.weight(1f))
                // Визуализатор выключен — места под спектр нет, оно достаётся обложке.
                if (spectrum) {
                    SpectrumBars(tint.copy(alpha = 0.42f), Modifier.fillMaxWidth().height(SPECTRUM_HEIGHT))
                }
            }
        }
    }
    if (showSound) SoundSheet(onDismiss = { showSound = false })
}

/** Play экрана волны: без заливки, только значок акцентом; при ожидании сети вокруг него ободок. */
@Composable
private fun WavePlayButton(playing: Boolean, loading: Boolean, onClick: () -> Unit) {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val scale = animateFloatAsState(if (pressed) 0.94f else 1f, tween(120), label = "wave-play-press")
    val color = Pl.accentText
    Box(
        Modifier
            .size(CONTROLS_HEIGHT)
            .graphicsLayer {
                scaleX = scale.value
                scaleY = scale.value
            }
            .clip(CircleShape)
            .clickable(interactionSource = source, indication = LocalIndication.current, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        PlayGlyph(playing, 40.dp, color)
        if (loading) CircularProgressIndicator(Modifier.size(58.dp), color = color, strokeWidth = 2.dp)
    }
}
