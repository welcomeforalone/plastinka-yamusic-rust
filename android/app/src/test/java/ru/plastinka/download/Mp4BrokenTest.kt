package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.util.Random

/** Битые данные дают понятную ошибку или файл без тегов, но не исключение индексации. */
class Mp4BrokenTest {
    private val frames = (0 until 4).map { fakeFrame(it) }

    private fun ftyp() = atom("ftyp", "isom".toByteArray(), u32s(0x200))

    private fun failed(file: ByteArray, codec: String = "flac-mp4"): String =
        (runTranscode(file, codec).first as TranscodeResult.Failed).message

    @Test
    fun boxSizePastEndOfFileIsAnError() {
        val file = Mp4Fixture.plain(frames)
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        val broken = file.copyOf().also { it[moovAt + 3] = 0x7F }
        assertTrue(failed(broken).startsWith("не удалось прочитать контейнер FLAC"))
        // Хвост файла отрезан: moov выходит за границу.
        assertTrue(failed(file.copyOfRange(0, file.size - 10).let { it.copyOf(moovAt + 20) }).isNotEmpty())
    }

    @Test
    fun boxSmallerThanHeaderIsAnError() {
        for (size in listOf(0L, 1L, 2L, 7L)) {
            val bad = ftyp() + Out().u32(size).ascii("free").bytes(ByteArray(8)).toByteArray()
            val message = failed(bad)
            // Размер 0 — «до конца файла» и допустим; остальное — ошибка. Но дальше moov всё равно нет.
            assertTrue("size=$size: $message", message.isNotEmpty())
        }
        assertTrue(failed(ftyp() + Out().u32(5).ascii("moov").bytes(ByteArray(8)).toByteArray()).startsWith("не удалось"))
    }

    @Test
    fun sixtyFourBitSizeIsReadAndTruncatedOneIsAnError() {
        // size=1: настоящий размер в 64 битах после типа.
        val big = Out().u32(1).ascii("free").u64(16 + 4).bytes(ByteArray(4)).toByteArray()
        // В конец, чтобы не сдвигать смещения данных.
        val ok = Mp4Fixture.plain(frames) + big
        assertTrue(runTranscode(ok, "flac-mp4").first is TranscodeResult.Done)
        val cut = ftyp() + Out().u32(1).ascii("moov").u32(0).toByteArray()
        assertTrue(failed(cut).startsWith("не удалось"))
        val hugeSize = ftyp() + Out().u32(1).ascii("moov").u64(Long.MAX_VALUE).toByteArray()
        assertTrue(failed(hugeSize).startsWith("не удалось"))
    }

    @Test
    fun moovCoveringRestOfFileWithSizeZero() {
        val file = Mp4Fixture.plain(frames, moovFirst = false)
        val moovAt = indexOf(file, "moov".toByteArray()) - 4
        val zero = file.copyOf().also { for (k in 0 until 4) it[moovAt + k] = 0 }
        assertTrue(runTranscode(zero, "flac-mp4").first is TranscodeResult.Done)
        // С тегами для m4a: размер 0 заменяется настоящим, звук цел.
        val (result, out) = runTranscode(zero, "aac-mp4")
        assertEquals(TranscodeResult.Done(AudioFormat.M4a, true), result)
        val samples = Mp4Fixture.samplesOf(out)
        for (i in frames.indices) assertArrayEquals(frames[i], samples[i])
    }

    @Test
    fun endlessNestingDoesNotLoopOrOverflowTheStack() {
        // 5000 вложенных trak: обход идёт только по известному пути, глубже предела не заходим.
        var nested = atom("free")
        repeat(5000) { nested = atom("trak", nested) }
        val file = ftyp() + atom("moov", nested) + atom("mdat", ByteArray(16))
        assertEquals(FormatTexts.NO_TRACK, failed(file))
        val out = ByteArrayOutputStream()
        assertEquals(false, Mp4Tags.write(ByteArrayRead(file), sampleTags(), out))
        assertArrayEquals(file, out.toByteArray())
    }

