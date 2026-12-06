package ru.plastinka.sync

import kotlin.math.abs
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import ru.plastinka.data.Track

/** Снимок того, что сейчас делает плеер (без Android: порт отдаёт его из ExoPlayer и `QueueHolder`). */
data class PlayerSnap(
    val track: Track?,
    /** Должно звучать: `playWhenReady`, а не «звук идёт прямо сейчас». */
    val playing: Boolean,
    val positionMs: Long,
    /** Звук ждёт данных. */
    val buffering: Boolean = false,
    val shuffle: Boolean = false,
    /** `off`, `all`, `one`. */
    val repeat: String = "off",
    val wave: Boolean = false,
    /** Следующий трек очереди (для показа). */
    val next: Track? = null,
    /** Сколько раз трек перезапускался повтором («повторять трек»): новый перезапуск — новое `state`. */
    val restarts: Int = 0,
)

/**
 * Что нужно «Слушать вместе» от плеера. Все вызовы — из одного потока (главного). Реализация
 * в [ru.plastinka.playback.PlaybackService] работает с ExoPlayer, в тестах — заглушка.
 */
interface SyncPlayerPort {
    fun snapshot(): PlayerSnap

    /** Ведомый: включить чужой трек с позиции; очередь для показа — [track] и [next]. */
    fun startRemote(track: Track, next: Track?, positionMs: Long, play: Boolean)

    /** Ведомый: тот же трек, другое `next` (только очередь для показа). */
    fun updateNext(track: Track, next: Track?)
    fun setPlayWhenReady(play: Boolean)
    fun seekTo(positionMs: Long)

    /** Скорость воспроизведения (подстройка ведомого; высота тона не меняется). 1,0 — обычная. */
    fun setSpeed(speed: Float)

    /** Ведомый больше не слушает (связь закрыта): убрать из очереди показ чужого `next`. */
    fun dropRemoteQueue(track: Track?)

    /** Ведущий выполняет команду ведомого как свою кнопку: `next`, `previous`, `shuffle`, `repeat`, `dislike`. */
    fun perform(action: String)
    fun toast(text: String)

    /** Пришёл `liked`: только обновить сердце. */
    fun setLike(trackId: String, liked: Boolean)
}

enum class PlayRole { None, Master, Slave }

/** Общее для службы воспроизведения и экранов (один процесс): состояние «вместе» и доступ к логике. */
object SyncPlayBridge {
    val ui = MutableStateFlow(SyncPlayUi())

    /** Роль ведомого: у него режимы shuffle и repeat — мастера, а кнопки идут командами. */
    val isSlave: Boolean get() = ui.value.role == PlayRole.Slave
}

/** Для экранов: роль устройства, имя собеседника и чужие режимы (у ведомого их показываем вместо своих). */
data class SyncPlayUi(
    val role: PlayRole = PlayRole.None,
    val peerName: String? = null,
    val shuffle: Boolean = false,
    val repeat: String = "off",
    val wave: Boolean = false,
    val next: Track? = null,
)

/**
 * Воспроизведение вместе (§4.4, §5): начальный обмен, ведущий и ведомый. Чистая логика без
 * потоков и Android: события подаются в [onEvent], [onPlayerChanged], [onSeek], [onSecond],
 * [onReady] из одного потока. Свои изменения отличаются от применённых по сети сравнением
 * снимка плеера с базой: после применения чужого состояния база обновляется, поэтому поздние
 * асинхронные колбэки плеера ничего не отправляют.
 */
