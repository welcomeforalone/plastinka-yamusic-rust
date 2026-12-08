package ru.plastinka.download

import java.io.OutputStream

/**
 * Теги в mp4 (AAC): `moov/udta/meta` с `hdlr` (`mdir`, `appl`) и `ilst`. Если `moov` стоит
 * раньше данных, всё после него сдвигается: правятся `stco`/`co64`, base-data-offset в
 * `tfhd` и смещения в `tfra` (`mfra`). Раскладка непонятная или опасная, смещение не
 * помещается в `stco` — файл пишется **без тегов**, байты звука целы. Весь план строится
 * до записи, так что в [OutputStream] не попадает полуготовый файл.
 */
internal object Mp4Tags {
    /** Боксы, которые нельзя оставлять перед `moov`: на них ссылаются смещения, которые мы не правим. */
    private val UNSAFE_BEFORE_MOOV = setOf("moof", "sidx", "ssix", "mfra")

    /** Контейнеры внутри `moov`, куда заходим искать опасные боксы и таблицы смещений. */
    private val CONTAINERS = setOf("trak", "mdia", "minf", "stbl", "edts", "dinf", "mvex")

    private const val U32_MAX = 0xFFFFFFFFL

    private class Patch(val position: Long, val bytes: ByteArray)

    private class Layout(val moov: TopBox, val newMoov: ByteArray, val patches: List<Patch>)

    /** Пишет файл с тегами (`true`) или как есть (`false`). `IOException` — сбой записи. */
    fun write(source: RandomRead, tags: Tags, out: OutputStream): Boolean {
        val layout = try {
            plan(source, tags)
        } catch (_: FormatException) {
            null
        }
        if (layout == null) {
            source.copyRange(0, source.size, out)
            return false
        }
        source.copyRange(0, layout.moov.start, out)
        out.write(layout.newMoov)
        var at = layout.moov.end
        for (patch in layout.patches) {
            source.copyRange(at, patch.position - at, out)
            out.write(patch.bytes)
            at = patch.position + patch.bytes.size
        }
        source.copyRange(at, source.size - at, out)
        return true
    }

    private fun plan(source: RandomRead, tags: Tags): Layout? {
        val top = scanTop(source)
        // Ровно один moov: с двумя непонятно, какой из них главный.
        val moov = top.singleOrNull { it.type == "moov" } ?: return null
        for (box in top) {
            if (box.type == "meta") return null
            if (box.start < moov.start && box.type in UNSAFE_BEFORE_MOOV) return null
        }
        val bin = loadBox(source, moov, MOOV_LIMIT)
        val root = MemBox("moov", 0, moov.header, bin.size)
        val children = bin.children(root)
        // Хвост moov, который не разобрался в боксы, мы потеряли бы при пересборке.
        if (children.lastOrNull()?.end != root.end) return null

        val chunkTables = ArrayList<MemBox>()
        scan(bin, root, 0, chunkTables)

        val meta = metaBox(tags) ?: return null
        val oldUdta = children.boxOf("udta")
        val udtaBody = Out()
        if (oldUdta != null) {
            for (child in bin.children(oldUdta)) {
                if (child.type != "meta") udtaBody.bytes(bin.data, child.start, child.end)
            }
        }
        val newUdta = box("udta", udtaBody.bytes(meta).toByteArray())

        var payloadSize = if (oldUdta == null) newUdta.size.toLong() else 0L
        for (child in children) payloadSize += if (child === oldUdta) newUdta.size else child.end - child.start
        val newTotal = moov.header + payloadSize
        if (moov.header == 8 && newTotal > U32_MAX) return null
        val delta = newTotal - moov.size

        if (!patchChunkTables(bin, chunkTables, moov, delta)) return null
        val patches = fragmentPatches(source, top, moov, delta) ?: return null

        val header = Out()
        if (moov.header == 16) header.u32(1).ascii("moov").u64(newTotal) else header.u32(newTotal).ascii("moov")
        val assembled = Out().bytes(header.toByteArray())
        for (child in children) {
            if (child === oldUdta) assembled.bytes(newUdta) else assembled.bytes(bin.data, child.start, child.end)
        }
        if (oldUdta == null) assembled.bytes(newUdta)
        return Layout(moov, assembled.toByteArray(), patches)
    }

    /** Ищет таблицы смещений и опасные боксы (`saio`, `iloc` с абсолютными смещениями). */
    private fun scan(bin: Bin, parent: MemBox, depth: Int, chunkTables: MutableList<MemBox>) {
        if (depth > MAX_DEPTH) throw FormatException("слишком глубокая вложенность")
        for (child in bin.children(parent)) {
            when {
                child.type == "stco" || child.type == "co64" -> chunkTables.add(child)
                child.type == "saio" || child.type == "iloc" -> throw FormatException("опасная раскладка")
                child.type in CONTAINERS -> scan(bin, child, depth + 1, chunkTables)
                // Старый meta внутри udta заменим; чужой meta рядом с iloc не трогаем.
                child.type == "meta" && parent.type != "udta" ->
                    if (bin.children(child, 4).any { it.type == "iloc" }) throw FormatException("опасная раскладка")
            }
        }
    }

