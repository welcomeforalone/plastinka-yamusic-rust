package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Теги в mp4. Проверка главная: после вставки `meta` смещение каждого отсчёта
 * по-прежнему указывает на те же байты (дорожка fLaC служит просто носителем отсчётов).
 */
class Mp4TagsTest {
    private val frames = (0 until 6).map { fakeFrame(it) }

    private fun tag(file: ByteArray, tags: Tags = sampleTags()): Pair<Boolean, ByteArray> {
        val out = java.io.ByteArrayOutputStream()
        val tagged = Mp4Tags.write(ByteArrayRead(file), tags, out)
        return tagged to out.toByteArray()
    }

    private fun assertSamplesIntact(file: ByteArray) {
        val (tagged, out) = tag(file)
        assertTrue(tagged)
        assertTrue("файл вырос", out.size > file.size)
        val samples = Mp4Fixture.samplesOf(out)
        assertEquals(frames.size, samples.size)
        for (i in frames.indices) assertArrayEquals("отсчёт $i", frames[i], samples[i])
    }

    private fun assertUntouched(file: ByteArray) {
        val (tagged, out) = tag(file)
        assertFalse(tagged)
        assertArrayEquals(file, out)
    }

    @Test
    fun plainWithStcoMoovFirst() = assertSamplesIntact(Mp4Fixture.plain(frames))

    @Test
    fun plainWithCo64AndSeveralChunks() {
        assertSamplesIntact(Mp4Fixture.plain(frames, wide = true))
        assertSamplesIntact(Mp4Fixture.plain(frames, perChunk = 4))
        assertSamplesIntact(Mp4Fixture.plain(frames, wide = true, perChunk = 4))
    }

    @Test
    fun moovAfterDataNeedsNoShift() {
        val file = Mp4Fixture.plain(frames, moovFirst = false)
        assertSamplesIntact(file)
        // Данные до moov остались на тех же местах.
        val (_, out) = tag(file)
        val mdat = indexOf(file, "mdat".toByteArray()) - 4
        assertArrayEquals(file.copyOfRange(0, mdat + 8 + frames.sumOf { it.size }), out.copyOfRange(0, mdat + 8 + frames.sumOf { it.size }))
    }

    @Test
    fun fragmentedWithoutBase() = assertSamplesIntact(Mp4Fixture.fragmented(frames))

    @Test
    fun fragmentedWithExplicitBaseDataOffset() = assertSamplesIntact(Mp4Fixture.fragmented(frames, FragMode(explicitBase = true)))

    @Test
    fun fragmentedWithDefaultBaseIsMoof() = assertSamplesIntact(Mp4Fixture.fragmented(frames, FragMode(defaultBaseIsMoof = true)))

    @Test
    fun fragmentedWithMfraKeepsRandomAccessTable() {
        val file = Mp4Fixture.fragmented(frames, FragMode(explicitBase = true, mfra = true, perFragment = 2))
        assertSamplesIntact(file)
        val (_, out) = tag(file)
        // Смещения moof в tfra указывают на настоящие moof.
        val tfra = indexOf(out, "tfra".toByteArray())
        val bin = Bin(out)
        val n = bin.u32i(tfra + 4 + 4 + 8)
        assertEquals(3, n)
        for (i in 0 until n) {
            val entry = tfra + 4 + 16 + i * 11
            val offset = bin.u32i(entry + 4)
            assertEquals("moof", bin.fourcc(offset + 4))
        }
    }

