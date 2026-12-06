package ru.plastinka.sync

import kotlin.math.abs

/** Версия состояния: сначала `rev`, затем `by` как строка (§4.3). */
data class Rev(val rev: Long, val by: String) : Comparable<Rev> {
    override fun compareTo(other: Rev): Int {
        val c = rev.compareTo(other.rev)
        return if (c != 0) c else by.compareTo(other.by)
    }
}

/** Счётчик ревизий устройства (§4.3). */
class RevCounter(private val selfId: String, start: Long = 0) {
    var current: Long = start
        private set

    /** Своё изменение: `rev = текущий + 1`, `by = свой id`. */
    fun next(): Rev {
        current++
        return Rev(current, selfId)
    }

    /** Принятое: `текущий = max(текущий, rev)`. */
    fun observe(rev: Long) {
        if (rev > current) current = rev
    }

    /** Новее ли [incoming] последней применённой версии [applied]. */
    fun isNewer(incoming: Rev, applied: Rev?): Boolean = applied == null || incoming > applied
}

/** Кто выиграл начальный обмен (§4.4). */
enum class InitialChoice {
    /** Общее состояние — моё. */
    Local,

    /** Общее состояние — собеседника: принять его как ведомый. */
    Remote,

    /** Трека нет ни у кого: общего состояния и ведущего нет. */
    None,
}

object SyncLogic {
    /** Порог расхождения позиции, мс (§5.1, §5.2). */
    const val SEEK_THRESHOLD_MS = 120L

    /**
     * Выбор общего состояния при начальном обмене (§4.4, правила 1–5). Обе стороны зовут её
     * со своим состоянием [local], чужим [remote] и своей ролью [localRole] и приходят к
     * одному результату.
     */
    fun chooseInitial(local: SyncState, remote: SyncState, localRole: Role): InitialChoice {
        val hasLocal = local.track != null
        val hasRemote = remote.track != null
        // 1. Трек есть только у одной стороны.
        if (hasLocal && !hasRemote) return InitialChoice.Local
        if (!hasLocal && hasRemote) return InitialChoice.Remote
        // 6. Трека нет ни у кого.
        if (!hasLocal) return InitialChoice.None
        // 2. Связь восстановилась: у обоих один и тот же ведущий, и это одна из сторон.
        if (local.owner == remote.owner) {
            if (local.owner == local.by) return InitialChoice.Local
            if (local.owner == remote.by) return InitialChoice.Remote
        }
        // 3. Трек у обеих, играет только одна.
        if (local.playing != remote.playing) {
            return if (local.playing) InitialChoice.Local else InitialChoice.Remote
        }
        // 4. Инициатор нажал «Подключить»: берётся состояние ответчика.
        val initiatorJoin = if (localRole == Role.Initiator) local.join else remote.join
        if (initiatorJoin) {
            return if (localRole == Role.Responder) InitialChoice.Local else InitialChoice.Remote
        }
        // 5. Большая пара (rev, by).
        return if (Rev(local.rev, local.by) > Rev(remote.rev, remote.by)) InitialChoice.Local else InitialChoice.Remote
    }

    /**
     * Позиция «сейчас» по состоянию собеседника (§4.3): `positionMs + (сейчас − (at − offset))`,
     * если играет, иначе `positionMs`. [offsetMs] — из [ClockEstimator]; `null` (замеров ещё нет) —
     * без поправки на прошедшее время. [delayMs] — своя поправка задержки (−500…+500).
     */
    fun positionNow(
        positionMs: Long,
        at: Long,
        playing: Boolean,
        offsetMs: Long?,
        nowMs: Long,
        delayMs: Long = 0,
    ): Long {
        val elapsed = if (playing && offsetMs != null) nowMs - (at - offsetMs) else 0L
        return maxOf(0L, positionMs + elapsed + delayMs)
    }

