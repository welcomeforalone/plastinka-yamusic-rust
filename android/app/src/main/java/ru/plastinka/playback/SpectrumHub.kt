package ru.plastinka.playback

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.concurrent.atomic.AtomicInteger
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * Связь звукового тракта и столбиков (один процесс). Отвод [SpectrumTap] кладёт
 * сюда моно-отсчёты в кольцевой буфер фиксированного размера; цикл анализа
 * (только пока столбики кто-то показывает) считает спектр ~30 раз в секунду.
 * Звук живёт только в памяти: на диск, в кэш и в лог ничего не пишется.
 */
object SpectrumHub {

    // ---------------------------------------------------------- флаг

    /** «Визуализатор включён» (по умолчанию да). Меняет и сохраняет [ru.plastinka.data.Prefs]. */
    var enabled: Boolean
        get() = enabledState
        set(value) {
            enabledState = value
            refreshCapture()
        }
    private var enabledState by mutableStateOf(true)

    // ---------------------------------------------------------- кольцо

    /**
     * Размер кольца (степень двойки): запас на задержку звукового буфера и на крупные пачки.
     * 65536 отсчётов — около 1,4 с при 48 кГц.
     */
    private const val RING = 65536
    private const val MASK = RING - 1
    internal val ring = FloatArray(RING)

    /** Сколько моно-отсчётов записано всего; пишет только звуковой поток. */
    @Volatile
    private var written = 0L

    @Volatile
    private var rate = 0

    @Volatile
    private var lastFeedNanos = 0L

    /** Отвод копирует отсчёты только когда это нужно: флаг включён и есть зрители. */
    @Volatile
    var capturing = false
        private set

    /** Из звукового потока: записано до позиции [pos] (после цикла записи в [ring]). */
    internal fun publish(pos: Long, sampleRate: Int) {
        rate = sampleRate
        lastFeedNanos = System.nanoTime()
        written = pos
    }

    internal fun writePosition(): Long = written

    internal fun mask(pos: Long): Int = (pos and MASK.toLong()).toInt()

    /**
     * Где сейчас «играет» окно анализа (номер отсчёта конца окна). Звук приходит в отвод
     * пачками: Media3 1.9+ отдаёт их крупнее и реже, и окно, привязанное к концу записанного,
     * стояло между пачками и прыгало на следующей — столбики дёргались, как при малом FPS.
     * Курсор идёт ровно по часам (`dt × частота`) и мягко подтягивается к концу записанного
     * минус [LATENCY_MS]; на перемотке и новом треке (разрыв больше [RESYNC_MS]) встаёт сразу.
     */
    private var cursor = -1.0

    /**
     * Копия [SpectrumAnalyzer.SIZE] отсчётов перед курсором в [out]. Возвращает частоту,
     * 0 — звука нет (пауза, конец трека: новых отсчётов не было дольше [FRESH_MS]).
     */
    private fun snapshot(out: FloatArray, dt: Float): Int {
        val sampleRate = rate
        if (sampleRate <= 0) {
            cursor = -1.0
            return 0
        }
        val ageMs = (System.nanoTime() - lastFeedNanos) / 1_000_000
        if (ageMs > FRESH_MS) {
            cursor = -1.0
            return 0
        }
        val head = written
        val delay = sampleRate * LATENCY_MS / 1000.0
        val target = head - delay
        val oldest = (head - RING + SpectrumAnalyzer.SIZE + 1).toDouble()
        val gap = target - cursor
        cursor = if (cursor < 0 || kotlin.math.abs(gap) > sampleRate * RESYNC_MS / 1000.0) {
            target
        } else {
            cursor + dt * sampleRate + (gap - dt * sampleRate) * FOLLOW
        }
        cursor = cursor.coerceIn(oldest, head.toDouble())
        val start = cursor.toLong() - SpectrumAnalyzer.SIZE
        for (i in 0 until SpectrumAnalyzer.SIZE) {
            out[i] = ring[mask(start + i)]
        }
        return sampleRate
    }

    // ---------------------------------------------------------- зрители и цикл

    private val viewers = AtomicInteger(0)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private var job: Job? = null
    private val analyzer = SpectrumAnalyzer()

    /** Счётчик кадров: читается в фазе рисования, чтобы перерисовывать только столбики. */
    val tick = mutableLongStateOf(0L)

    /** Высоты столбиков 0..1; читать после чтения [tick]. */
    val levels: FloatArray get() = analyzer.levels

    /** Столбики показались на экране. Каждому `acquire` — свой `release`. */
    @Synchronized
    fun acquire() {
        if (viewers.getAndIncrement() == 0) {
            job = scope.launch { run() }
        }
        refreshCapture()
    }

    @Synchronized
    fun release() {
        if (viewers.updateAndGet { (it - 1).coerceAtLeast(0) } == 0) {
            job?.cancel()
            job = null
            analyzer.clear()
            tick.longValue++
        }
        refreshCapture()
    }

    private fun refreshCapture() {
        capturing = enabledState && viewers.get() > 0
    }

    private suspend fun run() {
        val buffer = FloatArray(SpectrumAnalyzer.SIZE)
        var last = System.nanoTime()
        var cleared = false
        while (true) {
            val now = System.nanoTime()
            val dt = (now - last) / 1_000_000_000f
            last = now
            var busy = false
            if (!enabledState) {
                // Выключили: столбики пропадают сразу.
                if (!cleared) {
                    analyzer.clear()
                    tick.longValue++
                    cleared = true
                }
            } else {
                cleared = false
                val sampleRate = snapshot(buffer, dt)
                try {
                    analyzer.update(if (sampleRate > 0) buffer else null, sampleRate, dt)
                } catch (e: RuntimeException) {
                    // Анализ не должен ломать приложение: просто опускаем столбики.
                    analyzer.clear()
                }
                busy = sampleRate > 0 || analyzer.moving()
                if (busy) tick.longValue++
            }
            delay(if (busy) FRAME_MS else IDLE_MS)
        }
    }

    /** Новых отсчётов нет дольше этого — уже не звук, а пауза (с запасом на крупные пачки). */
    private const val FRESH_MS = 600L

    /** Курсор дальше этого от цели — перемотка или новый трек: встаём сразу, без подтягивания. */
    private const val RESYNC_MS = 700L

    /** Доля расхождения с целью, которую курсор убирает за кадр (плавно, без рывков). */
    private const val FOLLOW = 0.08

    /** Оценка задержки до динамика (буфер `AudioTrack`), мс: чтобы спектр не опережал звук. */
    private const val LATENCY_MS = 120L

    private const val FRAME_MS = 33L
    private const val IDLE_MS = 150L
}
