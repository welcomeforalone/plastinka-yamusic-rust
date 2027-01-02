package ru.plastinka.download

import java.io.Closeable
import java.io.InputStream
import java.io.OutputStream

/*
 * Абстракции исполнителя скачивания: папка и сеть. Без `android.*`, чтобы исполнитель
 * проверялся JUnit на фейках в памяти. Настоящие реализации — в `ru.plastinka.download.platform`
 * (SAF и OkHttp).
 */

/** Окончательный MIME всех файлов, которые мы создаём: провайдер оставляет имя как есть. */
const val FILE_MIME = "application/octet-stream"

/** Суффикс временных файлов: по нему остатки убитого процесса находятся и удаляются. */
const val TEMP_SUFFIX = ".plastinka.part"

/** Расширения, по которым узнаём уже скачанный трек (как `EXTENSIONS` на ПК). */
val KNOWN_EXTENSIONS = listOf("mp3", "m4a", "flac", "aac")

/** Чем плоха папка. */
enum class FolderProblem {
    /** Нет разрешения, папка удалена, носитель вынут. */
    Inaccessible,
    NoSpace,
    Other,
}

/** Сбой папки; [message] безопасен для показа (без адресов и текста чужих исключений). */
class FolderException(val problem: FolderProblem, message: String) : Exception(message)

enum class WriteMode { Truncate, Append }

/** Файл в папке. Все методы блокирующие и могут бросить [FolderException] или `IOException`. */
interface FolderFile {
    /** Имя, которое выдал провайдер (оно может отличаться от запрошенного: « (1)»). */
    val name: String

    /** Провайдер умеет переименовывать (`FLAG_SUPPORTS_RENAME`). */
    val canRename: Boolean

    fun openWrite(mode: WriteMode): OutputStream
    fun openRead(): FileReader

    /** Новое имя файла; возвращает файл под именем, которое выдал провайдер. */
    fun rename(newName: String): FolderFile

    /** `false` — не удалилось (или файла уже нет). */
    fun delete(): Boolean
}

/** Чтение файла с произвольного места; закрыть после использования. */
interface FileReader : RandomRead, Closeable

/** Папка, выбранная пользователем. */
interface DownloadFolder {
    /** Проверка доступа: нет разрешения или папка пропала — [FolderException]. */
    fun check()

    /** Файлы папки (без вложенных папок). */
    fun list(): List<FolderFile>

    /** Создаёт пустой файл с типом [FILE_MIME]. */
    fun create(name: String): FolderFile
}

/** Откуда брать звук. */
sealed interface SoundSource {
    /** Трек Яндекса (сам, копия или замена): ссылка берётся запросом, новая на каждый повтор. */
    data class Track(val id: String) : SoundSource

    /** Прямая ссылка из хранилищ списка FckCensor: хост не меняем, кодека нет. */
    data class Direct(val url: String) : SoundSource
}

sealed interface LinkResult {
    data class Url(val url: String, val codec: String?, val kbps: Int = 0) : LinkResult
    data object Unavailable : LinkResult
    data object Unauthorized : LinkResult

    /** [network] — сбой сети или сервера, стоит повторить. */
    data class Error(val network: Boolean) : LinkResult
}

/** Ответ хранилища на запрос звука. Закрыть после чтения тела. */
class HttpReply(
    val status: Int,
    val contentRange: String?,
    val contentType: String?,
    /** −1 — длина неизвестна. */
    val contentLength: Long,
    val body: InputStream,
    private val onClose: () -> Unit = {},
) : Closeable {
    override fun close() {
        try {
            body.close()
        } finally {
            onClose()
        }
    }
}

/** Год и номер трека для тегов (у `null` — тега нет). */
class TrackMeta(val year: Int?, val number: Int?)

sealed interface MetaResult {
    data class Ok(val meta: TrackMeta) : MetaResult
    data object Unauthorized : MetaResult

    /** Сеть, код, битый ответ: файл сохранится без года и номера. */
    data object Failed : MetaResult
}

/** Сеть исполнителя. Все методы приостанавливаемые и могут блокировать (вызываются на `Dispatchers.IO`). */
interface DownloadNet {
    /** Ссылка на звук; новая на каждый вызов. */
    suspend fun soundLink(source: SoundSource): LinkResult

    /** GET звука с `Range: bytes=[from]-`, если [from] > 0. Сбой сети — `IOException`. */
    suspend fun open(url: String, from: Long): HttpReply

    suspend fun trackMeta(trackId: String): MetaResult

    /** Обложка по шаблону Яндекса (`%%` вместо размера): только JPEG и PNG, иначе `null`. */
    suspend fun cover(template: String): Cover?
}

/** Всё общее для заданий. Токена здесь нет: он только внутри [DownloadNet]. */
class DownloadEnv(
    val folder: DownloadFolder,
    val net: DownloadNet,
    /** Паузы перед повторами, мс (как на ПК: 1, 2, 4 с). Число пауз — число повторов. */
    val backoffMs: List<Long> = listOf(1000L, 2000L, 4000L),
    /** Больше этого не качаем. */
    val maxBytes: Long = MAX_DOWNLOAD_BYTES,
    /** Журнал: только номера треков и вид ошибки, без ссылок. */
    val log: (String) -> Unit = {},
)

const val MAX_DOWNLOAD_BYTES = 1L shl 30
