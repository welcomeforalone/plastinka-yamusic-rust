package ru.plastinka.ui

import androidx.annotation.DrawableRes
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.SideEffect
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.text.BasicText
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import kotlin.math.abs
import kotlin.math.roundToInt
import kotlinx.coroutines.flow.collectLatest
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import ru.plastinka.Diagnostics
import ru.plastinka.R
import ru.plastinka.data.Prefs
import ru.plastinka.playback.PlaybackService
import ru.plastinka.playback.QueueHolder
import ru.plastinka.playback.currentTrack
import ru.plastinka.playback.shouldRestoreOnOpen

/**
 * Корневой экран. Порядок строгий: вход, затем ворота подписки (правило 2),
 * и только после них музыка и плеер.
 */
@Composable
fun RootScreen(
    loggedIn: Boolean,
    login: LoginUi,
    library: LibraryUi,
    avatarUrl: String?,
    model: AppViewModel,
) {
    // Выход из аккаунта или пропавший Плюс закрывают окно PiP: показывать в нём нечего.
    val context = LocalContext.current
    val inPip by Pip.inPip.collectAsStateWithLifecycle()
    val allowed = loggedIn && library.account?.hasPlus == true
    LaunchedEffect(inPip, allowed) {
        if (inPip && !allowed) (context as? android.app.Activity)?.let(Pip::close)
    }
    if (!loggedIn) {
        LoginScreen(login, onLogin = model::startLogin, onRetrySave = model::retrySaveToken)
        return
    }

    val account = library.account
    when {
        account != null && account.hasPlus -> {
            // Аватар и буква-запас во всех местах основного интерфейса.
            val letter = account.displayName.firstOrNull()?.uppercase().orEmpty()
            androidx.compose.runtime.CompositionLocalProvider(
                LocalAvatar provides AvatarInfo(avatarUrl, letter),
            ) { MainScreen(library, model) }
        }
        account != null -> SubscriptionRequiredScreen(
            account = account,
            checking = library.loading,
            onRecheck = model::loadLibrary,
            onLogout = model::logout,
        )
        // Ошибка запроса статуса не считается подпиской.
        library.error != null -> SubscriptionErrorScreen(
            error = library.error,
            onRetry = model::loadLibrary,
            onLogout = model::logout,
        )
        else -> SubscriptionCheckingScreen()
    }
}

/**
 * Обычное открытие приложения: последний трек встаёт в плеер на паузе (без звука), Play продолжит с
 * той же секунды. Контроллер подключён, значит служба уже создана и `instance` задан. Подписку
 * проверил экран входа, поэтому повторного запроса статуса нет (правило 2). Главный поток.
 */
private fun restoreLastTrackOnOpen(built: PlayerController) {
    val queueEmpty = QueueHolder.state.value.tracks.isEmpty()
    val slave = ru.plastinka.sync.SyncPlayBridge.ui.value.role == ru.plastinka.sync.PlayRole.Slave
    if (!shouldRestoreOnOpen(built.controller.mediaItemCount, queueEmpty, slave)) return
    val service = PlaybackService.instance
    if (service == null) {
        Diagnostics.event("восстановление при открытии: служба недоступна")
        return
    }
    service.restoreLastQueue(play = false)
}

