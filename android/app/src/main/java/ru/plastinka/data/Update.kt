package ru.plastinka.data

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.longOrNull
import kotlinx.coroutines.cancelChildren
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull
import java.security.MessageDigest
import java.util.Locale
import java.util.concurrent.atomic.AtomicBoolean

/**
 * Проверка обновлений: чистая логика без Android. Порт десктопного `src/update.rs`
 * и `src/ui/updates.rs` (правила сравнения версий, ограничения адресов, тексты).
 * Источник — релизы GitHub, запросы без токена (ни Яндекса, ни GitHub).
 */

/** Репозиторий релизов; тот же, что `UPDATE_REPO` на десктопе. */
const val UPDATE_REPO = "welcomeforalone/plastinka-yamusic-rust"

/** Имя APK в релизе; рядом лежит `<имя>.sha256` в формате `sha256sum`. */
const val UPDATE_APK_NAME = "plastinka-android.apk"

const val UPDATE_API_LIMIT = 1024 * 1024
const val UPDATE_SHA_LIMIT = 4096
const val UPDATE_PACKAGE_LIMIT = 300L * 1024 * 1024
const val UPDATE_MAX_REDIRECTS = 5

/** Сайт проекта: запасной адрес проверки и файлов, когда GitHub не отвечает. */
const val UPDATE_MIRROR_HOST = "welcomeforalone.github.io"
const val UPDATE_MIRROR = "https://$UPDATE_MIRROR_HOST/plastinka-yamusic-rust"

/** Сколько ждём ответа адреса, прежде чем параллельно спросить запасной. */
const val UPDATE_BACKUP_AFTER_MS = 4_000L

/** Автопроверка не чаще раза в 6 часов. */
const val UPDATE_EVERY_MS = 6L * 60 * 60 * 1000

fun updateApiUrl(): String = "https://api.github.com/repos/$UPDATE_REPO/releases/latest"

fun updateLatestPage(): String = "https://github.com/$UPDATE_REPO/releases/latest"

/**
 * Ошибка проверки или скачивания с готовым текстом для пользователя. [network] — адрес не ответил
 * (сбой сети или таймаут), а не вернул ошибку: если не ответили все адреса, текст заменяется
 * на [UpdateTexts.UNREACHABLE] ([unreachable]). [local] — сбой у нас (место, запись, размер), другой адрес не поможет.
 */
class UpdateException(message: String, val network: Boolean = false, val local: Boolean = false) :
    Exception(message)

/** Тексты ошибок (как на десктопе, где применимо к телефону). */
object UpdateTexts {
    const val NOT_FOUND = "Релиз не найден: репозиторий закрыт или в нём ещё нет релизов"
    const val RATE_LIMITED = "GitHub временно ограничил число проверок. Повторите позже"
    fun http(code: Int) = "GitHub ответил ошибкой $code"
    const val BAD_RESPONSE = "Не удалось разобрать ответ GitHub"
    const val BAD_CHECKSUM_FILE = "Файл с контрольной суммой повреждён. Обновление не установлено"
    const val CORRUPT = "Файл обновления повреждён (контрольная сумма не совпала). Обновление не установлено"
    const val NO_SPACE = "Не хватает места на устройстве"
    const val NETWORK = "Не удалось связаться с GitHub. Проверьте соединение"
    const val UNREACHABLE =
        "GitHub не отвечает. Если другие сайты открываются, его замедляет провайдер: включите VPN или повторите позже"
    const val TOO_MANY_REDIRECTS = "Слишком много переадресаций"
    const val FOREIGN_REDIRECT = "Переадресация на посторонний адрес запрещена"
    const val TOO_BIG = "Файл обновления слишком большой"
    const val WRITE = "Не удалось сохранить файл обновления"
    const val FILE_GONE = "Файл обновления пропал. Скачайте его заново"
    const val INSTALL = "Не удалось запустить установку"
    const val PERMISSION = "Разрешите Plastinka устанавливать приложения, затем вернитесь и нажмите «Установить» ещё раз"
}

// ------------------------------------------------------------------ версии

private class Version(val parts: List<Long>, val pre: Boolean)

/** Версия без `v` в начале: так её показываем. */
fun cleanVersion(tag: String): String = tag.trim().trimStart('v', 'V')

