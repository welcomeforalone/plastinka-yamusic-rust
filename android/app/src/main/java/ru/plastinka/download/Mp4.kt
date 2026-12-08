package ru.plastinka.download

/** Больше отсчётов в дорожке не принимаем (около 13 часов AAC): защита памяти от битых таблиц. */
internal const val MAX_SAMPLES = 2_000_000

private fun container(detail: String): Nothing = throw FormatException(FormatTexts.container(detail))

/** Список отсчётов дорожки: где лежит, сколько байт и сколько тиков длится. */
internal class SampleList {
    var count = 0
        private set
    var offsets = LongArray(64)
        private set
    var sizes = IntArray(64)
        private set
    var durations = LongArray(64)
        private set

    /** `false`, если у каких-то отсчётов длительность неизвестна: сумма тогда неверна. */
    var durationsKnown = true

    fun add(offset: Long, size: Int, duration: Long) {
        if (count >= MAX_SAMPLES) container("слишком много отсчётов")
        if (count == offsets.size) {
            val grown = offsets.size * 2
            offsets = offsets.copyOf(grown)
            sizes = sizes.copyOf(grown)
            durations = durations.copyOf(grown)
        }
        offsets[count] = offset
        sizes[count] = size
        durations[count] = duration
        count++
    }

    fun totalDuration(): Long {
        var sum = 0L
        for (i in 0 until count) sum += durations[i]
        return sum
    }
}

/** Дорожка FLAC из mp4: параметры, блок STREAMINFO (если есть в `dfLa`) и отсчёты. */
internal class FlacTrack(
    val trackId: Long,
    val timescale: Long,
    /** Из sample entry: каналы, бит на отсчёт, частота (целая часть 16.16). */
    val channels: Int,
    val bits: Int,
    val entryRate: Int,
    val streamInfo: StreamInfo?,
    val samples: SampleList,
)

/** Умолчания фрагмента из `trex`. */
private class Trex(val duration: Long, val size: Long)

/** Разбор mp4: аудиодорожка FLAC и её отсчёты для обычного и фрагментированного файла. */
internal object Mp4 {
    /**
     * Находит дорожку `fLaC` и список её отсчётов. Нет дорожки — [FormatTexts.NO_TRACK],
     * повреждение — [FormatException] с пояснением. Читает только `moov` и `moof`.
     */
    fun readFlacTrack(src: RandomRead): FlacTrack {
        val top = scanTop(src)
        val moovs = top.filter { it.type == "moov" }
        if (moovs.isEmpty()) container("нет moov")
        if (moovs.size > 1) container("несколько moov")
        val moovTop = moovs.first()
        val bin = loadBox(src, moovTop, MOOV_LIMIT)
        val moov = MemBox("moov", 0, moovTop.header, bin.size)

        var found: Candidate? = null
        for (trak in bin.children(moov).filter { it.type == "trak" }) {
            val candidate = candidate(bin, trak) ?: continue
            found = candidate
            break
        }
        val track = found ?: throw FormatException(FormatTexts.NO_TRACK)
        val samples = SampleList()
        track.stbl?.let { tableSamples(bin, it, samples) }
        val trex = trexOf(bin, moov, track.id)
        for (moof in top.filter { it.type == "moof" }) {
            addFragment(loadBox(src, moof, FRAGMENT_LIMIT), moof, samples, track.id, trex)
        }
        return FlacTrack(
            trackId = track.id,
            timescale = track.timescale,
            channels = track.channels,
            bits = track.bits,
            entryRate = track.rate,
            streamInfo = track.streamInfo,
            samples = samples,
        )
    }

    private class Candidate(
        val id: Long,
        val timescale: Long,
        val channels: Int,
        val bits: Int,
        val rate: Int,
        val streamInfo: StreamInfo?,
        val stbl: MemBox?,
    )