/** Основной интерфейс: создаётся только при подтверждённом Плюсе. */
@Composable
private fun MainScreen(library: LibraryUi, model: AppViewModel) {
    val context = LocalContext.current
    var player by remember { mutableStateOf<PlayerController?>(null) }
    // Плеер строится только здесь, а при уходе с экрана (выход, ошибка
    // проверки) воспроизведение останавливается и плеер освобождается.
    val alive = remember { booleanArrayOf(true) }
    LaunchedEffect(Unit) {
        PlayerController.build(context) { built ->
            if (alive[0]) {
                player = built
                if (built != null) restoreLastTrackOnOpen(built)
            } else {
                built?.stopAndRelease()
            }
        }
    }
    val currentPlayer by rememberUpdatedState(player)
    // «Что нового» один раз после обновления (файл читается не на главном потоке).
    var whatsNew by remember { mutableStateOf<ru.plastinka.data.Changelog.Release?>(null) }
    LaunchedEffect(Unit) {
        whatsNew = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { pendingWhatsNew(context) }
    }
    whatsNew?.let { release -> WhatsNewDialog(release) { whatsNew = null } }
    androidx.compose.runtime.DisposableEffect(Unit) {
        onDispose {
            alive[0] = false
            // Активность закрывается или пересоздаётся (поворот, «назад», система
            // забрала память): музыка играет дальше в сервисе, отпускаем только
            // контроллер. Останавливаем звук, лишь когда закрылись ворота при
            // живой активности: выход из аккаунта или пропавшая подписка.
            val activity = context as? android.app.Activity
            val leavingApp = activity == null || activity.isChangingConfigurations ||
                activity.isFinishing || activity.isDestroyed
            if (leavingApp) currentPlayer?.release() else currentPlayer?.stopAndRelease()
        }
    }

    val queue by QueueHolder.state.collectAsStateWithLifecycle()
    var showPlayer by remember { mutableStateOf(false) }
    // «Показать текст песни» из меню трека: плеер открывается сразу с текстом.
    var lyricsPending by remember { mutableStateOf(false) }
    val hasTrack = queue.currentTrack() != null
    // Очередь опустела: полноэкранный плеер закрывается, а не остаётся пустым слоем.
    LaunchedEffect(hasTrack) { if (!hasTrack) showPlayer = false }
    var tab by rememberSaveable { mutableIntStateOf(0) }
    // Вкладки листаются свайпом; `tab` — устоявшаяся страница (по ней прячется мини-плеер).
    val pagerState = rememberPagerState(initialPage = tab) { NAV_ITEMS.size }
    // Ключ появления страницы растёт при выборе вкладки меню или кодом, но не при свайпе:
    // после свайпа `PageAppear` второй раз не играет.
    var appearKey by remember { mutableIntStateOf(0) }
    val selectTab = { target: Int ->
        if (target != tab) {
            appearKey += 1
            tab = target
        }
    }
    // Нажатие в меню переключает сразу, без пролёта через промежуточные вкладки.
    LaunchedEffect(tab) {
        if (pagerState.currentPage != tab) pagerState.scrollToPage(tab)
    }
    // Свайп закончен: новая вкладка становится выбранной.
    LaunchedEffect(pagerState) {
        snapshotFlow { pagerState.settledPage }.collect { page -> if (page != tab) tab = page }
    }
    // «Настройки» при возвращении открываются с главного экрана: после ухода меняем ключ
    // состояния, и сохранённый подэкран не восстанавливается.
    var settingsEpoch by remember { mutableIntStateOf(0) }
    LaunchedEffect(pagerState) {
        snapshotFlow { pagerState.settledPage }.collect { page -> if (page != 3) settingsEpoch += 1 }
    }
    // Стек экранов «Поиска» и «Коллекции» (и прокрутка в них) переживает уход на другую
    // вкладку: без держателя `rememberSaveable` внутри вкладки сбрасывается при её смене.
    // «Волна» и «Настройки» открываются как раньше, с главного экрана.
    val tabStates = rememberSaveableStateHolder()
    // Запрос «открыть маршрут» из плеера: вкладка кладёт маршрут на стек и сбрасывает запрос.
    var routeRequest by remember { mutableStateOf<RouteRequest?>(null) }
    var routeSeq by remember { mutableIntStateOf(0) }
    val liked by QueueHolder.likedIds.collectAsStateWithLifecycle()
    val playing = player?.playWhenReady?.collectAsStateWithLifecycle()?.value ?: false
    val likedNow = queue.currentTrack()?.let { liked.contains(it.id) } ?: false
    // Один опрос позиции на все строки и мини-плеер. Значение читается только внутри лямбды
    // (в фазе рисования), иначе весь экран перерисовывался бы трижды в секунду.
    val progress = rememberProgress(player, queue.currentTrack())
    val played = remember(progress) { { progress.value.fraction } }

    // Мини-плеер PiP: только с треком (а значит, после проверки Плюса).
    val activity = context as? android.app.Activity
    val pipSupported = activity != null && Pip.isSupported(context)
    androidx.compose.runtime.DisposableEffect(hasTrack) {
        Pip.ready = hasTrack
        onDispose { Pip.ready = false }
    }
    // Кнопки окна идут в тот же плеер и те же действия, что и кнопки приложения;
    // «Следующий» в волне — тот же пропуск, что в нижнем плеере.
    androidx.compose.runtime.DisposableEffect(player) {
        Pip.handler = { action ->
            when (action) {
                Pip.ACTION_PREVIOUS -> player?.previous()
                Pip.ACTION_TOGGLE -> player?.toggle()
                Pip.ACTION_NEXT -> player?.next()
                Pip.ACTION_LIKE -> QueueHolder.state.value.currentTrack()?.let(model::toggleLike)
            }
        }
        onDispose { Pip.handler = null }
    }
    // Кнопки окна и параметры обновляются при смене трека, паузе и лайке.
    LaunchedEffect(queue.currentTrack()?.id, playing, likedNow, hasTrack, Prefs.pipAutoEnter) {
        if (activity != null && hasTrack) Pip.update(activity, playing, likedNow)
    }

    // Переход из любого места (плеер, мини-плеер, строки треков): как на десктопе,
    // страница открывается, полноэкранный плеер сворачивается.
    val openRoute = { route: CollectionRoute ->
        val target = tabForRouteOpen(tab)
        routeSeq += 1
        routeRequest = RouteRequest(route, target, routeSeq)
        selectTab(target)
        showPlayer = false
    }
    // Полноэкранный плеер открывается полётом обложки; он в композиции, пока виден хоть краем.
    val flight = rememberCoverFlight()
    val playerShown = showPlayer && hasTrack
    LaunchedEffect(playerShown) { flight.settle(playerShown) }
    // На вкладке «Волна» мини-плеер заменяет сам экран волны, когда он показывает трек:
    // тогда и обложка вылетает из него.
    val waveStarting by model.waveStarting.collectAsStateWithLifecycle()
    val waveError by model.waveError.collectAsStateWithLifecycle()
    val onWave = tab == 0 && waveScreenShowsTrack(queue, waveStarting, waveError != null)
    SideEffect { flight.from = if (onWave) FlightFrom.Wave else FlightFrom.Mini }
    androidx.compose.runtime.CompositionLocalProvider(
        LocalCoverFlight provides flight,
        LocalOpenRoute provides openRoute,
        LocalAppModel provides model,
        LocalPlayed provides played,
        LocalOpenCurrentLyrics provides {
            lyricsPending = true
            showPlayer = true
        },
    ) {
        // Появление по нажатию в меню: один аниматор на весь пейджер, ставится внутри островов.
        val appear = rememberPageAppear(appearKey)
        Box(Modifier.fillMaxSize().background(Pl.bg)) {
            Column(Modifier.fillMaxSize()) {
                // Каждая вкладка — свой остров, при свайпе они едут целиком.
                HorizontalPager(
                    state = pagerState,
                    beyondViewportPageCount = 0,
                    contentPadding = PaddingValues(horizontal = ISLAND_GAP),
                    pageSpacing = ISLAND_GAP,
                    // Горизонтальные списки, перемотка, ползунки и обложки забирают свои жесты сами.
                    modifier = Modifier.weight(1f).fillMaxWidth().statusBarsPadding(),
                ) { page ->
                    Box(Modifier.fillMaxSize().island(Pl.surface1)) {
                        Box(Modifier.fillMaxSize().then(appear)) {
                            androidx.compose.runtime.CompositionLocalProvider(
                                LocalTabActive provides (page == pagerState.settledPage),
                            ) {
                                when (page) {
                                    0 -> WaveTab(
                                        model,
                                        player,
                                        onOpenPlayer = { showPlayer = true },
                                        onOpenSettings = { selectTab(3) },
                                        covered = showPlayer,
                                    )
                                    1 -> tabStates.SaveableStateProvider(1) {
                                        SearchTab(
                                            model,
                                            player,
                                            request = routeRequest?.takeIf { it.tab == 1 },
                                            onRequestHandled = { routeRequest = null },
                                        )
                                    }
                                    2 -> tabStates.SaveableStateProvider(2) {
                                        CollectionTab(
                                            library,
                                            model,
                                            player,
                                            onOpenSettings = { selectTab(3) },
                                            request = routeRequest?.takeIf { it.tab == 2 },
                                            onRequestHandled = { routeRequest = null },
                                        )
                                    }
                                    else -> androidx.compose.runtime.key(settingsEpoch) { SettingsScreen(library, model) }
                                }
                            }
                        }
                    }
                }
                // Мини-плеер над нижним меню. Под полноэкранным плеером его не прячем:
                // плеер закрывает всё окно, а список под ним не должен менять высоту.
                queue.currentTrack()?.let { track ->
                    AnimatedVisibility(visible = !onWave) {
                        MiniPlayer(
                            track = track,
                            player = player,
                            liked = liked.contains(track.id),
                            onLike = { model.toggleLike(track) },
                            onOpen = { showPlayer = true },
                        )
                    }
                }
                if (ru.plastinka.offline.OfflineState.offline) {
                    PlText(
                        "Нет сети: играют скачанные треки",
                        PlType.caption,
                        Pl.text2,
                        Modifier
                            .fillMaxWidth()
                            .padding(horizontal = ISLAND_GAP, vertical = 2.dp)
                            .island(Pl.surface2, Radius.card)
                            .clickable {
                                // Всегда в «Коллекцию»: там скачанное.
                                routeSeq += 1
                                routeRequest = RouteRequest(CollectionRoute.Downloaded, 2, routeSeq)
                                selectTab(2)
                                showPlayer = false
                            }
                            .padding(horizontal = 12.dp, vertical = 6.dp),
                        textAlign = androidx.compose.ui.text.style.TextAlign.Center,
                    )
                }
                BottomNav(
                    // Положение подсветки: страница плюс доля свайпа, читается только при отрисовке.
                    rawPosition = { pagerState.currentPage + pagerState.currentPageOffsetFraction },
                    onSelect = selectTab,
                )
            }
            if (playerShown || flight.visible) {
                // Фон плеера — затемнённая обложка, поэтому он тёмный при любой теме окна.
                PlDarkScope {
                    FullPlayer(
                        queue = queue,
                        player = player,
                        model = model,
                        flight = flight,
                        onClose = { showPlayer = false },
                        lyricsPending = lyricsPending,
                        onLyricsShown = { lyricsPending = false },
                        backEnabled = playerShown,
                        onMiniPlayer = if (pipSupported) {
                            { Pip.enter(activity, playing, likedNow) }
                        } else {
                            null
                        },
                        onOpenSyncSettings = {
                            showPlayer = false
                            selectTab(3)
                        },
                    )
                }
            }
            // Код сопряжения показывается поверх любого экрана, и для входящего подключения тоже.
            SyncPairingDialog()
            // В режиме PiP вместо интерфейса — компактный мини-плеер. Основной экран под ним
            // остаётся в композиции, чтобы выбранная вкладка и плеер сохранились до возврата.
            val inPip by Pip.inPip.collectAsStateWithLifecycle()
            if (inPip) queue.currentTrack()?.let { PlDarkScope { PipScreen(it, player) } }
        }
    }
}

