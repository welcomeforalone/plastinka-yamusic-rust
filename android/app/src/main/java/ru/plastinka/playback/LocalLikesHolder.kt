package ru.plastinka.playback

import android.widget.Toast
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import ru.plastinka.Diagnostics
import ru.plastinka.PlastinkaApp
import ru.plastinka.data.LocalLikes
import ru.plastinka.data.LocalLikesFile
import ru.plastinka.offline.OfflineHolder
import java.io.File
import java.util.concurrent.Executors

/**
 * Местные сердца приложения: один на процесс, чтобы сердце работало и из шторки без окна.
 * Состояние трогается с главного потока; файл читается и пишется в своём потоке строго по порядку
 * нажатий, поэтому поздняя запись не затирается ранней. При выходе из аккаунта файл остаётся:
 * сердца разложены по аккаунтам.
 */
object LocalLikesHolder {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val disk = Executors.newSingleThreadExecutor { r -> Thread(r, "local-likes").apply { isDaemon = true } }
        .asCoroutineDispatcher()
    private var app: PlastinkaApp? = null
    private var file: LocalLikesFile? = null

    private val _likes = MutableStateFlow<LocalLikes?>(null)

    /** `null` — файл ещё не прочитан или не читается: ничего не пишем. */
    val likes: StateFlow<LocalLikes?> = _likes

    private var readError = false

    /** Номера «Мне нравится» по порядку, как на экране; `null` — список ещё не загружен. */
    var listIds: List<String>? = null

    fun init(app: PlastinkaApp) {
        this.app = app
        val file = LocalLikesFile(File(app.filesDir, LocalLikesFile.FILE_NAME))
        this.file = file
        scope.launch {
            val read = withContext(disk) { runCatching { file.read() } }
            read.onSuccess { _likes.value = it }.onFailure {
                readError = true
                Diagnostics.event("местные сердца не прочитаны: ${it.javaClass.simpleName}")
                toast("Не удалось прочитать ${LocalLikesFile.FILE_NAME}: свои отметки «Нравится» не меняются")
            }
        }
    }

    /** Сердце трека, которого в Яндексе нет. Сеть не нужна, в аккаунт ничего не уходит. */
    fun toggle(trackId: String) {
        val uid = AccountHolder.uid ?: AccountHolder.offlineUid?.takeIf { AccountHolder.offlineAllows() } ?: return
        val current = _likes.value
        val list = listIds
        val file = file
        if (current == null || list == null || file == null) {
            toast(if (readError) "Не удалось прочитать ${LocalLikesFile.FILE_NAME}" else "«Мне нравится» ещё не загрузилось")
            return
        }
        val target = !QueueHolder.likedIds.value.contains(trackId)
        val next = current.set(uid, trackId, target, list)
        _likes.value = next
        listIds = if (target) listOf(trackId) + list.filter { it != trackId } else list.filter { it != trackId }
        QueueHolder.setLike(trackId, target)
        scope.launch {
            val saved = withContext(disk) { runCatching { file.write(next) } }
            saved.onFailure {
                Diagnostics.event("местные сердца не записаны: ${it.javaClass.simpleName}")
                toast("Не удалось сохранить «Нравится»")
            }
        }
        OfflineHolder.onLikeSourcesChanged()
    }

    private fun toast(text: String) {
        app?.let { Toast.makeText(it, text, Toast.LENGTH_SHORT).show() }
    }
}