    /** Дорожка с sample entry `fLaC`, иначе `null`. */
    private fun candidate(bin: Bin, trak: MemBox): Candidate? {
        val parts = bin.children(trak)
        val tkhd = parts.boxOf("tkhd") ?: return null
        val mdia = parts.boxOf("mdia") ?: return null
        val id = bin.u32(tkhd.payload + if (bin.u8(tkhd.payload) == 1) 20 else 12)
        val mdiaParts = bin.children(mdia)
        val mdhd = mdiaParts.boxOf("mdhd") ?: return null
        val timescale = bin.u32(mdhd.payload + if (bin.u8(mdhd.payload) == 1) 20 else 12)
        val minf = mdiaParts.boxOf("minf") ?: return null
        val stbl = bin.children(minf).boxOf("stbl") ?: return null
        val stsd = bin.children(stbl).boxOf("stsd") ?: return null
        val entry = bin.boxes(stsd.payload + 8, stsd.end).firstOrNull() ?: return null
        if (entry.type != "fLaC") return null

        val e = entry.payload
        val version = bin.u16(e + 8)
        val childStart = when (version) {
            0 -> e + 28
            1 -> e + 28 + 16
            else -> container("неизвестная версия описания звука")
        }
        val channels = bin.u16(e + 16)
        val bits = bin.u16(e + 18)
        val rate = bin.u16(e + 24)
        val dfLa = bin.boxes(childStart, entry.end).boxOf("dfLa")
        return Candidate(id, timescale, channels, bits, rate, dfLa?.let { streamInfoOf(bin, it) }, stbl)
    }

    /** STREAMINFO из `dfLa`: полный бокс, затем блоки метаданных FLAC (заголовок 4 байта). */
    private fun streamInfoOf(bin: Bin, dfLa: MemBox): StreamInfo? {
        var at = dfLa.payload + 4
        while (at + 4 <= dfLa.end) {
            val head = bin.u8(at)
            val length = bin.u24(at + 1)
            if (at + 4 + length > dfLa.end) return null
            if (head and 0x7F == 0 && length == StreamInfo.LENGTH) {
                return StreamInfo.fromBytes(bin.bytes(at + 4, length))
            }
            if (head and 0x80 != 0) return null
            at += 4 + length
        }
        return null
    }

    // ------------------------------------------------------------ обычный mp4

    /** Отсчёты из `stsz` + `stsc` + `stco`/`co64` + `stts`. Нет `stsz` — пусто (фрагментированный файл). */
    private fun tableSamples(bin: Bin, stbl: MemBox, out: SampleList) {
        val parts = bin.children(stbl)
        val stsz = parts.boxOf("stsz") ?: return
        val uniform = bin.u32i(stsz.payload + 4)
        val count = bin.u32i(stsz.payload + 8)
        if (count == 0) return
        if (count > MAX_SAMPLES) container("слишком много отсчётов")
        if (uniform == 0 && !bin.has(stsz.payload + 12, count * 4L)) container("таблица размеров обрывается")

        val stsc = parts.boxOf("stsc") ?: container("нет stsc")
        val runs = bin.u32i(stsc.payload + 4)
        if (!bin.has(stsc.payload + 8, runs * 12L)) container("таблица stsc обрывается")

        val chunkOffsets = chunkOffsets(bin, parts)
        val durations = durations(bin, parts.boxOf("stts"), count, out)

        var index = 0
        for (run in 0 until runs) {
            val at = stsc.payload + 8 + run * 12
            val first = bin.u32(at)
            val perChunk = bin.u32(at + 4)
            val next = if (run + 1 < runs) bin.u32(at + 12) else chunkOffsets.size + 1L
            if (first < 1 || next < first || next - 1 > chunkOffsets.size) container("таблица stsc неверна")
            for (chunk in first until next) {
                var offset = chunkOffsets[(chunk - 1).toInt()]
                for (inChunk in 0 until perChunk) {
                    if (index >= count) container("таблицы отсчётов не сходятся")
                    val size = if (uniform != 0) uniform else bin.u32i(stsz.payload + 12 + index * 4)
                    out.add(offset, size, durations[index])
                    offset += size
                    index++
                }
            }
        }
        if (index != count) container("таблицы отсчётов не сходятся")
    }

    private fun chunkOffsets(bin: Bin, parts: List<MemBox>): LongArray {
        val stco = parts.boxOf("stco")
        val co64 = parts.boxOf("co64")
        val box = stco ?: co64 ?: container("нет stco")
        val wide = stco == null
        val n = bin.u32i(box.payload + 4)
        if (n > MAX_SAMPLES) container("слишком много кусков")
        val width = if (wide) 8 else 4
        if (!bin.has(box.payload + 8, n * width.toLong())) container("таблица смещений обрывается")
        return LongArray(n) { i ->
            val at = box.payload + 8 + i * width
            if (wide) bin.u64(at) else bin.u32(at)
        }
    }