class SyncPlayback(
    private val selfId: String,
    private val port: SyncPlayerPort,
    private val send: (SyncMessage) -> Boolean,
    private val clock: () -> Long,
    private val delayMs: () -> Long = { 0L },
    private val peerNameOf: (PeerInfo) -> String = { it.name },
    /** Куда публиковать состояние для экранов (в приложении — общий [SyncPlayBridge.ui]). */
    private val _ui: MutableStateFlow<SyncPlayUi> = MutableStateFlow(SyncPlayUi()),
    /** Таймер: через `delayMs` вызвать `block` (главный поток); возвращает отмену. */
    private val schedule: (Long, () -> Unit) -> (() -> Unit) = { _, _ -> {} },
) {
    val ui: StateFlow<SyncPlayUi> = _ui.asStateFlow()

    private val counter = RevCounter(selfId)
    private val follower = FollowerSync()

    private var peer: PeerInfo? = null
    private var role: Role? = null
    private var joined = false
    private var linked = false
    private var initialDone = false
    private var awaitingPeerInitial = false
    private var myInitial: SyncState? = null
    private var owner: String? = null
    private var applied: Rev? = null
    private var lastShared: SyncState? = null

    /** Счётчик своих перемоток: растёт, когда пользователь перемотал, но не когда мы применили чужую. */
    private var ownSeeks = 0
    private var pendingRemoteSeeks = 0
    private var pendingSince = 0L
    private var baseline: Baseline? = null
    private var applying = false
    private var takeover = false

    // ---- Фазы ведомого (§5.2). Playing у плеера в «готовимся» и «ждём» — false, а по смыслу играем. ----

    private enum class Phase { None, Stand, Prepare, Wait, Play }

    private var phase = Phase.None
    private var prepKind = FollowerSync.Kind.Start
    private var prepAt = 0L
    private var attempt = 0
    private var waitSince = 0L
    private var plannedAt = 0L
    private var cancelTimer: (() -> Unit)? = null
    private var speed = 1f
    private var lastTick: SyncMessage.Tick? = null
    private var lastTickAt = 0L

    /** Ведущий до обрыва связи (§4.4, восстановление): id, собеседник и время обрыва. */
    private var rememberedOwner: String? = null
    private var rememberedPeer: String? = null
    private var rememberedAt = 0L

    /** Ведущий для начального `state` этой связи (восстановление) или `null`. */
    private var restoredOwner: String? = null

    private data class Baseline(
        val trackId: String?,
        val playing: Boolean,
        val seeks: Int,
        val shuffle: Boolean,
        val repeat: String,
        val wave: Boolean,
        val nextId: String?,
        val restarts: Int,
    )

    private fun baselineOf(s: PlayerSnap) = Baseline(s.track?.id, s.playing, ownSeeks, s.shuffle, s.repeat, s.wave, s.next?.id, s.restarts)

    /** Связь готова, обмен завершён, и мы слушаем чужую очередь. */
    val isSlave: Boolean get() = linked && initialDone && owner != null && owner != selfId

    val isLinked: Boolean get() = linked

    // ---- События связи ----

    fun onEvent(e: SyncEvent) {
        when (e) {
            is SyncEvent.Linked -> onLinked(e)
            is SyncEvent.Unlinked -> onUnlinked(e)
            is SyncEvent.Message -> onMessage(e.msg)
            is SyncEvent.Paired -> Unit
        }
    }

    /** Связь уже была готова до подписки (служба воспроизведения пересоздана): считаем её восстановленной. */
    fun onAlreadyLinked(peer: PeerInfo, role: Role) = onLinked(SyncEvent.Linked(peer, role, join = false))

    private fun onLinked(e: SyncEvent.Linked) {
        peer = e.peer
        role = e.role
        joined = e.join && e.role == Role.Initiator
        linked = true
        initialDone = false
        owner = null
        applied = null
        lastShared = null
        resetFollower()
        // Восстановление (без `join`, тот же собеседник, не позже 10 минут): ведущий прежний.
        restoredOwner = if (!e.join && rememberedPeer == e.peer.id && clock() - rememberedAt <= RESTORE_WINDOW_MS) {
            rememberedOwner
        } else {
            null
        }
        rememberedOwner = null
        publish()
        sendInitial()
    }

    private fun onUnlinked(e: SyncEvent.Unlinked) {
        val wasSlave = isSlave
        // Оборвалась сама: ведущего помним для восстановления; «Отключить» и выход — забываем.
        if (e.dropped && !e.selfInitiated) {
            rememberedOwner = owner
            rememberedPeer = e.peer.id
            rememberedAt = clock()
        } else {
            rememberedOwner = null
        }
        linked = false
        initialDone = false
        awaitingPeerInitial = false
        owner = null
        applied = null
        lastShared = null
        myInitial = null
        takeover = false
        // Ведомый, ждавший включения, доигрывает как свой: включаем сразу.
        resetFollower(playNow = wasSlave)
        port.toast(e.text)
        if (wasSlave) port.dropRemoteQueue(port.snapshot().track)
        baseline = baselineOf(snap())
        publish()
    }

    private fun onMessage(m: SyncMessage) {
        if (!linked) return
        when (m) {
            is SyncMessage.State -> onState(m.state)
            is SyncMessage.Tick -> onTick(m)
            is SyncMessage.Command -> if (initialDone && owner == selfId) port.perform(m.action)
            is SyncMessage.Liked -> port.setLike(m.track, m.liked)
            else -> Unit
        }
    }

    // ---- Начальный обмен (§4.4) ----

    private fun sendInitial() {
        val snap = snap()
        val st = SyncState(
            rev = counter.current,
            by = selfId,
            owner = restoredOwner ?: selfId,
            track = snap.track,
            playing = snap.playing,
            positionMs = snap.positionMs,
            at = clock(),
            next = snap.next,
            shuffle = snap.shuffle,
            repeat = snap.repeat,
            wave = snap.wave,
            initial = true,
            join = joined,
        )
        myInitial = st
        awaitingPeerInitial = true
        send(SyncMessage.State(st))
    }

    private fun onInitial(remote: SyncState) {
        // Чужое начальное состояние без нашего (служба пересоздана у одной стороны): ответить своим.
        if (!awaitingPeerInitial) sendInitial()
        awaitingPeerInitial = false
        val local = myInitial ?: return
        val myRole = role ?: return
        counter.observe(maxOf(local.rev, remote.rev))
        applying = true
        try {
            when (SyncLogic.chooseInitial(local, remote, myRole)) {
                InitialChoice.Local -> {
                    resetFollower()
                    owner = selfId
                    applied = Rev(local.rev, local.by)
                    lastShared = local
                }
                InitialChoice.Remote -> {
                    applied = Rev(remote.rev, remote.by)
                    lastShared = remote
                    initialDone = true
                    applyAsSlave(remote)
                }
                InitialChoice.None -> {
                    resetFollower()
                    owner = null
                    applied = null
                }
            }
            initialDone = true
            baseline = baselineOf(snap())
        } finally {
            applying = false
        }
        publish()
    }

    // ---- Входящие состояния ----

    private fun onState(st: SyncState) {
        if (st.initial) {
            onInitial(st)
            return
        }
        if (!initialDone) return
        val incoming = Rev(st.rev, st.by)
        val newer = counter.isNewer(incoming, applied)
        counter.observe(st.rev)
        if (!newer) return
        applied = incoming
        lastShared = st
        applying = true
        try {
            if (st.owner == selfId) applyAsMaster(st) else applyAsSlave(st)
            baseline = baselineOf(snap())
        } finally {
            applying = false
        }
        publish()
    }

    /** Состояние ведомого (пауза, перемотка) у ведущего: применить, если расхождение больше порога. */
    private fun applyAsMaster(st: SyncState) {
        owner = selfId
        resetFollower()
        val snap = port.snapshot()
        if (st.track?.id != snap.track?.id) return
        if (snap.playing != st.playing) port.setPlayWhenReady(st.playing)
        val target = targetPosition(st, withDelay = false)
        if (SyncLogic.needsSeek(snap.positionMs, target)) remoteSeek(target)
    }

    private fun applyAsSlave(st: SyncState) {
        owner = st.owner
        val track = st.track
        val real = port.snapshot()
        if (track == null) {
            resetFollower()
            if (real.playing) port.setPlayWhenReady(false)
            return
        }
        val target = targetPosition(st, withDelay = true)
        if (real.track?.id != track.id) {
            if (st.playing) {
                // Готовимся на паузе с запасом: пока грузится поток, ведущий уходит вперёд.
                port.startRemote(track, st.next, target + follower.leadMs(FollowerSync.Kind.Start), false)
                enterPrepare(FollowerSync.Kind.Start)
            } else {
                standBy()
                port.startRemote(track, st.next, target, false)
            }
            return
        }
        if (real.next?.id != st.next?.id) port.updateNext(track, st.next)
        if (!st.playing) {
            standBy()
            if (real.playing) port.setPlayWhenReady(false)
            if (SyncLogic.needsSeek(real.positionMs, target)) remoteSeek(target)
            return
        }
        val own = real.positionMs
        when (phase) {
            Phase.Prepare -> realign(target)
            Phase.Wait -> {
                val wait = own - target
                if (wait < 0 || wait > FollowerSync.START_LEAD_MAX_MS) realign(target) else planWait(wait)
            }
            Phase.Play -> {
                val drift = own - target
                if (!real.playing || abs(drift) > FollowerSync.HARD_SEEK_MS) {
                    realign(target)
                } else {
                    setSpeed(follower.speedNow(drift))
                }
            }
            else -> {
                val drift = own - target
                if (real.playing && abs(drift) <= FollowerSync.HARD_SEEK_MS) {
                    // Связь восстановилась, а тот же трек уже играет: без паузы, догоняем скоростью.
                    phase = Phase.Play
                    follower.noteAligned(clock())
                    setSpeed(follower.speedNow(drift))
                } else {
                    realign(target)
                }
            }
        }
    }

    // ---- Фазы ведомого ----

    private fun waiting() = phase == Phase.Prepare || phase == Phase.Wait

    /** Снимок плеера; в «готовимся» и «ждём» ведомый по смыслу играет. */
    private fun snap(): PlayerSnap {
        val s = port.snapshot()
        return if (waiting()) s.copy(playing = true) else s
    }

    private fun cancelWait() {
        cancelTimer?.invoke()
        cancelTimer = null
    }

    private fun setSpeed(value: Float) {
        if (value == speed) return
        speed = value
        port.setSpeed(value)
    }

    /** Ведомый больше не ведомый (или связи нет): таймер отменён, скорость 1,0. */
    private fun resetFollower(playNow: Boolean = false) {
        val wasWaiting = waiting()
        cancelWait()
        phase = Phase.None
        follower.reset()
        lastTick = null
        setSpeed(1f)
        if (wasWaiting && playNow) quiet { port.setPlayWhenReady(true) }
    }

    /** Освободить ресурсы при остановке службы воспроизведения. */
    fun release() = resetFollower()

    private fun standBy() {
        cancelWait()
        phase = Phase.Stand
        follower.noteAligned(clock())
        setSpeed(1f)
    }

    private fun enterPrepare(kind: FollowerSync.Kind) {
        cancelWait()
        phase = Phase.Prepare
        prepKind = kind
        prepAt = clock()
        attempt = 0
        follower.noteAligned(prepAt)
        setSpeed(1f)
    }

    /** Выровнять: пауза, перемотка на `цель + запас`, готовимся заново. */
    private fun realign(target: Long) {
        cancelWait()
        if (port.snapshot().playing) port.setPlayWhenReady(false)
        remoteSeek(target + follower.leadMs(FollowerSync.Kind.Seek))
        enterPrepare(FollowerSync.Kind.Seek)
    }

    private fun startPlaying() {
        cancelWait()
        phase = Phase.Play
        follower.noteAligned(clock())
        quiet { port.setPlayWhenReady(true) }
    }

    /** Включить звук через [waitMs] (0 и меньше — сразу). */
    private fun planWait(waitMs: Long) {
        cancelWait()
        if (waitMs <= 0) {
            startPlaying()
            return
        }
        plannedAt = clock() + waitMs
        cancelTimer = schedule(waitMs) {
            cancelTimer = null
            if (phase == Phase.Wait) startPlaying()
        }
    }

    private fun tickTarget(t: SyncMessage.Tick): Long =
        SyncLogic.positionNow(t.positionMs, t.at, true, 0L, clock(), delayMs())

    /** Цель сейчас: по свежему `tick` без буферизации, иначе по последнему `state`. */
    private fun currentTarget(): Long {
        val t = lastTick
        if (t != null && t.rev == applied?.rev && !t.buffering) return tickTarget(t)
        val st = lastShared ?: return 0L
        return targetPosition(st, withDelay = true)
    }

    /** Ведущий сам буферизуется: его позиция стоит, время включения не назначаем. */
    private fun masterBuffering(): Boolean {
        val t = lastTick ?: return false
        return t.rev == applied?.rev && t.buffering && clock() - lastTickAt < NO_TICK_MS
    }

    /** Плеер дошёл до `STATE_READY` в фазе «готовимся». */
    private fun followerReady() {
        if (phase != Phase.Prepare) return
        val now = clock()
        follower.noteLead(prepKind, now - prepAt)
        if (masterBuffering()) {
            phase = Phase.Wait
            waitSince = now
            return
        }
        val wait = port.snapshot().positionMs - currentTarget()
        when (val action = follower.decideReady(prepKind, wait, attempt)) {
            is ReadyAction.PlayAfter -> {
                phase = Phase.Wait
                waitSince = now
                planWait(action.waitMs)
            }
            ReadyAction.Retry -> {
                attempt++
                prepAt = now
                quiet { remoteSeek(currentTarget() + follower.leadMs(prepKind)) }
            }
            ReadyAction.PlayNow -> startPlaying()
        }
    }

    /** `tick` в фазе «ждём»: пересчитать время включения. */
    private fun replanFromTick(t: SyncMessage.Tick) {
        if (t.buffering) {
            // Ведущий буферизуется: время включения снимаем, ждём `tick` без буферизации.
            cancelWait()
            return
        }
        val wait = port.snapshot().positionMs - tickTarget(t)
        if (wait <= 0) {
            startPlaying()
        } else if (cancelTimer == null || abs(clock() + wait - plannedAt) > REPLAN_TOLERANCE_MS) {
            planWait(wait)
        }
    }

    private fun targetPosition(st: SyncState, withDelay: Boolean): Long =
        // `at` уже в своих часах, смещение 0.
        SyncLogic.positionNow(st.positionMs, st.at, st.playing, 0L, clock(), if (withDelay && st.playing) delayMs() else 0L)

    private fun remoteSeek(positionMs: Long) {
        pendingRemoteSeeks++
        pendingSince = clock()
        port.seekTo(positionMs)
    }

    // ---- Подстройка по tick (§5.2) ----

    private fun onTick(t: SyncMessage.Tick) {
        if (!isSlave) return
        val rev = applied?.rev ?: return
        if (t.rev != rev) return
        // Ведомый мог сам перейти на следующий трек: старые `tick` ведущего к нему не относятся.
        if (port.snapshot().track?.id != lastShared?.track?.id) return
        val now = clock()
        lastTick = t
        lastTickAt = now
        when (phase) {
            Phase.Wait -> replanFromTick(t)
            Phase.Play -> {
                val own = port.snapshot()
                if (!own.playing) return
                val drift = own.positionMs - tickTarget(t)
                when (val d = follower.onTick(drift, now, t.buffering || own.buffering)) {
                    TickDecision.Keep -> Unit
                    is TickDecision.Speed -> setSpeed(d.value)
                    TickDecision.Align -> quiet { realign(tickTarget(t)) }
                }
            }
            else -> Unit
        }
    }

    // ---- Свои изменения ----

    /** Перемотка на плеере (причина SEEK): пользователь или мы сами? Свои чужие перемотки отсеиваются по счётчику. */
    fun onSeek() {
        var own = false
        if (pendingRemoteSeeks > 0 && clock() - pendingSince < PENDING_SEEK_MS) {
            pendingRemoteSeeks--
        } else {
            pendingRemoteSeeks = 0
            ownSeeks++
            own = true
        }
        onPlayerChanged()
        if (own && isSlave) {
            // Пользователь перемотал: ожидание отменяем (играем с его позиции), подстройка начинается заново.
            if (waiting()) startPlaying() else follower.noteAligned(clock())
        }
    }

    /**
     * Play пользователя (экран, шторка, медиакнопки): в «готовимся» и «ждём» включить сразу.
     * `true` — обработано, плееру команду не передавать.
     */
    fun onUserPlay(): Boolean {
        if (!isSlave || !waiting()) return false
        startPlaying()
        return true
    }

    /**
     * Пауза пользователя в «готовимся» и «ждём»: ожидание отменяется, уходит `state` с паузой на
     * позиции ведущего сейчас. `true` — обработано.
     */
    fun onUserPause(): Boolean {
        if (!isSlave || !waiting()) return false
        val position = currentTarget()
        cancelWait()
        phase = Phase.Stand
        setSpeed(1f)
        // Позиция паузы — та, что слышал бы ведомый; перемотка не должна считаться своей.
        applying = true
        try {
            remoteSeek(position)
        } finally {
            applying = false
        }
        onPlayerChanged()
        return true
    }

    /** Плеер или очередь изменились. Сравнивает снимок с базой и при своём изменении шлёт `state`. */
    fun onPlayerChanged() {
        if (applying) return
        val snap = snap()
        if (!linked || !initialDone) {
            baseline = baselineOf(snap)
            return
        }
        val cur = baselineOf(snap)
        val base = baseline
        baseline = cur
        val force = takeover
        takeover = false
        if (base == null) return
        if (cur == base && !force) return
        if (isSlave) {
            // Свой трек у ведомого не отслеживаем (иначе ошибка или конец трека сошли бы за выбор).
            // Пользователь поставил паузу или продолжил: фаза следует за плеером.
            if (snap.playing && (phase == Phase.Stand || phase == Phase.None)) {
                phase = Phase.Play
                follower.noteAligned(clock())
            } else if (!snap.playing && phase == Phase.Play) {
                phase = Phase.Stand
                setSpeed(1f)
            }
            if (cur.playing != base.playing || cur.seeks != base.seeks) sendState(snap)
            return
        }
        if (snap.track == null && owner == null) return
        if (owner == null) owner = selfId
        sendState(snap)
        publish()
    }

    /** Звук пошёл после запуска или перемотки (STATE_READY): ведущий сразу шлёт `tick`. */
    fun onReady() {
        if (isMasterPlaying()) sendTick(port.snapshot())
        if (isSlave) followerReady()
    }

    /** Раз в секунду: ведущий шлёт `tick`, пока играет. */
    fun onSecond() {
        if (pendingRemoteSeeks > 0 && clock() - pendingSince >= PENDING_SEEK_MS) pendingRemoteSeeks = 0
        if (isMasterPlaying()) sendTick(port.snapshot())
        if (isSlave) followerSecond()
    }

    // Ведомый раз в секунду: страховки фаз «готовимся» и «ждём».
    private fun followerSecond() {
        val now = clock()
        if (phase == Phase.Prepare && now - prepAt >= PREPARE_TIMEOUT_MS) {
            // Плеер так и не дошёл до готовности: играем как есть, подстройка догонит.
            startPlaying()
        } else if (phase == Phase.Wait && cancelTimer == null && now - maxOf(waitSince, lastTickAt) >= NO_TICK_MS) {
            // Ведущий не шлёт `tick` 3 с: считаем по `state`.
            planWait(port.snapshot().positionMs - currentTarget())
        }
    }

    private fun isMasterPlaying(): Boolean =
        linked && initialDone && owner == selfId && port.snapshot().let { it.track != null && it.playing }

    private fun sendTick(snap: PlayerSnap) {
        val rev = applied?.rev ?: counter.current
        send(SyncMessage.Tick(rev, snap.positionMs.coerceAtLeast(0), clock(), snap.buffering))
    }

    private fun sendState(snap: PlayerSnap) {
        val rev = counter.next()
        val slave = isSlave
        val shared = lastShared
        val st = SyncState(
            rev = rev.rev,
            by = selfId,
            owner = owner ?: selfId,
            track = snap.track,
            playing = snap.playing,
            // Позиция «синхронная»: у ведомого минус его поправка задержки.
            positionMs = (snap.positionMs - if (slave) delayMs() else 0L).coerceAtLeast(0),
            at = clock(),
            next = if (slave) shared?.next else snap.next,
            shuffle = if (slave) shared?.shuffle ?: false else snap.shuffle,
            repeat = if (slave) shared?.repeat ?: "off" else snap.repeat,
            wave = if (slave) shared?.wave ?: false else snap.wave,
        )
        applied = rev
        lastShared = st
        send(SyncMessage.State(st))
    }

    // ---- Кнопки ведомого и «Нравится» ----

    /** Ведомый выбрал свой трек или список, запустил волну: устройство становится ведущим. */
    fun becomeMaster() {
        if (!linked || !initialDone) return
        resetFollower()
        owner = selfId
        takeover = true
        publish()
    }

    /** Команда ведущему (следующий, предыдущий, shuffle, repeat, dislike). */
    fun command(action: String): Boolean {
        if (!isSlave) return false
        return send(SyncMessage.Command(action))
    }

    /** «Нравится» поставили или сняли у себя успешно: сообщить второму устройству. */
    fun onLiked(trackId: String, liked: Boolean) {
        if (linked) send(SyncMessage.Liked(trackId, liked))
    }

    /** Выполнить действие без отправки состояния (ошибка трека у ведомого и подобное). */
    fun quiet(block: () -> Unit) {
        val outer = applying
        applying = true
        try {
            block()
            baseline = baselineOf(snap())
        } finally {
            applying = outer
        }
    }

    /** Трек не включился у ведомого: ожидание отменено, пауза без отправки состояния. */
    fun quietStop(block: () -> Unit) {
        if (isSlave) standBy()
        quiet(block)
    }

    private fun publish() {
        val l = lastShared
        val slave = isSlave
        _ui.update {
            when {
                !linked -> SyncPlayUi()
                slave -> SyncPlayUi(
                    PlayRole.Slave,
                    peer?.let(peerNameOf),
                    l?.shuffle ?: false,
                    l?.repeat ?: "off",
                    l?.wave ?: false,
                    l?.next,
                )
                else -> SyncPlayUi(PlayRole.Master, peer?.let(peerNameOf))
            }
        }
    }

    companion object {
        private const val PENDING_SEEK_MS = 1_500L

        /** Нет `tick` столько — считаем цель по `state`. */
        private const val NO_TICK_MS = 3_000L

        /** Время включения пересчитываем, если сдвиг больше. */
        private const val REPLAN_TOLERANCE_MS = 30L

        /** Плеер не дошёл до готовности за это время — играем как есть. */
        private const val PREPARE_TIMEOUT_MS = 10_000L

        /** Сколько после обрыва помним ведущего (§5.3). */
        private const val RESTORE_WINDOW_MS = 600_000L

        /** Текущее воспроизведение вместе (одно на процесс; ставит служба воспроизведения). */
        @Volatile
        var current: SyncPlayback? = null
    }
}
