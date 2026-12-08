package ru.plastinka.download

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.Job
import kotlinx.coroutines.withContext
import java.io.FileNotFoundException
import java.io.IOException
import java.io.OutputStream

/** Задание на один трек. Собирается вызывающим: что показано и откуда брать звук. */
class DownloadJob(
    /** Номер трека, который выбрал пользователь (для метаданных). */
    val id: String,
    val source: SoundSource,
    /** «Исполнитель — Название» для сообщений. */
    val label: String,
    /** Имя файла без расширения ([DownloadName.fileStem]). */
    val stem: String,
    val tags: Tags,
    /** Шаблон адреса обложки (`%%` вместо размера). */
    val cover: String?,
)

/** Итог одного задания. */
sealed interface DownloadOutcome {
    /** Файл сохранён; [tagged] — теги записаны; [warning] — что-то пошло не так после (например, не удалился `.part`). */
    data class Saved(val tagged: Boolean, val warning: String? = null) : DownloadOutcome

    /** Такой файл уже есть (в том числе появился за время загрузки). */
    data object Existed : DownloadOutcome

    /** Звука нет: трек недоступен. */
    data object Skipped : DownloadOutcome
    data class Failed(val text: String) : DownloadOutcome

    /** Сервис не принял токен: пачку надо остановить. */
    data object Unauthorized : DownloadOutcome
}

/** Тексты ошибок для пользователя. Адресов, токена и текста исключений с адресом здесь нет. */
object DownloadTexts {
    const val NO_NETWORK = "нет связи с сервером"
    const val NO_SPACE = "не хватает места на устройстве"
    const val FOLDER_GONE = "папка недоступна, выберите её снова"
    const val TEMP_FAILED = "не удалось создать временный файл"
    const val TOO_BIG = "файл слишком большой"
    const val NO_LINK = "не удалось получить звук трека"
    const val RENAME_FAILED = "не удалось сохранить файл"
    const val INTERNAL = "не удалось скачать трек"
    const val INTERRUPTED = "обрыв загрузки"
    const val EMPTY = "хранилище прислало пустой файл"
    const val WRONG_PLACE = "хранилище ответило не с того места"
    fun disk(kind: String) = "не удалось записать файл: $kind"
    fun storage(code: Int) = "хранилище не отдало файл (код $code)"
    fun unexpected(code: Int) = "неожиданный ответ хранилища (код $code)"
    fun retries(count: Int, last: String) = "не удалось скачать после $count повторов: $last"
    fun leftover(names: List<String>) = "Не удалось удалить временный файл: ${names.joinToString(", ")}"
}

/** Остатки убитого процесса: удаляет наши `*.plastinka.part`, чужие не трогает. Возвращает число удалённых. */
fun cleanupLeftovers(folder: DownloadFolder): Int =
    folder.list().filter { it.name.endsWith(TEMP_SUFFIX) }.count { file ->
        try {
            file.delete()
        } catch (_: Exception) {
            false
        }
    }

/** Тот, кто остановил запись: отмена корутины. Превращается обратно в [CancellationException]. */
private class CancelledIo : IOException("отменено")

/** Файлы задания, которые надо удалить, если оно не удалось. */
private class TaskFiles {
    private val tracked = ArrayList<FolderFile>()
    var source: FolderFile? = null

    fun track(file: FolderFile) {
        tracked.add(file)
    }

    /** Файл стал итоговым (или уже удалён): удалять не надо. */
    fun release(file: FolderFile) {
        tracked.remove(file)
    }

    /** Удаляет всё, что осталось; возвращает имена, которые удалить не вышло. */
    fun cleanup(): List<String> {
        val failed = ArrayList<String>()
        for (file in tracked.toList()) {
            val ok = try {
                file.delete()
            } catch (_: Exception) {
                false
            }
            if (ok) tracked.remove(file) else failed.add(file.name)
        }
        return failed
    }
}

private sealed interface Fetched {
    data class Ok(val codec: String?) : Fetched
    data class Stop(val outcome: DownloadOutcome) : Fetched
}

/** Итог одного запроса звука. */
private sealed interface Step {
    data object Done : Step
    data class Retry(val text: String) : Step
    data class Fatal(val outcome: DownloadOutcome) : Step
}

/** Файл-приёмник источника: открытый поток и сколько байт уже записано. */
private class Sink(var file: FolderFile, var out: OutputStream, val recreate: () -> FolderFile) {
    var written = 0L

