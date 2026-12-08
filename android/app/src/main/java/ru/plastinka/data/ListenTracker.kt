package ru.plastinka.data

import java.time.LocalDate

/** Числа экрана «Статистика» (с живыми секундами). */
data class StatsView(
    val totals: Totals,
    val week: Week,
    /** Номер сегодняшнего дня в неделе (Пн — 0). */
    val todayIndex: Int,
    val session: Long,
    val previous: Long,
    val streak: Long,
    val best: Long,
)

/** Состояние учёта для интерфейса: неизменяемый снимок. */
data class ListenSnapshot(
    val enabled: Boolean = false,
    /** Файл прочитан. До этого показывать нечего. */
    val loaded: Boolean = false,
    val stats: ListenStats = ListenStats(),
    /** Секунды этого запуска без «живых». */
    val session: Long = 0,
    /** С какого момента (часы `nowMs`) идут ещё не перенесённые секунды; `null` — звука нет. */
    val sinceMs: Long? = null,
    /** Версия своих данных: растёт при каждой правке (нужна синхронизации). */
    val rev: Long = 0,
) {
    /** Секунды, которые ещё не перенесены в статистику. */
    fun live(nowMs: Long): Long = sinceMs?.let { (nowMs - it).coerceAtLeast(0) / 1000 } ?: 0L

    /**
     * [shown] — что показывать вместо своих данных (сумма устройств); сессии и
     * «прошлая сессия» всегда свои.
     */
    fun view(nowMs: Long, today: LocalDate, shown: ListenStats = stats): StatsView {
        val live = live(nowMs)
        val totals = shown.totals(today)
        val week = shown.week(today)
        val todayIndex = (today.toEpochDay() - week.monday.toEpochDay()).toInt().coerceIn(0, 6)
        val days = week.days.mapIndexed { i, v -> if (i == todayIndex) satAdd(v, live) else v }
        return StatsView(
            totals = Totals(
                day = satAdd(totals.day, live),
                week = satAdd(totals.week, live),
                month = satAdd(totals.month, live),
                year = satAdd(totals.year, live),
                total = satAdd(totals.total, live),
            ),
            week = Week(week.monday, days, satAdd(week.total, live)),
            todayIndex = todayIndex,
            session = satAdd(session, live),
            previous = stats.previousSession,
            streak = shown.streak.count,
            best = shown.streak.best,
        )
    }
}

/**
 * Машина учёта (как `Listen` на десктопе), без Android: часы приходят
 * параметром `nowMs` (монотонные, миллисекунды), день — параметром `today`.
 * Секунды идут, только пока звук реально идёт; целые секунды переносятся на
 * тике и при остановке, остаток меньше секунды не теряется; разрыв больше
 * [MAX_GAP_MS] (сон устройства, зависший тик) не засчитывается. Пока файл не
 * прочитан, секунды копятся в памяти и потом прибавляются к прочитанному, на
 * диск до чтения ничего не пишется. Не потокобезопасна: синхронизирует
 * вызывающий (`ListenTimeHolder`).
 */
class ListenTracker(startMs: Long = 0) {
    var enabled = false
        private set
    var stats = ListenStats()
        private set

    /** Файл прочитан: до этого не пишем и серию не отмечаем. */
    var loaded = false
        private set

    /** Секунды этого запуска. */
    var session = 0L
        private set
    var sinceMs: Long? = null
        private set

    /** Есть изменения, которых нет на диске. */
    var dirty = false
        private set

    /** Приложение открыто (окно на экране): серию отмечаем только тогда. */
    var appOpen = false

    /** Номер версии своих данных: растёт при каждой правке [stats]. */
    var rev = 0L
        private set
    private var savedAtMs = startMs

    private fun touch() {
        rev++
    }

    /** Переносит целые секунды в статистику за [today], остаток оставляет. */
    fun fold(nowMs: Long, today: LocalDate) {
        val since = sinceMs ?: return
        val gap = (nowMs - since).coerceAtLeast(0)
        if (gap > MAX_GAP_MS) {
            // Сон устройства или зависший тик: это не время прослушивания.
            sinceMs = nowMs
            return
        }
        val whole = gap / 1000
        if (whole == 0L) return
        stats = stats.add(today, whole)
        touch()
        session = satAdd(session, whole)
        dirty = true
        sinceMs = since + whole * 1000
    }