private class NavItem(val label: String, @DrawableRes val icon: Int)

private val NAV_ITEMS = listOf(
    NavItem("Волна", R.drawable.ic_wave),
    NavItem("Поиск", R.drawable.ic_search),
    NavItem("Коллекция", R.drawable.ic_collection),
    NavItem("Настройки", R.drawable.ic_settings),
)

/** Разница положения, после которой изменение считается прыжком (нажатие), а не движением пальца. */
private const val HIGHLIGHT_JUMP_THRESHOLD = 0.6f

/** Подсветка на ходу вытягивается по ширине максимум на столько (доля своей ширины). */
private const val HIGHLIGHT_STRETCH = 0.25f

private val HIGHLIGHT_MAX_WIDTH = 104.dp
private val NAV_ITEM_HEIGHT = 52.dp

/** Состояние переезда подсветки: откуда и куда идёт прыжок (читается только при отрисовке). */
private class HighlightMotion {
    var jumping = false
    var from = 0f
    var to = 0f
}

/**
 * Нижнее меню прямо на базе: одна подсветка под значком и подписью активного пункта.
 * Подсветка едет за пальцем при свайпе вкладок ([rawPosition] — страница плюс доля свайпа),
 * а по нажатию в меню плавно переезжает пружиной. Положение и цвета читаются в фазе
 * отрисовки, меню не перекомпонуется на каждом кадре.
 */