    /** Правит `stco` и `co64` в [bin] на [delta]. `false` — не получилось (переполнение или смещение внутри moov). */
    private fun patchChunkTables(bin: Bin, tables: List<MemBox>, moov: TopBox, delta: Long): Boolean {
        for (table in tables) {
            val wide = table.type == "co64"
            val width = if (wide) 8 else 4
            val n = bin.u32i(table.payload + 4)
            if (!bin.has(table.payload + 8, n * width.toLong())) return false
            for (i in 0 until n) {
                val at = table.payload + 8 + i * width
                val value = if (wide) bin.u64(at) else bin.u32(at)
                if (value >= moov.start && value < moov.end) return false
                if (value < moov.end) continue
                val moved = value + delta
                if (moved < 0 || (!wide && moved > U32_MAX)) return false
                val bytes = if (wide) Out().u64(moved).toByteArray() else Out().u32(moved).toByteArray()
                System.arraycopy(bytes, 0, bin.data, at, width)
            }
        }
        return true
    }

    /** Правки после `moov`: base-data-offset в `tfhd` и смещения в `tfra`. `null` — небезопасно. */
    private fun fragmentPatches(source: RandomRead, top: List<TopBox>, moov: TopBox, delta: Long): List<Patch>? {
        val patches = ArrayList<Patch>()
        for (box in top) {
            if (box.start < moov.end) continue
            when (box.type) {
                "moof" -> {
                    val bin = loadBox(source, box, FRAGMENT_LIMIT)
                    val moof = MemBox("moof", 0, box.header, bin.size)
                    for (traf in bin.children(moof).filter { it.type == "traf" }) {
                        val tfhd = bin.children(traf).boxOf("tfhd") ?: continue
                        if (bin.u32i(tfhd.payload) and 0x1 == 0) continue
                        val at = tfhd.payload + 8
                        val base = bin.u64(at)
                        if (base >= moov.start && base < moov.end) return null
                        if (base >= moov.end) patches.add(Patch(box.start + at, Out().u64(base + delta).toByteArray()))
                    }
                }
                "mfra" -> {
                    val bin = loadBox(source, box, FRAGMENT_LIMIT)
                    val mfra = MemBox("mfra", 0, box.header, bin.size)
                    for (tfra in bin.children(mfra).filter { it.type == "tfra" }) {
                        if (!tfraPatches(bin, tfra, box.start, moov, delta, patches)) return null
                    }
                }
            }
        }
        return patches
    }

    private fun tfraPatches(bin: Bin, tfra: MemBox, boxStart: Long, moov: TopBox, delta: Long, out: MutableList<Patch>): Boolean {
        val wide = bin.u8(tfra.payload) == 1
        val sizes = bin.u32i(tfra.payload + 8)
        val inTraf = (sizes shr 4 and 3) + 1
        val inTrun = (sizes shr 2 and 3) + 1
        val inSample = (sizes and 3) + 1
        val n = bin.u32i(tfra.payload + 12)
        val timeWidth = if (wide) 8 else 4
        val entry = timeWidth * 2 + inTraf + inTrun + inSample
        if (!bin.has(tfra.payload + 16, n * entry.toLong())) return false
        for (i in 0 until n) {
            val at = tfra.payload + 16 + i * entry + timeWidth
            val value = if (wide) bin.u64(at) else bin.u32(at)
            if (value >= moov.start && value < moov.end) return false
            if (value < moov.end) continue
            val moved = value + delta
            if (moved < 0 || (!wide && moved > U32_MAX)) return false
            val bytes = if (wide) Out().u64(moved).toByteArray() else Out().u32(moved).toByteArray()
            out.add(Patch(boxStart + at, bytes))
        }
        return true
    }

    // ------------------------------------------------------------------ теги

    private fun dataBox(flags: Int, value: ByteArray): ByteArray =
        box("data", Out().u32(flags).u32(0).bytes(value).toByteArray())

    private fun textItem(type: String, value: String?, items: MutableList<ByteArray>) {
        if (value.isNullOrBlank()) return
        items.add(box(type, dataBox(1, value.toByteArray(Charsets.UTF_8))))
    }

    /** `meta` с `hdlr` и `ilst`; `null` — нечего писать. */
    private fun metaBox(tags: Tags): ByteArray? {
        val items = ArrayList<ByteArray>()
        textItem("©nam", tags.title, items)
        textItem("©ART", tags.artist, items)
        textItem("©alb", tags.album, items)
        textItem("©day", tags.year?.toString(), items)
        // trkn: тип 0, байты «0, 0, номер (2), всего (2), 0, 0»; всего неизвестно — 0.
        tags.number?.takeIf { it in 1..0xFFFF }?.let { number ->
            items.add(box("trkn", dataBox(0, Out().u16(0).u16(number).u16(0).u16(0).toByteArray())))
        }
        tags.cover?.let { cover ->
            val kind = if (cover.mime == Cover.PNG) 14 else 13
            items.add(box("covr", dataBox(kind, cover.data)))
        }
        if (items.isEmpty()) return null
        val ilst = box("ilst", items.fold(Out()) { acc, item -> acc.bytes(item) }.toByteArray())
        val hdlr = box("hdlr", Out().u32(0).u32(0).ascii("mdir").ascii("appl").u32(0).u32(0).u8(0).toByteArray())
        return box("meta", Out().u32(0).bytes(hdlr).bytes(ilst).toByteArray())
    }
}