    @Test
    fun tagsAreReadableBack() {
        val (_, out) = tag(Mp4Fixture.plain(frames), sampleTags(Cover.fromBytes(pngWithSize())))
        val bin = Bin(out)
        val top = bin.boxes(0, bin.size)
        val moov = top.boxOf("moov") ?: error("нет moov")
        val udta = bin.children(moov).boxOf("udta") ?: error("нет udta")
        val meta = bin.children(udta).boxOf("meta") ?: error("нет meta")
        val parts = bin.children(meta, 4)
        val hdlr = parts.boxOf("hdlr") ?: error("нет hdlr")
        assertEquals("mdir", bin.fourcc(hdlr.payload + 8))
        assertEquals("appl", bin.fourcc(hdlr.payload + 12))
        val ilst = parts.boxOf("ilst") ?: error("нет ilst")
        fun value(type: String): Pair<Long, ByteArray> {
            val item = bin.children(ilst).boxOf(type) ?: error("нет $type")
            val data = bin.children(item).boxOf("data") ?: error("нет data")
            return bin.u32(data.payload) to bin.bytes(data.payload + 8, data.end - data.payload - 8)
        }
        assertEquals(1L to "Дурак и молния", value("©nam").let { it.first to String(it.second, Charsets.UTF_8) })
        assertEquals("Король и Шут", String(value("©ART").second, Charsets.UTF_8))
        assertEquals("Камнем по голове", String(value("©alb").second, Charsets.UTF_8))
        assertEquals("1996", String(value("©day").second, Charsets.UTF_8))
        assertArrayEquals(byteArrayOf(0, 0, 0, 13, 0, 0, 0, 0), value("trkn").second)
        val cover = value("covr")
        assertEquals(14L, cover.first)
        assertArrayEquals(pngWithSize(), cover.second)
    }

    @Test
    fun jpegCoverGetsTypeThirteen() {
        val (_, out) = tag(Mp4Fixture.plain(frames))
        val at = indexOf(out, "covr".toByteArray())
        // «covr» (тип), затем бокс data: размер (4), «data» (4), версия и флаги (4).
        assertEquals(13L, Bin(out).u32(at + 12))
    }

    @Test
    fun oldMetaInsideUdtaIsReplacedAndOtherChildrenKept() {
        val base = Mp4Fixture.plain(frames, moovFirst = true)
        val once = tag(base).second
        // Тегаем второй раз: старый meta заменяется, а не копится.
        val twice = tag(once, Tags(title = "Новое", artist = "Другой")).second
        assertEquals(1, countOf(twice, "meta"))
        val samples = Mp4Fixture.samplesOf(twice)
        for (i in frames.indices) assertArrayEquals(frames[i], samples[i])
        assertTrue(indexOf(twice, "Новое".toByteArray()) > 0)
        assertEquals(-1, indexOf(twice, "Дурак".toByteArray()))
    }

    private fun countOf(data: ByteArray, name: String): Int {
        var count = 0
        var at = 0
        while (true) {
            at = indexOf(data, name.toByteArray(), at)
            if (at < 0) return count
            count++
            at += 4
        }
    }

    @Test
    fun otherUdtaChildrenSurvive() {
        // moov с готовым udta, в котором лежит чужой бокс «Xtra».
        val file = Mp4Fixture.plain(frames)
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        val bin = Bin(file)
        val moovSize = bin.u32i(moovAt)
        val xtra = atom("Xtra", ByteArray(20) { 3 })
        val udta = atom("udta", xtra)
        val newMoov = Out().u32(moovSize + udta.size).ascii("moov").bytes(file, moovAt + 8, moovAt + moovSize).bytes(udta).toByteArray()
        // Смещения данных после moov стали больше на размер udta: правим stco вручную.
        val patched = Out().bytes(file, 0, moovAt).bytes(newMoov).bytes(file, moovAt + moovSize, file.size).toByteArray()
        val stco = indexOf(patched, "stco".toByteArray())
        val original = Bin(patched).u32(stco + 4 + 4 + 4)
        patched[stco + 4 + 4 + 4 + 3] = (original + udta.size).toByte()
        patched[stco + 4 + 4 + 4 + 2] = ((original + udta.size) shr 8).toByte()
        assertEquals(frames.size, Mp4Fixture.samplesOf(patched).size)
        val (tagged, out) = tag(patched)
        assertTrue(tagged)
        assertTrue(indexOf(out, "Xtra".toByteArray()) > 0)
        assertEquals(1, countOf(out, "udta"))
        val samples = Mp4Fixture.samplesOf(out)
        for (i in frames.indices) assertArrayEquals(frames[i], samples[i])
    }

    // ------------------------------------------------------- «опасные» раскладки