    @Test
    fun boxClaimingItsOwnParentSizeIsRejected() {
        val inner = Out().u32(9999).ascii("trak").bytes(ByteArray(8)).toByteArray()
        val file = ftyp() + atom("moov", inner)
        assertTrue(failed(file).startsWith("не удалось"))
    }

    @Test
    fun hugeTablesDoNotAllocate() {
        // stsz: миллиард отсчётов при крошечном боксе.
        val file = Mp4Fixture.plain(frames)
        val stsz = indexOf(file, "stsz".toByteArray())
        val broken = file.copyOf()
        // sample_count (после версии/флагов и sample_size) = 0x3B9ACA00.
        val at = stsz + 4 + 4 + 4
        broken[at] = 0x3B
        broken[at + 1] = 0x9A.toByte()
        broken[at + 2] = 0xCA.toByte()
        broken[at + 3] = 0
        assertTrue(failed(broken).startsWith("не удалось"))
    }

    @Test
    fun framePointingOutsideFileIsBadFrame() {
        val file = Mp4Fixture.plain(frames)
        val stco = indexOf(file, "stco".toByteArray())
        val broken = file.copyOf()
        broken[stco + 4 + 4 + 4 + 1] = 0x7F
        assertEquals(FormatTexts.BAD_FRAME, failed(broken))
    }

    // ---------------------------------------------------------------- перебор

    private fun corpus(): List<Pair<ByteArray, String>> = listOf(
        Mp4Fixture.plain(frames) to "flac-mp4",
        Mp4Fixture.plain(frames) to "aac-mp4",
        Mp4Fixture.plain(frames, moovFirst = false, wide = true, perChunk = 3) to "flac-mp4",
        Mp4Fixture.fragmented(frames, FragMode(explicitBase = true, mfra = true)) to "flac-mp4",
        Mp4Fixture.fragmented(frames, FragMode(defaultBaseIsMoof = true)) to "aac-mp4",
        nativeFlac(frames, listOf(3 to ByteArray(36))) to "flac",
        oldId3Mp3() to "mp3",
        adtsBytes() to "aac",
    )

    private fun oldId3Mp3(): ByteArray =
        Out().ascii("ID3").u8(3).u8(0).u8(0).u8(0).u8(0).u8(0).u8(20).bytes(ByteArray(20)).bytes(mp3Bytes(3)).toByteArray()

    private fun tryAll(file: ByteArray, codec: String) {
        // transcodeUnchecked: без страховки. Допустимы только готовый результат и FormatException.
        try {
            transcodeUnchecked(ByteArrayRead(file), codec, sampleTags(), ByteArrayOutputStream())
        } catch (_: FormatException) {
        }
    }

    @Test
    fun everyPrefixIsHandled() {
        for ((file, codec) in corpus()) {
            val step = maxOf(1, file.size / 400)
            for (length in file.indices step step) tryAll(file.copyOf(length), codec)
        }
    }

    @Test
    fun randomCorruptionNeverThrowsAnythingElse() {
        val random = Random(20261208)
        for ((file, codec) in corpus()) {
            repeat(1500) {
                val broken = file.copyOf()
                repeat(1 + random.nextInt(4)) {
                    // Чаще портим начало файла: там заголовки и таблицы.
                    val at = if (random.nextBoolean()) random.nextInt(minOf(broken.size, 400)) else random.nextInt(broken.size)
                    broken[at] = random.nextInt(256).toByte()
                }
                tryAll(broken, codec)
            }
        }
    }

    @Test
    fun nothingIsWrittenWhenFormatIsRejectedEarly() {
        val out = ByteArrayOutputStream()
        val result = transcode(ByteArrayRead("<html>not audio</html>".toByteArray()), "mp3", sampleTags(), out)
        assertEquals(TranscodeResult.Failed(FormatTexts.NOT_AUDIO), result)
        assertEquals(0, out.size())
    }
}