    /** Длительности отсчётов по `stts`; чего не хватает — нули и признак «неизвестно». */
    private fun durations(bin: Bin, stts: MemBox?, count: Int, out: SampleList): LongArray {
        val result = LongArray(count)
        if (stts == null) {
            out.durationsKnown = false
            return result
        }
        val n = bin.u32i(stts.payload + 4)
        if (!bin.has(stts.payload + 8, n * 8L)) container("таблица stts обрывается")
        var index = 0
        for (i in 0 until n) {
            val repeat = bin.u32(stts.payload + 8 + i * 8)
            val delta = bin.u32(stts.payload + 12 + i * 8)
            var k = 0L
            while (k < repeat && index < count) {
                result[index++] = delta
                k++
            }
        }
        if (index < count) out.durationsKnown = false
        return result
    }

    // ------------------------------------------------------ фрагментированный

    private fun trexOf(bin: Bin, moov: MemBox, trackId: Long): Trex {
        val mvex = bin.children(moov).boxOf("mvex") ?: return Trex(0, 0)
        for (trex in bin.children(mvex).filter { it.type == "trex" }) {
            if (bin.u32(trex.payload + 4) == trackId) {
                return Trex(bin.u32(trex.payload + 12), bin.u32(trex.payload + 16))
            }
        }
        return Trex(0, 0)
    }

    /** Добавляет отсчёты дорожки из одного `moof` (загружен целиком в [bin]). */
    private fun addFragment(bin: Bin, moofTop: TopBox, out: SampleList, trackId: Long, trex: Trex) {
        val moof = MemBox("moof", 0, moofTop.header, bin.size)
        var firstTraf = true
        for (traf in bin.children(moof).filter { it.type == "traf" }) {
            val isFirst = firstTraf
            firstTraf = false
            val parts = bin.children(traf)
            val tfhd = parts.boxOf("tfhd") ?: continue
            val p = tfhd.payload
            val flags = bin.u32i(p) and 0xFFFFFF
            if (bin.u32(p + 4) != trackId) continue
            var q = p + 8
            var explicitBase: Long? = null
            if (flags and 0x1 != 0) {
                explicitBase = bin.u64(q)
                q += 8
            }
            if (flags and 0x2 != 0) q += 4
            var defaultDuration = trex.duration
            if (flags and 0x8 != 0) {
                defaultDuration = bin.u32(q)
                q += 4
            }
            var defaultSize = trex.size
            if (flags and 0x10 != 0) defaultSize = bin.u32(q)
            // Без явного смещения база — начало moof (у первого traf или при флаге
            // default-base-is-moof). Иначе база — конец данных прошлого traf: не поддерживаем.
            val base = explicitBase
                ?: if (flags and 0x20000 != 0 || isFirst) moofTop.start else container("раскладка фрагментов не поддерживается")
            var next = base
            for (trun in parts.filter { it.type == "trun" }) {
                next = addRun(bin, trun, base, next, defaultDuration, defaultSize, out)
            }
        }
    }

    /** Один `trun`; возвращает позицию после его данных. */
    private fun addRun(
        bin: Bin,
        trun: MemBox,
        base: Long,
        next: Long,
        defaultDuration: Long,
        defaultSize: Long,
        out: SampleList,
    ): Long {
        val flags = bin.u32i(trun.payload) and 0xFFFFFF
        val n = bin.u32(trun.payload + 4)
        var r = trun.payload + 8
        var pos = next
        if (flags and 0x1 != 0) {
            pos = base + bin.i32(r)
            r += 4
        }
        if (flags and 0x4 != 0) r += 4
        var i = 0L
        while (i < n) {
            var duration = defaultDuration
            if (flags and 0x100 != 0) {
                duration = bin.u32(r)
                r += 4
            }
            var size = defaultSize
            if (flags and 0x200 != 0) {
                size = bin.u32(r)
                r += 4
            }
            if (flags and 0x400 != 0) r += 4
            if (flags and 0x800 != 0) r += 4
            if (size <= 0 || size > Int.MAX_VALUE) container("не задан размер отсчёта")
            if (pos < 0) container("смещение отсчёта отрицательное")
            out.add(pos, size.toInt(), duration)
            pos += size
            i++
        }
        return pos
    }
}
