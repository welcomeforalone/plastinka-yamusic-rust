package ru.plastinka.data

import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.provider.Settings
import android.widget.Toast
import androidx.core.content.FileProvider
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.withContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import okhttp3.Call
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import java.io.File
import java.io.IOException
import java.security.MessageDigest

/**
 * Обновления приложения: проверка последнего релиза GitHub и установка APK. Состояние живёт
 * здесь, вне экрана: поворот и уход с экрана загрузку не прерывают, её останавливает только
 * «Отмена». Запросы идут без токена и без заголовка `Authorization`. APK скачивается потоково
 * в `cacheDir/updates/` с одновременным подсчётом SHA-256, под своим именем он появляется
 * только после совпадения суммы; до этого лежит как `.part` и системному установщику не отдаётся.
 * Это не аудио: правило «звук только в памяти» не затронуто.
 */
object UpdateHolder {
    private const val TAG_DIR = "updates"
    private const val PART_NAME = "$UPDATE_APK_NAME.part"

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val main by lazy { Handler(Looper.getMainLooper()) }
    private val _state = MutableStateFlow<UpdateState>(UpdateState.Idle)
    val state: StateFlow<UpdateState> = _state

    private var client: OkHttpClient? = null
    private var appContext: Context? = null

    /** Версия этой сборки (`versionName`). */
    @Volatile
    var installedVersion: String = ""
        private set

    private var job: Job? = null

    private fun dir(context: Context) = File(context.cacheDir, TAG_DIR)

    /** При старте приложения: чистит каталог обновлений (остатки прошлой загрузки). */
    fun init(context: Context, http: OkHttpClient) {
        val app = context.applicationContext
        appContext = app
        // Редиректы ведём сами: хост проверяется на каждом шаге.
        client = http.newBuilder().followRedirects(false).followSslRedirects(false).build()
        installedVersion = try {
            app.packageManager.getPackageInfo(app.packageName, 0).versionName.orEmpty()
        } catch (_: Exception) {
            ""
        }
        Thread {
            try {
                dir(app).deleteRecursively()
            } catch (_: Exception) {
                // Не удалили: следующая загрузка сама почистит каталог.
            }
        }.apply { isDaemon = true }.start()
    }

    // ------------------------------------------------------------- проверка

    /** Кнопка «Проверить обновления». */
    fun checkManual() = check(manual = true)

    /** Автопроверка при запуске: включена, прошло 6 часов, ничего не идёт. */
    fun autoCheckIfDue() {
        if (!Prefs.autoUpdate || !autoCheckDue(Prefs.updateCheckedAt, System.currentTimeMillis())) return
        if (_state.value.busy) return
        Prefs.markUpdateChecked(System.currentTimeMillis())
        check(manual = false)
    }

    private fun check(manual: Boolean) {
        if (manual) {
            val next = _state.value.startCheck() ?: return
            _state.value = next
        } else if (_state.value.busy) {
            return
        }
        scope.launch {
            val result = try {
                Result.success(evaluate(latestRelease(), installedVersion))
            } catch (e: CancellationException) {
                throw e
            } catch (e: UpdateException) {
                Result.failure(e)
            } catch (_: Exception) {
                Result.failure(UpdateException(UpdateTexts.NETWORK))
            }
            var toast: String? = null
            _state.update { state ->
                val (next, version) = state.finishCheck(result, manual)
                toast = version
                next
            }
            // Один тост на версию, и только после автопроверки.
            toast?.takeIf { it != Prefs.updateToasted }?.let { version ->
                Prefs.markUpdateToasted(version)
                toast("Доступна Plastinka $version — Настройки → Обновления")
            }
        }
    }

    /**
     * Последний релиз: API GitHub, через 4 с молчания (или сразу при ошибке) параллельно страница
     * `releases/latest`, ещё через 4 с — сайт проекта. Берётся первый удачный ответ, остальные запросы
     * отменяются. Не ответил ни один адрес — [UpdateTexts.UNREACHABLE].
     */
    private suspend fun latestRelease(): Release = try {
        withBackup(
            UPDATE_BACKUP_AFTER_MS,
            { releaseFromApi() },
            { withBackup(UPDATE_BACKUP_AFTER_MS, { releaseFromPage() }, { releaseFromMirror() }) },
        )
    } catch (e: UpdateException) {
        throw unreachable(e)
    }