private fun parseVersion(text: String): Version? {
    // Метаданные сборки (`+...`) на порядок не влияют.
    val noMeta = cleanVersion(text).substringBefore('+')
    val pre = noMeta.contains('-')
    val core = noMeta.substringBefore('-')
    val parts = ArrayList<Long>()
    for (part in core.split('.')) {
        if (part.isEmpty() || !part.all { it in '0'..'9' }) return null
        parts += part.toLongOrNull() ?: return null
    }
    return if (parts.isNotEmpty() && parts.size <= 4) Version(parts, pre) else null
}

/** Новее ли [tag], чем [current]. Пререлиз и неразобранная версия — «нет». */
fun isNewer(current: String, tag: String): Boolean {
    val old = parseVersion(current) ?: return false
    val new = parseVersion(tag) ?: return false
    if (new.pre) return false
    for (i in 0 until maxOf(old.parts.size, new.parts.size)) {
        val a = old.parts.getOrElse(i) { 0L }
        val b = new.parts.getOrElse(i) { 0L }
        if (a != b) return b > a
    }
    return false
}

// ------------------------------------------------------------ разбор ответа

data class ReleaseAsset(val name: String, val url: String, val size: Long)

/** Нужные поля ответа `releases/latest`. */
data class Release(
    val tag: String,
    val htmlUrl: String,
    val draft: Boolean,
    val prerelease: Boolean,
    val assets: List<ReleaseAsset>,
)

/** Файл, который можно скачать и установить. */
data class UpdatePackage(
    val name: String,
    val url: String,
    val shaUrl: String,
    val size: Long,
    /** Тег релиза: по нему строятся адреса файлов на сайте проекта. Пусто — запасного адреса нет. */
    val tag: String = "",
)

/** Найденное обновление. Без [apk] — только страница релиза. */
data class UpdateAvailable(val version: String, val pageUrl: String, val apk: UpdatePackage?)

sealed interface Check {
    /** Новее ничего нет; внутри — версия этой сборки. */
    data class UpToDate(val version: String) : Check
    data class Available(val found: UpdateAvailable) : Check
}

