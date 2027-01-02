package ru.plastinka.offline

import ru.plastinka.data.Track
import java.io.File
import java.io.RandomAccessFile

/**
 * Копии одного аккаунта: `<файлы приложения>/offline/<uid>/`. Файл на трек — байты потока как
 * пришли, имя — номер трека без расширения; рядом `index.json` и снимок «Мне нравится»
 * `likes.json`. Все методы блокирующие и потокобезопасные: не звать на главном потоке до
 * первой загрузки индекса.
 */
class OfflineStore(
    val dir: File,
    private val now: () -> Long = System::currentTimeMillis,
) {
    private var index = OfflineIndex()

    @Volatile
    var loaded = false
        private set

    // ------------------------------------------------------------ индекс

    /** Читает индекс один раз: убирает `.part`, чинит потерянный индекс, удаляет файлы неверного размера. */
    @Synchronized
    fun load() {
        if (loaded) return
        dir.mkdirs()
        val files = dir.listFiles().orEmpty().filter { it.isFile }
        files.filter { it.name.endsWith(PART) || it.name.endsWith(TMP) }.forEach { it.delete() }
        val tracks = files.filter { safeId(it.name) }.associateBy { it.name }
        val saved = readText(INDEX)?.let(OfflineIndexJson::decode)
        index = if (saved == null) {
            // Причины потеряны: считаем скачанным вручную, чтобы ничего не пропало само.
            val likes = readLikes().orEmpty().associateBy { it.id }
            OfflineIndex(
                tracks.mapValues { (id, file) ->
                    OfflineEntry(
                        id = id,
                        reasons = setOf(Reason.Manual),
                        size = file.length(),
                        savedAt = file.lastModified(),
                        track = likes[id],
                    )
                }.filterValues { it.size > 0 },
            )
        } else {
            val good = saved.entries.filter { (id, e) -> safeId(id) && tracks[id]?.length() == e.size }
            saved.copy(entries = good)
        }
        // Всё, чего нет в индексе (неверный размер, запись не дошла до индекса), удаляется.
        tracks.filterKeys { it !in index.entries }.values.forEach { it.delete() }
        loaded = true
        if (saved != index) save()
    }

    @Synchronized
    fun snapshot(): OfflineIndex {
        load()
        return index
    }

    /** Меняет индекс и записывает его. Файлы удалённых из [change] записей удаляются. */
    @Synchronized
    fun update(change: (OfflineIndex) -> OfflineIndex) {
        load()
        val old = index
        val next = change(old)
        if (next == old) return
        index = next
        (old.entries.keys - next.entries.keys).forEach { File(dir, it).delete() }
        save()
    }

    private fun save() {
        writeAtomic(INDEX, OfflineIndexJson.encode(index))
    }

    // ------------------------------------------------------------ файлы

    /** Копия трека с целым файлом. Битая (другой размер) удаляется и не отдаётся. */
    @Synchronized
    fun verified(id: String): OfflineEntry? {
        load()
        val entry = index.entries[id] ?: return null
        if (File(dir, id).length() == entry.size) return entry
        remove(listOf(id))
        return null
    }

    fun fileOf(id: String): File? = if (safeId(id)) File(dir, id) else null

    private val parts = java.util.concurrent.atomic.AtomicLong()

    /**
     * Временный файл загрузки; `null` — номер не годится в имя файла. Имя у каждой попытки своё:
     * отменённая загрузка не удалит файл новой.
     */
    fun partOf(id: String): File? = if (safeId(id)) File(dir, "$id.${parts.incrementAndGet()}$PART") else null

    @Synchronized
    fun remove(ids: Collection<String>) {
        update { it.copy(entries = it.entries - ids.toSet()) }
    }

    /**
     * Загрузка [part] становится копией [entry]: лишнее вытесняется по [planEviction]. `false` —
     * не помещается по лимиту или файл не переименовался; [part] тогда удалён.
     */
    @Synchronized
    fun commit(entry: OfflineEntry, part: File, capBytes: Long, playingId: String?): Boolean {
        load()
        val target = fileOf(entry.id)
        val size = part.length()
        if (target == null || size <= 0) {
            part.delete()
            return false
        }
        val others = index.entries - entry.id
        val plan = planEviction(others.values, capBytes, size, priorityOf(entry), playingId)
        if (!plan.fits) {
            part.delete()
            return false
        }
        target.delete()
        if (!part.renameTo(target)) {
            part.delete()
            remove(listOf(entry.id))
            return false
        }
        update {
            it.copy(
                entries = it.entries - plan.remove.toSet() + (entry.id to entry.copy(size = size)),
                wanted = it.wanted - entry.id,
            )
        }
        return true
    }

    /** Поместилась бы копия такой важности и размера (ничего не удаляет). */
    @Synchronized
    fun hasRoom(bytes: Long, priority: Priority, capBytes: Long, playingId: String?): Boolean {
        load()
        return planEviction(index.entries.values, capBytes, bytes, priority, playingId).fits
    }

    // ------------------------------------------------------------ снимок «Мне нравится»

    fun readLikes(): List<Track>? = readText(LIKES)?.let(OfflineIndexJson::decodeTracks)

    @Synchronized
    fun writeLikes(tracks: List<Track>) {
        dir.mkdirs()
        writeAtomic(LIKES, OfflineIndexJson.encodeTracks(tracks))
    }

    private fun readText(name: String): String? = try {
        File(dir, name).takeIf { it.isFile }?.readText()
    } catch (_: Exception) {
        null
    }

    /** Временный файл и переименование: обрыв не оставляет половину. Сбой записи не роняет. */
    private fun writeAtomic(name: String, text: String) {
        try {
            val tmp = File(dir, name + TMP)
            RandomAccessFile(tmp, "rw").use { out ->
                out.setLength(0)
                out.write(text.toByteArray())
                out.fd.sync()
            }
            val target = File(dir, name)
            if (!tmp.renameTo(target)) {
                target.delete()
                if (!tmp.renameTo(target)) tmp.delete()
            }
        } catch (_: Exception) {
            // Не записалось: при следующем запуске индекс восстановится по файлам.
        }
    }

    companion object {
        private const val INDEX = "index.json"
        private const val LIKES = "likes.json"
        private const val PART = ".part"
        private const val TMP = ".tmp"
        private val SAFE_ID = Regex("[A-Za-z0-9-]{1,64}")

        /** Номер трека годится в имя файла: без точек, разделителей путей и прочего. */
        fun safeId(id: String): Boolean = SAFE_ID.matches(id)
    }
}