    /** Нужна ли перемотка: расхождение больше порога. */
    fun needsSeek(ownPositionMs: Long, targetMs: Long): Boolean = abs(ownPositionMs - targetMs) > SEEK_THRESHOLD_MS
}

/** Что делать, когда плеер ведомого, готовившийся на паузе, дошёл до `STATE_READY`. */
sealed interface ReadyAction {
    /** Включить звук через [waitMs] (не меньше 0). */
    data class PlayAfter(val waitMs: Long) : ReadyAction

    /** Запаса не хватило: запас увеличен, перемотать на паузе заново. */
    data object Retry : ReadyAction

    /** Включить сразу (запас не хватил, попытки кончились): дальше догонит скорость. */
    data object PlayNow : ReadyAction
}

/** Решение по очередному `tick` у ведомого. */
sealed interface TickDecision {
    /** Ничего не менять (скорость остаётся прежней). */
    data object Keep : TickDecision

    /** Играть на этой скорости. */
    data class Speed(val value: Float) : TickDecision

    /** Расхождение слишком большое: выровнять перемоткой на паузе. */
    data object Align : TickDecision
}

/**
 * Подстройка ведомого Android (§5.2): старт с запасом, мягкая подстройка скоростью и редкое
 * выравнивание перемоткой. Без Android и потоков; все моменты — свои часы (мс). «Расхождение»
 * `drift = своя позиция − цель`: плюс — мы впереди.
 */
class FollowerSync {
    /** Что готовим: новый трек или перемотку в том же треке. */
    enum class Kind { Start, Seek }

    var startLeadMs: Long = START_LEAD_INITIAL_MS
        private set
    var seekLeadMs: Long = SEEK_LEAD_INITIAL_MS
        private set

    private val samples = ArrayDeque<Long>()
    private var adjusting = false
    private var alignedAt: Long? = null
    private var lastTickAlignAt: Long? = null

    fun leadMs(kind: Kind): Long = if (kind == Kind.Start) startLeadMs else seekLeadMs

    /** Полный сброс (смена роли, разрыв связи). Запасы сохраняются: это замеры устройства. */
    fun reset() {
        samples.clear()
        adjusting = false
        alignedAt = null
        lastTickAlignAt = null
    }

    /** Мы сами запустили звук или выровняли позицию: выборки сброшены, 1,5 с `tick` не учитываем. */
    fun noteAligned(nowMs: Long) {
        samples.clear()
        adjusting = false
        alignedAt = nowMs
    }

    /** Замер времени подготовки (от запроса до `STATE_READY`) уточняет запас этого вида. */
    fun noteLead(kind: Kind, prepareMs: Long) {
        val target = (1.3 * prepareMs + 250).toLong()
        if (kind == Kind.Start) {
            startLeadMs = ((startLeadMs + target) / 2).coerceIn(START_LEAD_MIN_MS, START_LEAD_MAX_MS)
        } else {
            seekLeadMs = ((seekLeadMs + target) / 2).coerceIn(SEEK_LEAD_MIN_MS, SEEK_LEAD_MAX_MS)
        }
    }

    /**
     * Плеер готов на паузе. [waitMs] = своя позиция − цель сейчас: сколько ждать до включения.
     * [attempt] — сколько повторов уже было.
     */
    fun decideReady(kind: Kind, waitMs: Long, attempt: Int): ReadyAction {
        if (waitMs >= 0) return ReadyAction.PlayAfter(waitMs)
        if (attempt >= MAX_LEAD_RETRIES) return ReadyAction.PlayNow
        if (kind == Kind.Start) {
            startLeadMs = (startLeadMs - waitMs).coerceIn(START_LEAD_MIN_MS, START_LEAD_MAX_MS)
        } else {
            seekLeadMs = (seekLeadMs - waitMs).coerceIn(SEEK_LEAD_MIN_MS, SEEK_LEAD_MAX_MS)
        }
        return ReadyAction.Retry
    }