private fun JsonObject.string(key: String): String? =
    (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content

private fun JsonObject.flag(key: String): Boolean? =
    (this[key] as? JsonPrimitive)?.takeIf { !it.isString && it !is JsonNull }?.booleanOrNull

/** `null` — не JSON или нет `tag_name`. Битые элементы `assets` пропускаются. */
fun parseRelease(text: String): Release? {
    val root = try {
        Json.parseToJsonElement(text) as? JsonObject
    } catch (_: Exception) {
        null
    } ?: return null
    val tag = root.string("tag_name") ?: return null
    val assets = (root["assets"] as? JsonArray).orEmpty().mapNotNull { element ->
        val obj = element as? JsonObject ?: return@mapNotNull null
        val name = obj.string("name") ?: return@mapNotNull null
        val url = obj.string("browser_download_url") ?: return@mapNotNull null
        val size = ((obj["size"] as? JsonPrimitive)?.takeIf { !it.isString }?.longOrNull ?: 0L).coerceAtLeast(0)
        ReleaseAsset(name, url, size)
    }
    return Release(
        tag = tag,
        htmlUrl = root.string("html_url").orEmpty(),
        draft = root.flag("draft") ?: false,
        prerelease = root.flag("prerelease") ?: false,
        assets = assets,
    )
}

/** Первое слово файла `.sha256` (формат `sha256sum`): ровно 64 hex-символа, в нижнем регистре. */
fun parseSha256(text: String): String? {
    val word = text.trim().split(Regex("\\s+")).firstOrNull().orEmpty()
    return word.takeIf { it.length == 64 && it.all { c -> c in '0'..'9' || c in 'a'..'f' || c in 'A'..'F' } }
        ?.lowercase(Locale.ROOT)
}

fun toHex(bytes: ByteArray): String = bytes.joinToString("") { String.format(Locale.ROOT, "%02x", it) }

fun sha256Hex(bytes: ByteArray): String = toHex(MessageDigest.getInstance("SHA-256").digest(bytes))

/** Сумма совпала с ожидаемой (без учёта регистра). */
fun sha256Matches(actualHex: String, expected: String): Boolean =
    actualHex.trim().equals(expected.trim(), ignoreCase = true)

// ------------------------------------------------------------------- адреса

/** Хост из списка разрешённых: GitHub, его хранилища файлов и сайт проекта. */
fun hostAllowed(host: String): Boolean {
    val h = host.lowercase(Locale.ROOT)
    return h == "github.com" || h == "api.github.com" || h == UPDATE_MIRROR_HOST ||
        h.endsWith(".githubusercontent.com")
}

/** Последний релиз по данным сайта проекта: `{"tag_name":"v1.0.2"}`. */
fun updateMirrorUrl(): String = "$UPDATE_MIRROR/latest.json"

/**
 * Тег, который можно подставить в адрес: версия (`v1.0.2`, допустимы `-` и `+` дальше) из
 * безопасных знаков, без `/` и точек-переходов.
 */
fun tagUsable(tag: String): Boolean =
    tag.isNotEmpty() && tag.length <= 64 && parseVersion(tag) != null &&
        tag.all { it in '0'..'9' || it in 'a'..'z' || it in 'A'..'Z' || it == '.' || it == '-' || it == '+' }

/** Тот же файл релиза на сайте проекта; `null` — тег не похож на версию. */
fun mirrorFileUrl(tag: String, name: String): String? =
    if (tagUsable(tag)) "$UPDATE_MIRROR/dl/$tag/$name" else null

/**
 * Релиз по одному тегу: имя APK постоянно, поэтому адреса известны и без API. Тег, не
 * похожий на версию, не подходит.
 */
fun releaseByTag(tag: String): Release? {
    if (!tagUsable(tag)) return null
    val base = "https://github.com/$UPDATE_REPO/releases"
    val assets = listOf(UPDATE_APK_NAME, "$UPDATE_APK_NAME.sha256").map { name ->
        ReleaseAsset(name, "$base/download/$tag/$name", 0L)
    }
    return Release(tag, "$base/tag/$tag", draft = false, prerelease = false, assets = assets)
}

/** Тег из адреса страницы релиза: `…/releases/tag/v1.0.2`. */
fun tagFromPage(url: String): String? {
    val parsed = url.toHttpUrlOrNull() ?: return null
    val path = parsed.encodedPath
    val tag = path.substringAfter("/releases/tag/", "")
    return tag.takeIf { it.isNotEmpty() && !it.contains('/') }
}

/** Ошибка сети у адреса — для пользователя «не ответил ни один адрес»; прочие ошибки остаются. */
fun unreachable(error: UpdateException): UpdateException =
    if (error.network) UpdateException(UpdateTexts.UNREACHABLE, network = true) else error

/**
 * Ответ [main], а если он не пришёл за [waitMs] или пришёл с ошибкой — первый удачный из [main] и
 * [backup] (запасной стартует параллельно, остальное отменяется, в том числе вызовы OkHttp, которые
 * следят за отменой). Не вышло ничего — ошибка [main]. Как `with_backup` на десктопе.
 */
suspend fun <T : Any> withBackup(waitMs: Long, main: suspend () -> T, backup: suspend () -> T): T = coroutineScope {
    val results = Channel<Pair<Boolean, Result<T>>>(Channel.UNLIMITED)
    // Таймер и разбор ошибки могут идти в разных потоках: запасной стартует один раз.
    val backupStarted = AtomicBoolean(false)
    fun startBackup() {
        if (backupStarted.compareAndSet(false, true)) {
            launch { results.send(false to runCatchingKeepCancel { backup() }) }
        }
    }
    launch { results.send(true to runCatchingKeepCancel { main() }) }
    val timer = launch {
        delay(waitMs)
        startBackup()
    }
    var mainError: Throwable? = null
    var backupFailed = false
    var winner: T? = null
    while (winner == null) {
        val (isMain, result) = results.receive()
        if (result.isSuccess) {
            winner = result.getOrThrow()
            continue
        }
        if (isMain) {
            mainError = result.exceptionOrNull()
            startBackup()
        } else {
            backupFailed = true
        }
        val error = mainError
        if (error != null && backupFailed) throw error
    }
    timer.cancel()
    coroutineContext.cancelChildren()
    winner
}

/** Как `runCatching`, но отмену корутины не глотает. */
private inline fun <T> runCatchingKeepCancel(block: () -> T): Result<T> = try {
    Result.success(block())
} catch (e: kotlinx.coroutines.CancellationException) {
    throw e
} catch (e: Exception) {
    Result.failure(e)
}

/** Можно ли ходить на адрес: только https и разрешённый хост. */
fun urlAllowed(url: String): Boolean {
    val parsed = url.toHttpUrlOrNull() ?: return false
    return parsed.scheme == "https" && hostAllowed(parsed.host)
}

/** Решает, есть ли обновление и что можно скачать. */
fun evaluate(release: Release, current: String): Check {
    if (release.draft || release.prerelease || !isNewer(current, release.tag)) return Check.UpToDate(current)
    val page = if (urlAllowed(release.htmlUrl)) release.htmlUrl else updateLatestPage()
    val apk = pickApk(release)
    return Check.Available(UpdateAvailable(cleanVersion(release.tag), page, apk))
}

/** APK и его `.sha256`; нет любого из двух (или адрес не наш) — `null`, останется страница релиза. */
fun pickApk(release: Release): UpdatePackage? {
    fun find(name: String) = release.assets.firstOrNull { it.name == name && urlAllowed(it.url) }
    val apk = find(UPDATE_APK_NAME) ?: return null
    val sum = find("$UPDATE_APK_NAME.sha256") ?: return null
    return UpdatePackage(apk.name, apk.url, sum.url, apk.size, release.tag)
}

/** Пора ли делать автопроверку: прошло 6 часов; метка из будущего (сбились часы) — тоже пора. */
fun autoCheckDue(lastMs: Long, nowMs: Long): Boolean =
    lastMs <= 0 || nowMs < lastMs || nowMs - lastMs >= UPDATE_EVERY_MS

// ----------------------------------------------------------------- состояние

/** Что сейчас с обновлением. В настройки не пишется. */
sealed interface UpdateState {
    data object Idle : UpdateState
    data object Checking : UpdateState
    data class UpToDate(val version: String) : UpdateState
    data class Available(val found: UpdateAvailable) : UpdateState
    data class Downloading(val found: UpdateAvailable, val done: Long, val total: Long) : UpdateState

    /** Скачано и проверено; [needPermission] — ждём разрешения «Установка неизвестных приложений». */
    data class Ready(val found: UpdateAvailable, val needPermission: Boolean = false) : UpdateState
    data class Failed(val text: String) : UpdateState
}

/** Идёт проверка или скачивание: новые не начинаем. */
val UpdateState.busy: Boolean get() = this is UpdateState.Checking || this is UpdateState.Downloading

private fun megabytes(bytes: Long): String =
    String.format(Locale.ROOT, "%.1f", bytes / (1024.0 * 1024.0)).replace('.', ',')

/** Строка состояния. */
fun UpdateState.status(): String = when (this) {
    UpdateState.Idle -> "Проверьте, нет ли новой версии"
    UpdateState.Checking -> "Проверяем…"
    is UpdateState.UpToDate -> "У вас последняя версия $version"
    is UpdateState.Available -> "Доступна версия ${found.version}"
    is UpdateState.Downloading ->
        if (total > 0) "Скачиваем… ${megabytes(done)} из ${megabytes(total)} МБ" else "Скачиваем… ${megabytes(done)} МБ"
    is UpdateState.Ready ->
        if (needPermission) UpdateTexts.PERMISSION else "Файл скачан и проверен. Нажмите «Установить»"
    is UpdateState.Failed -> text
}

/** Подпись строки «Обновления» на главной настройках. */
fun UpdateState.summary(installed: String): String = when (this) {
    is UpdateState.Available -> "Доступна версия ${found.version}"
    is UpdateState.Downloading -> "Доступна версия ${found.version}"
    is UpdateState.Ready -> "Доступна версия ${found.version}"
    else -> "Версия $installed"
}

/** Кнопка «Проверить обновления»: `null` — уже что-то идёт. */
fun UpdateState.startCheck(): UpdateState? = if (busy) null else UpdateState.Checking

/**
 * Итог проверки. [manual] — по кнопке: результат и ошибка показываются всегда. Автоматическая
 * проверка молча ждёт, если что-то идёт, и ошибок не показывает. Вторая часть пары — версия,
 * о которой стоит сообщить тостом (только для автоматической проверки).
 */
fun UpdateState.finishCheck(result: Result<Check>, manual: Boolean): Pair<UpdateState, String?> {
    if (manual) {
        if (this != UpdateState.Checking) return this to null
    } else if (busy || this is UpdateState.Ready) {
        return this to null
    }
    val check = result.getOrElse { error ->
        return (if (manual) UpdateState.Failed(error.message ?: UpdateTexts.NETWORK) else this) to null
    }
    return when (check) {
        is Check.UpToDate -> UpdateState.UpToDate(check.version) to null
        is Check.Available -> UpdateState.Available(check.found) to (if (manual) null else check.found.version)
    }
}

/** Кнопка «Скачать и установить»: что скачивать. `null` — скачивать нечего. */
fun UpdateState.startDownload(): UpdateState.Downloading? {
    val found = (this as? UpdateState.Available)?.found ?: return null
    if (found.apk == null) return null
    return UpdateState.Downloading(found, 0, found.apk.size)
}