@Composable
private fun BottomNav(rawPosition: () -> Float, onSelect: (Int) -> Unit) {
    val rawNow by rememberUpdatedState(rawPosition)
    val pos = remember { Animatable(rawNow()) }
    val motion = remember { HighlightMotion() }
    LaunchedEffect(Unit) {
        snapshotFlow { rawNow() }.collectLatest { raw ->
            if (abs(raw - pos.targetValue) > HIGHLIGHT_JUMP_THRESHOLD) {
                // Нажатие в меню: пейджер перескочил, подсветка переезжает плавно.
                motion.from = pos.value
                motion.to = raw
                motion.jumping = true
                pos.animateTo(raw, glideSpring())
                motion.jumping = false
            } else {
                // Палец ведёт вкладки: подсветка точно под ним, без отставания.
                motion.jumping = false
                pos.snapTo(raw)
            }
        }
    }
    // Жирная подпись у ближайшего пункта, без смешивания: смешанная жирность дёргает текст.
    val nearest by remember { derivedStateOf { pos.value.roundToInt() } }
    val highlight = Pl.baseSelected
    val activeIcon = Pl.accentText
    val idleIcon = Pl.text2
    val activeText = Pl.text
    val idleText = Pl.text2

    Box(
        Modifier
            .fillMaxWidth()
            .navigationBarsPadding()
            .padding(horizontal = ISLAND_GAP, vertical = 6.dp),
    ) {
        // Одна подсветка на всё меню, под значками и подписями.
        Box(
            Modifier.fillMaxWidth().height(NAV_ITEM_HEIGHT).drawBehind {
                val p = pos.value
                // Чем дальше от пунктов, тем шире: эффект «капли».
                val away = if (motion.jumping) {
                    minOf(abs(p - motion.from), abs(p - motion.to))
                } else {
                    abs(p - p.roundToInt())
                }
                val item = size.width / NAV_ITEMS.size
                val rest = minOf(item - 8.dp.toPx(), HIGHLIGHT_MAX_WIDTH.toPx())
                val width = rest * (1f + HIGHLIGHT_STRETCH * minOf(1f, away * 2f))
                drawRoundRect(
                    highlight,
                    topLeft = Offset((p + 0.5f) * item - width / 2f, 0f),
                    size = Size(width, size.height),
                    cornerRadius = CornerRadius(Radius.card.toPx()),
                )
            },
        )
        Row(Modifier.fillMaxWidth().height(NAV_ITEM_HEIGHT)) {
            NAV_ITEMS.forEachIndexed { index, item ->
                val painter = painterResource(item.icon)
                // Близость положения к пункту: 1 — подсветка точно под ним, 0 — за пункт и дальше.
                val closeness = { (1f - abs(pos.value - index)).coerceIn(0f, 1f) }
                Column(
                    Modifier
                        .weight(1f)
                        .fillMaxHeight()
                        .clickable(
                            interactionSource = remember { MutableInteractionSource() },
                            indication = null,
                        ) { onSelect(index) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(4.dp, Alignment.CenterVertically),
                ) {
                    Box(
                        Modifier.size(22.dp).drawBehind {
                            val tint = lerp(idleIcon, activeIcon, closeness())
                            with(painter) { draw(size, colorFilter = ColorFilter.tint(tint)) }
                        },
                    )
                    BasicText(
                        item.label,
                        style = if (nearest == index) PlType.captionStrong else PlType.caption,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        color = { lerp(idleText, activeText, closeness()) },
                    )
                }
            }
        }
    }
}