    /** Скорость по расхождению из `state` (человек перемотал или продолжил): сразу, без выборок. */
    fun speedNow(driftMs: Long): Float {
        samples.clear()
        updateAdjusting(driftMs)
        return if (adjusting) speedFor(driftMs) else 1f
    }

    /**
     * Очередной `tick` в фазе «играем». [buffering] — буферизуется ведущий или мы: выборка не
     * берётся. Решение — по медиане трёх последних расхождений.
     */
    fun onTick(driftMs: Long, nowMs: Long, buffering: Boolean): TickDecision {
        if (buffering) {
            samples.clear()
            return TickDecision.Keep
        }
        val aligned = alignedAt
        if (aligned != null && nowMs - aligned < SETTLE_AFTER_ALIGN_MS) return TickDecision.Keep
        samples.addLast(driftMs)
        while (samples.size > SAMPLES) samples.removeFirst()
        if (samples.size < SAMPLES) return TickDecision.Keep
        val median = samples.sorted()[SAMPLES / 2]
        if (abs(median) > HARD_SEEK_MS) {
            val last = lastTickAlignAt
            if (last == null || nowMs - last >= MIN_TICK_SEEK_INTERVAL_MS) {
                lastTickAlignAt = nowMs
                noteAligned(nowMs)
                return TickDecision.Align
            }
            // Рано для перемотки: тянем на предельной скорости.
            adjusting = true
            return TickDecision.Speed(speedFor(median))
        }
        updateAdjusting(median)
        return TickDecision.Speed(if (adjusting) speedFor(median) else 1f)
    }

    // Гистерезис: начинаем за мёртвой зоной, заканчиваем, когда почти сошлись.
    private fun updateAdjusting(driftMs: Long) {
        if (!adjusting && abs(driftMs) > DEAD_BAND_MS) {
            adjusting = true
        } else if (adjusting && abs(driftMs) < SETTLED_MS) {
            adjusting = false
        }
    }

    companion object {
        /** Начинаем подстройку скоростью, когда |расхождение| больше. */
        const val DEAD_BAND_MS = 250L

        /** Заканчиваем (скорость 1,0), когда |расхождение| меньше. */
        const val SETTLED_MS = 60L

        /** Наибольшее отклонение скорости от 1,0. */
        const val MAX_SPEED_DELTA = 0.04f

        /** Наименьшее отклонение скорости, пока идёт подстройка. */
        const val MIN_SPEED_DELTA = 0.01f

        /** За сколько миллисекунд расхождения скорость уходит на 1 (delta = drift / это). */
        const val SPEED_SCALE_MS = 20_000f

        /** Расхождение больше этого выравниваем перемоткой. */
        const val HARD_SEEK_MS = 2_500L

        /** Выравнивание перемоткой по `tick` не чаще; по `state` (действие человека) — сразу. */
        const val MIN_TICK_SEEK_INTERVAL_MS = 20_000L

        /** После своего старта или выравнивания `tick` не учитываем. */
        const val SETTLE_AFTER_ALIGN_MS = 1_500L

        const val START_LEAD_INITIAL_MS = 1_500L
        const val START_LEAD_MIN_MS = 600L
        const val START_LEAD_MAX_MS = 6_000L
        const val SEEK_LEAD_INITIAL_MS = 400L
        const val SEEK_LEAD_MIN_MS = 150L
        const val SEEK_LEAD_MAX_MS = 3_000L

        /** Сколько раз повторяем подготовку, если запаса не хватило. */
        const val MAX_LEAD_RETRIES = 2

        private const val SAMPLES = 3

        /** Скорость по расхождению: впереди — медленнее, позади — быстрее. */
        fun speedFor(driftMs: Long): Float {
            var delta = (driftMs / SPEED_SCALE_MS).coerceIn(-MAX_SPEED_DELTA, MAX_SPEED_DELTA)
            if (abs(delta) < MIN_SPEED_DELTA) delta = if (driftMs < 0) -MIN_SPEED_DELTA else MIN_SPEED_DELTA
            return 1f - delta
        }
    }
}