    private suspend fun releaseFromApi(): Release {
        val bytes = fetch(updateApiUrl(), "application/vnd.github+json", UPDATE_API_LIMIT)
        return parseRelease(String(bytes, Charsets.UTF_8)) ?: throw UpdateException(UpdateTexts.BAD_RESPONSE)
    }

    /** Страница `releases/latest` переадресует на страницу последнего релиза: тег — в её адресе. Тело не читаем. */
    private suspend fun releaseFromPage(): Release = blocking { slot ->
        open(slot, updateLatestPage(), "text/html").use { response ->
            tagFromPage(response.request.url.toString())?.let(::releaseByTag)
                ?: throw UpdateException(UpdateTexts.NOT_FOUND)
        }
    }

    /** Сайт проекта: в `latest.json` только тег, остальное известно по нему. */
    private suspend fun releaseFromMirror(): Release {
        val bytes = fetch(updateMirrorUrl(), "application/json", UPDATE_API_LIMIT)
        val tag = parseRelease(String(bytes, Charsets.UTF_8))?.tag
        return tag?.let(::releaseByTag) ?: throw UpdateException(UpdateTexts.BAD_RESPONSE)
    }

    // --------------------------------------------------------------- сеть

    /** Текущий вызов OkHttp операции: по отмене корутины его прерывают, иначе блокирующее чтение не остановить. */
    private class CallSlot {
        @Volatile
        var call: Call? = null

        @Volatile
        var cancelled = false

        fun cancel() {
            cancelled = true
            call?.cancel()
        }
    }

    /** Блокирующая сетевая работа в потоке ввода-вывода; отмена корутины отменяет и вызов OkHttp. */
    private suspend fun <T> blocking(block: (CallSlot) -> T): T = coroutineScope {
        val slot = CallSlot()
        val watcher = launch(start = CoroutineStart.UNDISPATCHED) {
            try {
                awaitCancellation()
            } finally {
                slot.cancel()
            }
        }
        try {
            withContext(Dispatchers.IO) { block(slot) }
        } finally {
            watcher.cancel()
        }
    }

    private fun request(url: String, accept: String): Request =
        Request.Builder()
            .url(url)
            .header("User-Agent", "Plastinka/$installedVersion Android")
            .header("Accept", accept)
            .header("X-GitHub-Api-Version", "2022-11-28")
            .get()
            .build()

    /** Сбой ввода-вывода: отмена — [CancellationException], иначе адрес не ответил. */
    private fun networkFailure(slot: CallSlot): Exception =
        if (slot.cancelled) CancellationException("отмена") else UpdateException(UpdateTexts.NETWORK, network = true)

    /**
     * GET без токена с ручными редиректами: до 5, https и хост из списка на каждом шаге.
     * Вызывающий закрывает ответ. Коды 404, 403 и 429 и прочие ошибки — [UpdateException].
     */
    private fun open(slot: CallSlot, url: String, accept: String): Response {
        val http = client ?: throw UpdateException(UpdateTexts.NETWORK)
        var target = url
        var hops = 0
        while (true) {
            if (!urlAllowed(target)) throw UpdateException(UpdateTexts.FOREIGN_REDIRECT)
            val newCall = http.newCall(request(target, accept))
            slot.call = newCall
            if (slot.cancelled) newCall.cancel()
            val response = try {
                newCall.execute()
            } catch (e: IOException) {
                throw networkFailure(slot)
            }
            if (response.code in intArrayOf(301, 302, 303, 307, 308)) {
                val next = response.header("Location")?.let { response.request.url.resolve(it) }
                response.close()
                if (++hops > UPDATE_MAX_REDIRECTS) throw UpdateException(UpdateTexts.TOO_MANY_REDIRECTS)
                target = next?.toString() ?: throw UpdateException(UpdateTexts.BAD_RESPONSE)
                continue
            }
            if (!response.isSuccessful) {
                val code = response.code
                response.close()
                throw UpdateException(
                    when (code) {
                        404 -> UpdateTexts.NOT_FOUND
                        403, 429 -> UpdateTexts.RATE_LIMITED
                        else -> UpdateTexts.http(code)
                    },
                )
            }
            return response
        }
    }