    /** Очистить источник и качать сначала: открыть на усечение, не вышло — удалить и создать заново. */
    fun restart() {
        try {
            out.close()
        } catch (_: IOException) {
            // Поток уже сломан: файл всё равно очищается.
        }
        out = try {
            file.openWrite(WriteMode.Truncate)
        } catch (e: Exception) {
            if (e is CancellationException) throw e
            try {
                file.delete()
            } catch (_: Exception) {
                // Старый файл останется в списке на удаление.
            }
            file = recreate()
            file.openWrite(WriteMode.Truncate)
        }
        written = 0
    }
}

/** Поток вывода, который перестаёт писать, когда задание отменено. */
private class GuardedOut(private val out: OutputStream, private val job: Job?) : OutputStream() {
    private fun check() {
        if (job?.isActive == false) throw CancelledIo()
    }

    override fun write(b: Int) {
        check()
        out.write(b)
    }

    override fun write(b: ByteArray, off: Int, len: Int) {
        check()
        out.write(b, off, len)
    }

    override fun flush() = out.flush()
    override fun close() = out.close()
}

/**
 * Исполнитель одного задания скачивания, порядок как `run_inner` на ПК: «уже скачан» → звук
 * в `.plastinka.part` (с повторами и докачкой) → год и номер → обложка → [transcode] из `.part`
 * в выходной файл → переименование → удаление источника.
 *
 * **Что обязан сделать вызывающий (держатель очереди).** Исполнитель не проверяет Плюс: правило 2
 * проверяется до постановки в очередь (`AccountHolder`), а токен лежит только в [DownloadNet].
 * Всё блокирующее идёт на `Dispatchers.IO`; при отмене корутины и при любой ошибке наши файлы
 * задания удаляются под `NonCancellable`. Не удалось удалить — имя файла в тексте ошибки.
 */
object DownloadRunner {
    private val RETRY_STATUSES = setOf(401, 403, 404, 410, 429)
    private const val CHUNK = 64 * 1024

    suspend fun run(job: DownloadJob, env: DownloadEnv): DownloadOutcome {
        val files = TaskFiles()
        val result = try {
            withContext(Dispatchers.IO) { guarded(job, env, files) }
        } catch (e: CancellationException) {
            withContext(NonCancellable) { files.cleanup() }
            throw e
        }
        val left = withContext(NonCancellable) { files.cleanup() }
        if (left.isEmpty()) return result
        return when (result) {
            is DownloadOutcome.Saved -> result.copy(warning = DownloadTexts.leftover(left))
            is DownloadOutcome.Failed -> DownloadOutcome.Failed("${result.text}. ${DownloadTexts.leftover(left)}")
            else -> result
        }
    }

    /** Любой сбой становится понятным [DownloadOutcome.Failed]; отмена идёт дальше. */
    private suspend fun guarded(job: DownloadJob, env: DownloadEnv, files: TaskFiles): DownloadOutcome = try {
        execute(job, env, files)
    } catch (e: CancellationException) {
        throw e
    } catch (e: FolderException) {
        DownloadOutcome.Failed(e.message ?: DownloadTexts.FOLDER_GONE)
    } catch (e: IOException) {
        // Запись остановили отменой: это не ошибка диска.
        currentCoroutineContext().ensureActive()
        env.log("трек ${job.id}: запись, ${e.javaClass.simpleName}")
        DownloadOutcome.Failed(diskText(e))
    } catch (e: SecurityException) {
        DownloadOutcome.Failed(DownloadTexts.FOLDER_GONE)
    } catch (e: Exception) {
        env.log("трек ${job.id}: сбой, ${e.javaClass.simpleName}")
        DownloadOutcome.Failed(DownloadTexts.INTERNAL)
    }

    private fun isNoSpace(e: Throwable): Boolean {
        var current: Throwable? = e
        var depth = 0
        while (current != null && depth++ < 8) {
            val text = current.message.orEmpty()
            if (text.contains("ENOSPC") || text.contains("No space left", ignoreCase = true)) return true
            current = current.cause
        }
        return false
    }

    internal fun diskText(e: Throwable): String = when {
        e is FolderException -> e.message ?: DownloadTexts.disk(e.javaClass.simpleName)
        isNoSpace(e) -> DownloadTexts.NO_SPACE
        e is SecurityException || e is FileNotFoundException -> DownloadTexts.FOLDER_GONE
        else -> DownloadTexts.disk(e.javaClass.simpleName)
    }

