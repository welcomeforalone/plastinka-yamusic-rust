package ru.plastinka.download

import java.net.URLDecoder

/*
 * Чистая логика держателя очереди (`DownloadHolder`): отсев повторов, переходы «нужна папка /
 * выбор отменён / выбрана / проверена», тексты итога, подпись папки. Без `android.*`, проверяется JUnit.
 */

/** Как `texts::sentence` на десктопе: с заглавной буквы и точкой в конце. */
fun sentence(text: String): String {
    val trimmed = text.trim()
    if (trimmed.isEmpty()) return ""
    val firstLength = Character.charCount(trimmed.codePointAt(0))
    val out = trimmed.substring(0, firstLength).uppercase() + trimmed.substring(firstLength)
    return if (out.last() in ".!?…") out else "$out."
}

/** Текст, когда у всех запрошенных треков нет звука для скачивания (как `download_request` на ПК). */
fun nothingToDownloadText(titles: List<String>): String =
    if (titles.size == 1) "«${titles.first()}» нельзя скачать: у трека нет звука для скачивания"
    else "Нечего скачивать: у этих треков нет звука для скачивания"

/**
 * Итоговый тост пачки. Пачка из одного трека, и он пропущен (нет звука), — текст про этот трек;
 * иначе итог очереди ([summary]) предложением.
 */
fun finalText(summary: String, singleSkippedTitle: String?): String =
    singleSkippedTitle?.let { nothingToDownloadText(listOf(it)) } ?: sentence(summary)

/** Отсев повторов в одной пачке: по номеру трека и по имени файла (два трека с одним именем дали бы занятый `.part`). */
class DownloadDedup {
    private val ids = HashSet<String>()
    private val stems = HashSet<String>()

    /** `true` — трек новый; `false` — такой номер или такое имя уже было (считать «уже скачан»). */
    fun accept(id: String, stem: String): Boolean {
        val newId = ids.add(id)
        val newStem = stems.add(stem)
        return newId && newStem
    }

    fun clear() {
        ids.clear()
        stems.clear()
    }
}

/** Что делать дальше после очередного шага выбора и проверки папки. */
enum class GateAction {
    None,

    /** Открыть системный выбор папки. */
    AskFolder,

    /** Проверить выбранную папку (доступ и список). */
    CheckFolder,

    /** Папка годна: ждавшие треки идут в очередь. */
    Begin,
}

/**
 * Ждущие треки и состояние выбора папки (как `dl.pending` и `dl.picking` на ПК). Пока выбор
 * открыт, новые запросы только добавляются в ожидающие.
 */
class DownloadGate<T> {
    private val pending = ArrayList<T>()
    private var skipped = 0

    var picking = false
        private set

    val hasPending: Boolean get() = pending.isNotEmpty()

    /** Добавляет ждущие треки; [skipped] — пропущенные сразу (без сети). */
    fun add(items: List<T>, skipped: Int = 0) {
        pending.addAll(items)
        this.skipped += skipped
    }

    /** Что делать после запроса «скачать». */
    fun afterRequest(hasFolder: Boolean): GateAction = when {
        picking -> GateAction.None
        !hasFolder -> ask()
        else -> GateAction.CheckFolder
    }

    /** Выбор папки открыт пользователем из настроек (без ждущих треков). */
    fun requestPick(): GateAction = ask()

    private fun ask(): GateAction {
        if (picking) return GateAction.None
        picking = true
        return GateAction.AskFolder
    }

    /** Выбор закончился: [chosen] — папка выбрана (`false` — отмена, ждущие выброшены). */
    fun onPicked(chosen: Boolean): GateAction {
        picking = false
        if (!chosen) {
            clearPending()
            return GateAction.None
        }
        return if (pending.isEmpty()) GateAction.None else GateAction.CheckFolder
    }

    /** Результат проверки папки: годна — начать; нет — снова выбор. */
    fun onChecked(ok: Boolean): GateAction = when {
        pending.isEmpty() -> GateAction.None
        ok -> GateAction.Begin
        else -> ask()
    }

    /** Забирает ждущие треки и число пропущенных сразу. */
    fun take(): Pair<List<T>, Int> {
        val items = pending.toList()
        val count = skipped
        clearPending()
        return items to count
    }

    fun clearPending() {
        pending.clear()
        skipped = 0
    }
}

private const val EXTERNAL_STORAGE = "com.android.externalstorage.documents"
private val SD_VOLUME = Regex("[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}")

/**
 * Понятная подпись папки по адресу дерева SAF [tree]. У `ExternalStorageProvider` идентификатор вида
 * `primary:Music/Plastinka` читается как «Внутренняя память › Music/Plastinka», `XXXX-XXXX:…` —
 * «Карта памяти › …»; иначе берётся [rootName] (имя корня дерева у провайдера) или «Выбранная папка».
 */
fun folderLabel(tree: String, rootName: String?): String {
    val fallback = rootName?.takeIf { it.isNotBlank() } ?: "Выбранная папка"
    val authority = tree.removePrefix("content://").substringBefore('/')
    if (authority != EXTERNAL_STORAGE) return fallback
    val raw = tree.substringAfter("/tree/", "").substringBefore('/')
    if (raw.isEmpty()) return fallback
    val docId = try {
        URLDecoder.decode(raw.replace("+", "%2B"), "UTF-8")
    } catch (_: Exception) {
        return fallback
    }
    val volume = docId.substringBefore(':')
    val path = docId.substringAfter(':', "").trim('/')
    val place = when {
        volume == "primary" -> "Внутренняя память"
        SD_VOLUME.matches(volume) -> "Карта памяти"
        else -> return fallback
    }
    return if (path.isEmpty()) place else "$place › $path"
}