    /** Тело не больше [limit] байт. */
    private suspend fun fetch(url: String, accept: String, limit: Int): ByteArray = blocking { slot ->
        open(slot, url, accept).use { response ->
            val body = response.body ?: throw UpdateException(UpdateTexts.BAD_RESPONSE)
            if (body.contentLength() > limit) throw UpdateException(UpdateTexts.BAD_RESPONSE)
            try {
                val out = java.io.ByteArrayOutputStream()
                val buffer = ByteArray(8 * 1024)
                body.byteStream().use { stream ->
                    while (true) {
                        val n = stream.read(buffer)
                        if (n < 0) break
                        if (out.size() + n > limit) throw UpdateException(UpdateTexts.BAD_RESPONSE)
                        out.write(buffer, 0, n)
                    }
                }
                out.toByteArray()
            } catch (e: IOException) {
                throw networkFailure(slot)
            }
        }
    }

    /**
     * Маленький файл релиза (`.sha256`): с GitHub, а через 4 с молчания или сразу при ошибке
     * параллельно с сайта проекта (первый удачный ответ, второй запрос отменяется).
     */
    private suspend fun fetchSmall(pkg: UpdatePackage, url: String, name: String, limit: Int): ByteArray {
        val accept = "application/octet-stream"
        val mirror = mirrorFileUrl(pkg.tag, name)
        return try {
            if (mirror == null) {
                fetch(url, accept, limit)
            } else {
                withBackup(UPDATE_BACKUP_AFTER_MS, { fetch(url, accept, limit) }, { fetch(mirror, accept, limit) })
            }
        } catch (e: UpdateException) {
            throw unreachable(e)
        }
    }

    // ---------------------------------------------------------- скачивание

    /** Кнопка «Скачать и установить». */
    fun download() {
        val context = appContext ?: return
        val start = _state.value.startDownload() ?: return
        val found = start.found
        val pkg = found.apk ?: return
        _state.value = start
        job = scope.launch {
            val folder = dir(context)
            try {
                runDownload(folder, pkg, found)
                _state.value = UpdateState.Ready(found)
            } catch (e: Exception) {
                cleanup(folder)
                if (e is CancellationException || !currentCoroutineContext().isActive) {
                    _state.value = UpdateState.Available(found)
                } else {
                    _state.value = UpdateState.Failed(failureText(e))
                }
            }
        }
    }

    private fun failureText(e: Exception): String = when {
        e is UpdateException -> e.message ?: UpdateTexts.NETWORK
        e is IOException && (e.message.orEmpty().contains("ENOSPC") || e.message.orEmpty().contains("No space")) ->
            UpdateTexts.NO_SPACE
        e is IOException -> UpdateTexts.NETWORK
        else -> UpdateTexts.NETWORK
    }

    /** Отмена скачивания: частичный файл удаляется, остаётся «Доступна версия». */
    fun cancel() {
        // Отмена корутины отменяет и вызов OkHttp (см. `blocking`), откуда бы ни шло скачивание.
        job?.cancel()
    }

    private fun cleanup(folder: File) {
        try {
            folder.deleteRecursively()
        } catch (_: Exception) {
            // Не удалили: каталог чистится и при старте.
        }
    }

    private suspend fun runDownload(folder: File, pkg: UpdatePackage, found: UpdateAvailable) {
        cleanup(folder)
        if (!folder.mkdirs() && !folder.isDirectory) throw UpdateException(UpdateTexts.WRITE, local = true)
        val expected = parseSha256(String(fetchSmall(pkg, pkg.shaUrl, "${pkg.name}.sha256", UPDATE_SHA_LIMIT), Charsets.UTF_8))
            ?: throw UpdateException(UpdateTexts.BAD_CHECKSUM_FILE)
        if (pkg.size > UPDATE_PACKAGE_LIMIT) throw UpdateException(UpdateTexts.TOO_BIG)
        checkSpace(folder, pkg.size)
        val part = File(folder, PART_NAME)
        // Сам файл параллельно не качаем: сначала GitHub, а ошибка или обрыв — сайт проекта, с нуля.
        var first: UpdateException? = null
        var hex: String? = null
        for (url in listOfNotNull(pkg.url, mirrorFileUrl(pkg.tag, pkg.name))) {
            try {
                hex = streamApk(folder, part, url, pkg, found)
                break
            } catch (e: UpdateException) {
                currentCoroutineContext().ensureActive()
                if (e.local) throw e
                if (first == null) first = e
            }
        }
        if (hex == null) throw unreachable(first ?: UpdateException(UpdateTexts.NETWORK, network = true))
        // Под настоящим именем файл появляется только после совпадения суммы.
        if (!sha256Matches(hex, expected)) throw UpdateException(UpdateTexts.CORRUPT)
        if (!part.renameTo(File(folder, UPDATE_APK_NAME))) throw UpdateException(UpdateTexts.WRITE, local = true)
    }