    private fun existsAlready(folder: DownloadFolder, stem: String): Boolean {
        val wanted = KNOWN_EXTENSIONS.map { DownloadName.fileName(stem, it) }.toSet()
        return folder.list().any { it.name in wanted }
    }

    /** Создаёт файл; имя, которое выдал провайдер, не то (занято) — `null` (файл остаётся в списке на удаление). */
    private fun createExact(env: DownloadEnv, files: TaskFiles, name: String): FolderFile? {
        val file = env.folder.create(name)
        files.track(file)
        return if (file.name == name) file else null
    }

    private suspend fun execute(job: DownloadJob, env: DownloadEnv, files: TaskFiles): DownloadOutcome {
        env.folder.check()
        if (existsAlready(env.folder, job.stem)) return DownloadOutcome.Existed

        val sourceName = job.stem + TEMP_SUFFIX
        val source = createExact(env, files, sourceName) ?: return DownloadOutcome.Failed(DownloadTexts.TEMP_FAILED)
        files.source = source
        val canRename = source.canRename

        val codec = when (val fetched = download(env, job, files, source, sourceName)) {
            is Fetched.Stop -> return fetched.outcome
            is Fetched.Ok -> fetched.codec
        }

        // Год, номер и обложка: не вышло — файл просто без них; 401 останавливает пачку.
        var tags = job.tags
        when (val meta = env.net.trackMeta(job.id)) {
            MetaResult.Unauthorized -> return DownloadOutcome.Unauthorized
            MetaResult.Failed -> Unit
            is MetaResult.Ok -> tags = Tags(tags.title, tags.artist, tags.album, meta.meta.year, meta.meta.number, tags.cover)
        }
        if (job.cover != null) {
            val cover = try {
                env.net.cover(job.cover)
            } catch (e: CancellationException) {
                throw e
            } catch (_: Exception) {
                null
            }
            if (cover != null) tags = Tags(tags.title, tags.artist, tags.album, tags.year, tags.number, cover)
        }

        val current = files.source ?: return DownloadOutcome.Failed(DownloadTexts.INTERNAL)
        val callerJob = currentCoroutineContext()[Job]
        return current.openRead().use { reader ->
            val plan = probePlan(reader, codec) ?: return@use DownloadOutcome.Failed(FormatTexts.NOT_AUDIO)
            val finalName = DownloadName.fileName(job.stem, plan.format.extension)
            if (existsAlready(env.folder, job.stem)) return@use DownloadOutcome.Existed

            val outName = if (canRename) finalName + TEMP_SUFFIX else finalName
            val output = createExact(env, files, outName)
                // Занято итоговое имя (гонка) — файл уже есть; занято временное — не вышло создать.
                ?: return@use if (canRename) DownloadOutcome.Failed(DownloadTexts.TEMP_FAILED) else DownloadOutcome.Existed

            val result = GuardedOut(output.openWrite(WriteMode.Truncate), callerJob).use { out ->
                transcode(reader, codec, tags, out)
            }
            when (result) {
                is TranscodeResult.Failed -> DownloadOutcome.Failed(result.message)
                is TranscodeResult.Done -> {
                    if (!canRename) {
                        files.release(output)
                        return@use DownloadOutcome.Saved(result.tagged)
                    }
                    // Ещё раз прямо перед переименованием: файл мог появиться за время разбора.
                    if (existsAlready(env.folder, job.stem)) return@use DownloadOutcome.Existed
                    val renamed = try {
                        output.rename(finalName)
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        env.log("трек ${job.id}: переименование, ${e.javaClass.simpleName}")
                        return@use DownloadOutcome.Failed(DownloadTexts.RENAME_FAILED)
                    }
                    // Имя могло отличиться (« (1)», гонка): чужой файл не трогаем, наш считаем сохранённым.
                    files.release(output)
                    DownloadOutcome.Saved(result.tagged)
                        .also { _ -> if (renamed.name != finalName) env.log("трек ${job.id}: имя после переименования отличается") }
                }
            }
        }
    }

    // ------------------------------------------------------------ загрузка