    @Test
    fun stcoOverflowLeavesFileUntagged() {
        // Смещения у самого предела 32 бит: сдвиг на размер тега их переполнит.
        val file = Mp4Fixture.plain(frames)
        val stco = indexOf(file, "stco".toByteArray())
        val at = stco + 4 + 4 + 4
        val huge = file.copyOf()
        for (k in 0 until 4) huge[at + k] = 0xFF.toByte()
        huge[at + 3] = 0xF0.toByte()
        assertUntouched(huge)
    }

    @Test
    fun sidxBeforeMoovLeavesFileUntagged() {
        val file = Mp4Fixture.plain(frames)
        val ftypEnd = Bin(file).u32i(0)
        val sidx = full("sidx", u32s(1, 44_100, 0, 0, 0, 0))
        val withSidx = Out().bytes(file, 0, ftypEnd).bytes(sidx).bytes(file, ftypEnd, file.size).toByteArray()
        assertUntouched(withSidx)
    }

    @Test
    fun sidxAfterMoovIsFine() {
        val file = Mp4Fixture.fragmented(frames)
        val ftypEnd = Bin(file).u32i(0)
        val moovSize = Bin(file).u32i(ftypEnd)
        val sidx = full("sidx", u32s(1, 44_100, 0, 0, 0, 0))
        val moovEnd = ftypEnd + moovSize
        val withSidx = Out().bytes(file, 0, moovEnd).bytes(sidx).bytes(file, moovEnd, file.size).toByteArray()
        val (tagged, _) = tag(withSidx)
        assertTrue(tagged)
    }

    @Test
    fun twoMoovLeaveFileUntagged() {
        val file = Mp4Fixture.plain(frames)
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        val size = Bin(file).u32i(moovAt)
        val copy = file.copyOfRange(moovAt, moovAt + size)
        assertUntouched(Out().bytes(file, 0, moovAt + size).bytes(copy).bytes(file, moovAt + size, file.size).toByteArray())
    }

    @Test
    fun moofBeforeMoovLeavesFileUntagged() {
        val file = Mp4Fixture.fragmented(frames)
        val ftypEnd = Bin(file).u32i(0)
        val moovSize = Bin(file).u32i(ftypEnd)
        val moovEnd = ftypEnd + moovSize
        val moof = atom("moof", full("mfhd", u32s(1)))
        assertUntouched(Out().bytes(file, 0, ftypEnd).bytes(moof).bytes(file, ftypEnd, file.size).toByteArray().also { assertTrue(moovEnd > 0) })
    }

    @Test
    fun topLevelMetaOrSaioLeavesFileUntagged() {
        val file = Mp4Fixture.plain(frames, moovFirst = false)
        assertUntouched(file + atom("meta", ByteArray(4)))
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        val size = Bin(file).u32i(moovAt)
        val saio = full("saio", u32s(0))
        val badMoov = Out().u32(size + saio.size).ascii("moov").bytes(file, moovAt + 8, moovAt + size).bytes(saio).toByteArray()
        assertUntouched(Out().bytes(file, 0, moovAt).bytes(badMoov).toByteArray())
    }

    @Test
    fun brokenStructureLeavesFileUntagged() {
        val file = Mp4Fixture.plain(frames)
        val broken = file.copyOf()
        // Размер moov за пределом файла.
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        broken[moovAt] = 0x7F
        assertUntouched(broken)
        // Нет moov вовсе.
        assertUntouched(atom("ftyp", "isom".toByteArray(), u32s(0)) + atom("mdat", ByteArray(40)))
    }

    @Test
    fun emptyTagsLeaveFileUntagged() {
        val file = Mp4Fixture.plain(frames)
        val out = java.io.ByteArrayOutputStream()
        assertFalse(Mp4Tags.write(ByteArrayRead(file), Tags(), out))
        assertArrayEquals(file, out.toByteArray())
    }

    @Test
    fun taggedOutputThroughTranscodeIsM4a() {
        val file = Mp4Fixture.plain(frames, entryType = "mp4a", info = null)
        val (result, out) = runTranscode(file, "aac-mp4")
        assertEquals(TranscodeResult.Done(AudioFormat.M4a, true), result)
        assertTrue(out.size > file.size)
        // Звук mp4a в mp4 не трогаем: данные mdat на месте.
        assertTrue(indexOf(out, concat(frames)) > 0)
    }
}