    /** Звук пошёл или остановился (и тик): переносит секунды, начинает или заканчивает отсчёт. */
    fun sync(sounding: Boolean, nowMs: Long, today: LocalDate) {
        if (!enabled) {
            sinceMs = null
            return
        }
        fold(nowMs, today)
        if (sounding && sinceMs == null) sinceMs = nowMs
        if (!sounding) sinceMs = null
    }

    /** Плагин включили или выключили. Выключение переносит накопленное. */
    fun setEnabled(value: Boolean, nowMs: Long, today: LocalDate) {
        if (enabled && !value) {
            fold(nowMs, today)
            sinceMs = null
        }
        enabled = value
    }

    /** Отметка дня для серии. */
    fun visit(today: LocalDate) {
        if (!enabled || !loaded || !appOpen) return
        val next = stats.streak.visit(today)
        if (next != stats.streak) {
            stats = stats.copy(streak = next)
            dirty = true
            touch()
        }
    }

    /** Файл прочитан: копившееся в памяти прибавляется к нему. */
    fun loaded(disk: ListenStats) {
        var merged = disk
        for ((day, secs) in stats.days) merged = merged.add(day, secs)
        if (stats.days.isNotEmpty()) dirty = true
        stats = merged
        touch()
        loaded = true
    }

    /** Что писать в файл: в `prev` — текущая сессия, если она была, иначе прежняя. */
    fun persistSnapshot(): ListenStats =
        if (session > 0) stats.copy(previousSession = session) else stats

    /** Пора писать: есть что и прошло достаточно времени. Отмечает запись. */
    fun takeDue(nowMs: Long): Boolean {
        val due = loaded && dirty && nowMs - savedAtMs >= SAVE_EVERY_MS
        if (due) {
            dirty = false
            savedAtMs = nowMs
        }
        return due
    }

    /** Запись прямо сейчас (выключение, уход в фон, выход), если есть что писать. */
    fun takeNow(nowMs: Long): Boolean {
        val due = loaded && dirty
        if (due) {
            dirty = false
            savedAtMs = nowMs
        }
        return due
    }

    /** Запись не удалась: повторим на следующем тике. */
    fun markSaveFailed() {
        dirty = true
    }

    /** Сброс времени: серия и рекорд остаются, отсчёт идёт с этого момента. */
    fun reset(nowMs: Long, today: LocalDate) {
        fold(nowMs, today)
        stats = stats.resetTime()
        touch()
        session = 0
        if (sinceMs != null) sinceMs = nowMs
        dirty = true
    }

    /**
     * Подтверждённое «Восстановить из файла»: данные заменяются данными копии (не
     * складываются), серия и рекорд берутся из файла, затем серия отмечается за
     * сегодня по обычным правилам. Сессия обнуляется, отсчёт играющего идёт заново.
     */
    fun restore(copy: ListenStats, nowMs: Long, today: LocalDate) {
        stats = copy
        touch()
        session = 0
        if (sinceMs != null) sinceMs = nowMs
        dirty = true
        visit(today)
    }

    /**
     * Свои дни из другого места (резервная копия в базе синхронизации)
     * поднимают локальную статистику: максимум по дню. `true` — что-то
     * изменилось.
     */
    fun applyRestored(restored: ListenStats): Boolean {
        val merged = mergeListen(stats, restored)
        if (merged == stats) return false
        stats = merged
        touch()
        dirty = true
        return true
    }

    fun snapshot(): ListenSnapshot = ListenSnapshot(enabled, loaded, stats, session, sinceMs, rev)

    companion object {
        /** Как часто пишем файл, если есть изменения. */
        const val SAVE_EVERY_MS = 30_000L

        /** Разрыв между двумя отметками времени больше этого не засчитывается. */
        const val MAX_GAP_MS = 120_000L
    }
}