    /** Одна попытка скачать APK из [url] в `.part` с нуля (прогресс сбрасывается). Возвращает SHA-256 в hex. */
    private suspend fun streamApk(folder: File, part: File, url: String, pkg: UpdatePackage, found: UpdateAvailable): String =
        blocking { slot ->
            val digest = MessageDigest.getInstance("SHA-256")
            _state.value = UpdateState.Downloading(found, 0, pkg.size)
            open(slot, url, "application/octet-stream").use { response ->
                val body = response.body ?: throw UpdateException(UpdateTexts.BAD_RESPONSE)
                val total = body.contentLength().takeIf { it > 0 } ?: pkg.size
                if (total > UPDATE_PACKAGE_LIMIT) throw UpdateException(UpdateTexts.TOO_BIG, local = true)
                checkSpace(folder, total)
                var done = 0L
                var shownAt = 0L
                val buffer = ByteArray(64 * 1024)
                body.byteStream().use { input ->
                    part.outputStream().use { output ->
                        while (true) {
                            if (slot.cancelled) throw CancellationException("отмена")
                            val n = try {
                                input.read(buffer)
                            } catch (e: IOException) {
                                throw networkFailure(slot)
                            }
                            if (n < 0) break
                            done += n
                            if (done > UPDATE_PACKAGE_LIMIT) throw UpdateException(UpdateTexts.TOO_BIG, local = true)
                            digest.update(buffer, 0, n)
                            output.write(buffer, 0, n)
                            val now = System.nanoTime()
                            if (now - shownAt > 250_000_000L) {
                                shownAt = now
                                _state.value = UpdateState.Downloading(found, done, total)
                            }
                        }
                    }
                }
            }
            toHex(digest.digest())
        }

    /** Места нужно вдвое больше файла: сам файл и запас системе на установку. */
    private fun checkSpace(folder: File, size: Long) {
        if (size > 0 && folder.usableSpace < size * 2) throw UpdateException(UpdateTexts.NO_SPACE, local = true)
    }

    // ------------------------------------------------------------ установка

    /**
     * Кнопка «Установить». Нет разрешения «Установка неизвестных приложений» — открываем
     * его страницу, проверенный файл остаётся. [context] — из окна (для запуска экранов).
     */
    fun install(context: Context) {
        val ready = _state.value as? UpdateState.Ready ?: return
        val file = File(dir(context), UPDATE_APK_NAME)
        if (!file.isFile) {
            _state.value = UpdateState.Failed(UpdateTexts.FILE_GONE)
            return
        }
        try {
            if (!context.packageManager.canRequestPackageInstalls()) {
                _state.value = ready.copy(needPermission = true)
                val settings = Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES, Uri.parse("package:${context.packageName}"))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
                context.startActivity(settings)
                return
            }
            val uri = FileProvider.getUriForFile(context, "${context.packageName}.fileprovider", file)
            val intent = Intent(Intent.ACTION_VIEW)
                .setDataAndType(uri, "application/vnd.android.package-archive")
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_ACTIVITY_NEW_TASK)
            context.startActivity(intent)
            _state.value = ready.copy(needPermission = false)
        } catch (_: Exception) {
            Toast.makeText(context.applicationContext, UpdateTexts.INSTALL, Toast.LENGTH_LONG).show()
        }
    }

    private fun toast(text: String) {
        val context = appContext ?: return
        main.post { Toast.makeText(context, text, Toast.LENGTH_LONG).show() }
    }
}
