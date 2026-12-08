package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** FLAC из mp4: обычный и фрагментированный файл. Все байты синтетические. */
class FlacFromMp4Test {
    private val frames = (0 until 5).map { fakeFrame(it) }
    private val expected = concat(frames)

    private fun convert(file: ByteArray, tags: Tags = sampleTags()): Pair<TranscodeResult, ByteArray> =
        runTranscode(file, "flac-mp4", tags)

    private fun assertFlacOf(file: ByteArray, total: Long? = 5L * Mp4Fixture.TICKS) {
        val (result, out) = convert(file)
        assertEquals(TranscodeResult.Done(AudioFormat.Flac, true), result)
        val flac = parseFlac(out)
        assertEquals(listOf(0, 4, 6), flac.blocks.map { it.type })
        assertEquals(listOf(false, false, true), flac.blocks.map { it.last })
        val info = checkNotNull(StreamInfo.fromBytes(flac.blocks[0].data))
        assertEquals(44_100, info.sampleRate)
        assertEquals(12_345, info.maxFrame)
        if (total != null) assertEquals(total, info.total)
        // Кадры совпадают байт в байт.
        assertArrayEquals(expected, flac.frames)
    }

    @Test
    fun extractsFramesFromPlainMp4() {
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 0)))
    }

    @Test
    fun extractsWithCo64AndSeveralChunksAndMoovLast() {
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 0), wide = true))
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 0), perChunk = 2))
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 0), moovFirst = false, perChunk = 3, wide = true))
    }

    @Test
    fun keepsKnownTotalSamples() {
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 441_000)), total = 441_000)
    }

    @Test
    fun streamInfoFromSampleEntryWhenNoDfLa() {
        val (result, out) = convert(Mp4Fixture.plain(frames, info = null))
        assertEquals(TranscodeResult.Done(AudioFormat.Flac, true), result)
        val info = checkNotNull(StreamInfo.fromBytes(parseFlac(out).blocks[0].data))
        assertEquals(44_100, info.sampleRate)
        assertEquals(2, info.channels)
        assertEquals(16, info.bits)
        assertEquals(5L * Mp4Fixture.TICKS, info.total)
        assertEquals(16 to 65_535, info.minBlock to info.maxBlock)
    }

    @Test
    fun totalStaysUnknownWhenTimescaleDiffersFromRate() {
        val file = Mp4Fixture.plain(frames, sampleInfo(total = 0), timescale = 1000)
        assertFlacOf(file, total = 0)
    }

    @Test
    fun totalStaysUnknownWhenDurationsAreMissing() {
        assertFlacOf(Mp4Fixture.plain(frames, sampleInfo(total = 0), withStts = false), total = 0)
    }

    @Test
    fun fragmentedWithPerSampleSizes() {
        assertFlacOf(Mp4Fixture.fragmented(frames, FragMode(), sampleInfo(total = 0)))
    }

    @Test
    fun fragmentedVariantsGiveSameFrames() {
        val modes = listOf(
            FragMode(explicitBase = true),
            FragMode(defaultBaseIsMoof = true),
            FragMode(defaultDurationInTfhd = true),
            FragMode(explicitBase = true, defaultDurationInTfhd = true, mfra = true),
            FragMode(perFragment = 1),
            FragMode(perFragment = 5),
        )
        for (mode in modes) assertFlacOf(Mp4Fixture.fragmented(frames, mode, sampleInfo(total = 0)))
    }

    @Test
    fun fragmentedWithDefaultSizesFromTfhdAndTrex() {
        val same = (0 until 6).map { fakeFrame(1, extra = 30) }
        for (mode in listOf(FragMode(defaultSizeInTfhd = true, defaultDurationInTfhd = true), FragMode(trexDefaults = true, perFragment = 3))) {
            val (result, out) = convert(Mp4Fixture.fragmented(same, mode, sampleInfo(total = 0)))
            assertTrue(result is TranscodeResult.Done)
            val flac = parseFlac(out)
            assertArrayEquals(concat(same), flac.frames)
            assertEquals(6L * Mp4Fixture.TICKS, StreamInfo.fromBytes(flac.blocks[0].data)?.total)
        }
    }

    @Test
    fun brokenFrameIsAnErrorAndNothingIsWritten() {
        val (result, out) = convert(Mp4Fixture.plain(frames, firstByte = 0x12))
        assertEquals(TranscodeResult.Failed(FormatTexts.BAD_FRAME), result)
        assertEquals(0, out.size)
    }

    @Test
    fun brokenFrameInFragmentIsAnError() {
        val broken = frames.toMutableList().also { it[3] = it[3].copyOf().also { frame -> frame[0] = 0 } }
        val (result, _) = convert(Mp4Fixture.fragmented(broken, FragMode()))
        assertEquals(TranscodeResult.Failed(FormatTexts.BAD_FRAME), result)
    }

    @Test
    fun noFlacTrackIsAnError() {
        // AAC в mp4, а API обещал FLAC: под видом .flac не сохраняем.
        val (result, _) = convert(Mp4Fixture.plain(frames, entryType = "mp4a"))
        assertEquals(TranscodeResult.Failed(FormatTexts.NO_TRACK), result)
    }

    @Test
    fun noFramesIsAnError() {
        val (result, _) = convert(Mp4Fixture.plain(emptyList()))
        assertEquals(TranscodeResult.Failed(FormatTexts.NO_FRAMES), result)
        val (fragmented, _) = convert(Mp4Fixture.fragmented(emptyList()))
        assertEquals(TranscodeResult.Failed(FormatTexts.NO_FRAMES), fragmented)
    }

    @Test
    fun paramsThatDoNotFitAreAnError() {
        val file = Mp4Fixture.plain(frames, info = null)
        // Девять каналов в sample entry: STREAMINFO не соберётся. Каналы лежат на 16-м байте содержимого образца.
        val at = indexOf(file, "fLaC".toByteArray()) + 4 + 16
        file[at] = 0
        file[at + 1] = 9
        assertEquals(TranscodeResult.Failed(FormatTexts.NO_PARAMS), convert(file).first)
    }

    @Test
    fun plainTextWithMp4HeaderIsContainerError() {
        val junk = byteArrayOf(0, 0, 0, 0x18) + "ftypisom".toByteArray() + ByteArray(40) { 0x41 }
        val (result, _) = convert(junk)
        assertTrue((result as TranscodeResult.Failed).message.startsWith("не удалось прочитать контейнер FLAC"))
    }

    @Test
    fun tagsAreWrittenIntoVorbisAndPictureBlocks() {
        val (_, out) = convert(Mp4Fixture.plain(frames), sampleTags(Cover.fromBytes(pngWithSize())))
        val flac = parseFlac(out)
        val (vendor, items) = parseVorbis(flac.blocks[1].data)
        assertEquals("Plastinka", vendor)
        assertEquals(
            listOf("TITLE=Дурак и молния", "ARTIST=Король и Шут", "ALBUM=Камнем по голове", "DATE=1996", "TRACKNUMBER=13"),
            items,
        )
        val picture = Bin(flac.blocks[2].data)
        assertEquals(3L, picture.u32(0))
        assertEquals(9L, picture.u32(4))
        assertEquals("image/png", String(flac.blocks[2].data, 8, 9, Charsets.ISO_8859_1))
        // Описание пустое, затем ширина, высота, глубина, цветов нет, длина данных.
        assertEquals(0L, picture.u32(17))
        assertEquals(640L, picture.u32(21))
        assertEquals(480L, picture.u32(25))
        assertEquals(32L, picture.u32(29))
        assertEquals(0L, picture.u32(33))
        assertEquals(pngWithSize().size.toLong(), picture.u32(37))
    }

    @Test
    fun jpegSizeIsReadFromFrameMarker() {
        val info = ImageInfo.of(Cover(jpegWithSize(), Cover.JPEG))
        assertEquals(Triple(500, 300, 24), Triple(info.width, info.height, info.depth))
        // Не вышло — нули.
        val none = ImageInfo.of(Cover(jpegBytes(), Cover.JPEG))
        assertEquals(Triple(0, 0, 0), Triple(none.width, none.height, none.depth))
    }

    @Test
    fun withoutCoverTheLastBlockIsVorbis() {
        val (_, out) = convert(Mp4Fixture.plain(frames), sampleTags(cover = null))
        val flac = parseFlac(out)
        assertEquals(listOf(0, 4), flac.blocks.map { it.type })
        assertTrue(flac.blocks.last().last)
    }
}
