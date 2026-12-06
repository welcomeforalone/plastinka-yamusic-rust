package ru.plastinka.data

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.io.File
import java.nio.file.AtomicMoveNotSupportedException
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId

/**
 * Файлы YandexMusicTime: основной `listen_time.json` и резервные копии в
 * отдельной папке — зеркало `listen_time-latest.json` (последняя запись) и
 * дневные `listen_time-YYYY-MM-DD.json` (одна на день, хранятся [KEEP_DAILY]).
 * Только метаданные (секунды по дням). Логика та же, что у десктопа
 * (`load_with`/`save_with`); пути приходят параметром, чтобы проверять на
 * временной папке. Блокирующие методы вызывать на `Dispatchers.IO` (или
 * брать `*Async`); запись идёт по одной, ошибки не бросаются наружу.
 */
class ListenTimeStore(private val main: File, private val backupDir: File) {

    /** Прочитанная статистика и, если её пришлось поднимать из копии, дата копии. */
    data class Loaded(val stats: ListenStats = ListenStats(), val restoredFrom: LocalDate? = null)

    private sealed interface MainFile {
        data object Missing : MainFile
        data object Bad : MainFile
        data class Ok(val stats: ListenStats) : MainFile
    }

    suspend fun loadAsync(today: LocalDate): Loaded = withContext(Dispatchers.IO) { load(today) }

    suspend fun saveAsync(stats: ListenStats, today: LocalDate): Boolean =
        withContext(Dispatchers.IO) { save(stats, today) }

    /** Основной файл не наш — откладывается в `listen_time.broken.json`, а не затирается. */
    private fun setAside(file: File) {
        try {
            move(file, File(file.parentFile, BROKEN_NAME))
        } catch (_: Exception) {
            // Не получилось отложить: следующая запись заменит файл.
        }
    }

    private fun readMain(file: File): MainFile {
        if (!file.exists()) return MainFile.Missing
        val size = try {
            file.length()
        } catch (_: SecurityException) {
            return MainFile.Bad
        }
        if (size > MAX_FILE) {
            setAside(file)
            return MainFile.Bad
        }
        // Не прочитался (занят, нет прав): файл не трогаем.
        val text = try {
            file.readText()
        } catch (_: Exception) {
            return MainFile.Bad
        }
        return decodeListen(text)?.let { MainFile.Ok(it) } ?: run {
            setAside(file)
            MainFile.Bad
        }
    }

    /** Копия: разборчивый файл допустимого размера. */
    private fun readCopy(file: File): ListenStats? = try {
        if (!file.isFile || file.length() > MAX_FILE) null else decodeListen(file.readText())
    } catch (_: Exception) {
        null
    }

    /** Местная дата изменения файла: «от какой даты» копия. Не вышло — [fallback]. */
    private fun modifiedDay(file: File, fallback: LocalDate): LocalDate = try {
        Instant.ofEpochMilli(file.lastModified()).atZone(ZoneId.systemDefault()).toLocalDate()
    } catch (_: Exception) {
        fallback
    }

    /** Дневные копии по возрастанию даты. Чужие файлы не попадают: имя должно точно совпасть с шаблоном. */
    internal fun dailyCopies(): List<Pair<LocalDate, File>> =
        (backupDir.listFiles() ?: emptyArray<File>())
            .mapNotNull { file ->
                val day = file.name.removePrefix(DAILY_PREFIX).removeSuffix(DAILY_SUFFIX)
                if (!file.name.startsWith(DAILY_PREFIX) || !file.name.endsWith(DAILY_SUFFIX)) return@mapNotNull null
                parseDay(day)?.let { it to file }
            }
            .sortedBy { it.first }

    /**
     * Статистика с диска. Основной файл плюс зеркало (слияние); основного
     * нет или он битый — зеркало, затем новейшая целая дневная копия. После
     * восстановления основной файл записывается заново обычным путём.
     */
    fun load(today: LocalDate): Loaded {
        val latest = File(backupDir, LATEST_NAME)
        val mirror = readCopy(latest)
        val (stats, from) = when (val read = readMain(main)) {
            is MainFile.Ok -> {
                if (mirror == null) return Loaded(read.stats)
                val merged = mergeListen(read.stats, mirror)
                // Зеркало ничего не добавило.
                if (merged == read.stats) return Loaded(read.stats)
                merged to modifiedDay(latest, today)
            }
            MainFile.Missing, MainFile.Bad -> if (mirror != null) {
                mirror to modifiedDay(latest, today)
            } else {
                // Зеркала нет или оно битое: самая свежая целая дневная копия.
                val found = dailyCopies().asReversed()
                    .firstNotNullOfOrNull { (day, file) -> readCopy(file)?.let { it to day } }
                    ?: return Loaded()
                found
            }
        }
        save(stats, today)
        return Loaded(stats, from)
    }

    /** Записывает основной файл и обновляет копии. `false` — основной файл не записан. */
    fun save(stats: ListenStats, today: LocalDate): Boolean {
        val bytes = encodeListen(stats).toByteArray(Charsets.UTF_8)
        synchronized(WRITE) {
            try {
                main.parentFile?.mkdirs()
                writeAtomic(main, bytes)
            } catch (_: Exception) {
                return false
            }
            writeBackups(bytes, today)
        }
        return true
    }

    /**
     * Зеркало и дневная копия; ошибки не наружу: основной файл важнее.
     * Не записавшееся зеркало удаляем, чтобы его старое содержимое не
     * вернулось при слиянии.
     */
    private fun writeBackups(bytes: ByteArray, today: LocalDate) {
        try {
            if (!backupDir.isDirectory && !backupDir.mkdirs()) return
            val latest = File(backupDir, LATEST_NAME)
            try {
                writeAtomic(latest, bytes)
            } catch (_: Exception) {
                latest.delete()
            }
            val daily = File(backupDir, "$DAILY_PREFIX${dateText(today)}$DAILY_SUFFIX")
            if (!daily.exists()) {
                try {
                    writeAtomic(daily, bytes)
                } catch (_: Exception) {
                    // Дневная копия не обязательна.
                }
            }
            val copies = dailyCopies()
            for ((_, file) in copies.take((copies.size - KEEP_DAILY).coerceAtLeast(0))) file.delete()
        } catch (_: Exception) {
            // Копии не удались: основной файл записан.
        }
    }

    companion object {
        const val FILE_NAME = "listen_time.json"
        const val BROKEN_NAME = "listen_time.broken.json"
        const val LATEST_NAME = "listen_time-latest.json"
        const val DAILY_PREFIX = "listen_time-"
        const val DAILY_SUFFIX = ".json"

        /** Файл больше — не наш. */
        const val MAX_FILE = 4L * 1024 * 1024

        /** Сколько дневных копий хранить. */
        const val KEEP_DAILY = 30

        /** Одна запись за раз: общий временный файл у параллельных сохранений. */
        private val WRITE = Any()

        /** Через временный файл: целый или прежний. */
        private fun writeAtomic(file: File, bytes: ByteArray) {
            val tmp = File(file.parentFile, file.name + ".tmp")
            tmp.writeBytes(bytes)
            move(tmp, file)
        }

        private fun move(from: File, to: File) {
            try {
                Files.move(
                    from.toPath(),
                    to.toPath(),
                    StandardCopyOption.REPLACE_EXISTING,
                    StandardCopyOption.ATOMIC_MOVE,
                )
            } catch (_: AtomicMoveNotSupportedException) {
                Files.move(from.toPath(), to.toPath(), StandardCopyOption.REPLACE_EXISTING)
            }
        }
    }
}