    private suspend fun download(
        env: DownloadEnv,
        job: DownloadJob,
        files: TaskFiles,
        source: FolderFile,
        sourceName: String,
    ): Fetched {
        val sink = Sink(source, source.openWrite(WriteMode.Truncate)) {
            val fresh = createExact(env, files, sourceName) ?: throw FolderException(FolderProblem.Other, DownloadTexts.TEMP_FAILED)
            files.source = fresh
            fresh
        }
        var codec: String? = null
        var last = DownloadTexts.NO_NETWORK
        try {
            for (attempt in 0..env.backoffMs.size) {
                val pause = env.backoffMs.getOrNull(attempt - 1) ?: 0L
                // Каждый повтор — отмена возможна и при нулевой паузе.
                if (pause > 0) delay(pause) else currentCoroutineContext().ensureActive()
                val url = when (val link = env.net.soundLink(job.source)) {
                    is LinkResult.Url -> {
                        codec = link.codec
                        link.url
                    }
                    LinkResult.Unavailable -> return Fetched.Stop(DownloadOutcome.Skipped)
                    LinkResult.Unauthorized -> return Fetched.Stop(DownloadOutcome.Unauthorized)
                    is LinkResult.Error -> {
                        if (!link.network) return Fetched.Stop(DownloadOutcome.Failed(DownloadTexts.NO_LINK))
                        last = DownloadTexts.NO_NETWORK
                        continue
                    }
                }
                when (val step = transfer(env, url, sink)) {
                    Step.Done -> {
                        files.source = sink.file
                        return Fetched.Ok(codec)
                    }
                    is Step.Retry -> {
                        env.log("трек ${job.id}: повтор, ${step.text}")
                        last = step.text
                    }
                    is Step.Fatal -> return Fetched.Stop(step.outcome)
                }
            }
        } finally {
            try {
                sink.out.close()
            } catch (_: IOException) {
                // Закрытие после ошибки: файл удаляется (или итог уже решён).
            }
        }
        return Fetched.Stop(DownloadOutcome.Failed(DownloadTexts.retries(env.backoffMs.size, last)))
    }

    /** Один запрос: докачивает источник с места [Sink.written]. */
    private suspend fun transfer(env: DownloadEnv, url: String, sink: Sink): Step {
        val reply = try {
            env.net.open(url, sink.written)
        } catch (e: IOException) {
            return Step.Retry(DownloadTexts.NO_NETWORK)
        }
        reply.use {
            val status = reply.status
            when {
                // Сервер отдал файл целиком: прежние байты не нужны.
                status == 200 -> if (sink.written > 0) sink.restart()
                status == 206 -> {
                    val start = rangeStart(reply.contentRange)
                    if (start != sink.written) {
                        sink.restart()
                        return Step.Retry(DownloadTexts.WRONG_PLACE)
                    }
                }
                status >= 500 || status in RETRY_STATUSES -> return Step.Retry(DownloadTexts.storage(status))
                else -> return Step.Fatal(DownloadOutcome.Failed(DownloadTexts.unexpected(status)))
            }
            val kind = reply.contentType.orEmpty().lowercase()
            if (kind.startsWith("text/") || kind.contains("json") || kind.contains("xml")) {
                return Step.Fatal(DownloadOutcome.Failed(FormatTexts.NOT_AUDIO))
            }
            val expected = if (reply.contentLength >= 0) sink.written + reply.contentLength else -1L
            val buffer = ByteArray(CHUNK)
            while (true) {
                currentCoroutineContext().ensureActive()
                val count = try {
                    reply.body.read(buffer)
                } catch (e: IOException) {
                    return Step.Retry(DownloadTexts.NO_NETWORK)
                }
                if (count < 0) break
                if (sink.written + count > env.maxBytes) return Step.Fatal(DownloadOutcome.Failed(DownloadTexts.TOO_BIG))
                // Ошибка записи — сбой папки, а не сети: наружу, без повтора.
                sink.out.write(buffer, 0, count)
                sink.written += count
            }
            sink.out.flush()
            return when {
                expected >= 0 && sink.written < expected -> Step.Retry(DownloadTexts.INTERRUPTED)
                sink.written == 0L -> Step.Retry(DownloadTexts.EMPTY)
                else -> Step.Done
            }
        }
    }

    /** Начало диапазона из `bytes 100-199/1000`. */
    internal fun rangeStart(value: String?): Long? {
        val rest = value?.trim()?.removePrefix("bytes ")?.takeIf { value.trim().startsWith("bytes ") } ?: return null
        val range = rest.substringBefore('/', "")
        return range.substringBefore('-', "").trim().toLongOrNull()
    }
}
