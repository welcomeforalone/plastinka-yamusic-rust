package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Настоящий FLAC: теги заменяются, остальные блоки и кадры остаются. */
class FlacNativeTest {
    private val frames = (0 until 4).map { fakeFrame(it) }
    private val seekTable = ByteArray(36) { it.toByte() }

    private fun old(): ByteArray = nativeFlac(
        frames,
        listOf(
            FlacTags.TYPE_PADDING to ByteArray(100),
            3 to seekTable,
            FlacTags.TYPE_VORBIS to byteArrayOf(1, 0, 0, 0, 65, 0, 0, 0, 0),
            FlacTags.TYPE_PICTURE to ByteArray(50) { 5 },
            2 to byteArrayOf(1, 2, 3, 4),
        ),
    )

    @Test
    fun replacesTagsKeepsStreamInfoSeekTableAndFrames() {
        val (result, out) = runTranscode(old(), "flac")
        assertEquals(TranscodeResult.Done(AudioFormat.Flac, true), result)
        val flac = parseFlac(out)
        // STREAMINFO, SEEKTABLE и APPLICATION остались; старые комментарии, картинка и PADDING ушли.
        assertEquals(listOf(0, 3, 2, 4, 6), flac.blocks.map { it.type })
        assertEquals(listOf(false, false, false, false, true), flac.blocks.map { it.last })
        assertArrayEquals(checkNotNull(sampleInfo().toBytes()), flac.blocks[0].data)
        assertArrayEquals(seekTable, flac.blocks[1].data)
        assertArrayEquals(concat(frames), flac.frames)
        val (_, items) = parseVorbis(flac.blocks[3].data)
        assertEquals("TITLE=Дурак и молния", items.first())
    }

    @Test
    fun noCoverMeansVorbisIsLast() {
        val (_, out) = runTranscode(old(), "flac", sampleTags(cover = null))
        val flac = parseFlac(out)
        assertEquals(listOf(0, 3, 2, 4), flac.blocks.map { it.type })
        assertTrue(flac.blocks.last().last)
    }

    @Test
    fun brokenNativeFlacIsAnErrorWithoutExceptions() {
        val good = old()
        // Нет STREAMINFO первым блоком.
        val noInfo = good.copyOf().also { it[4] = 3 }
        assertTrue(runTranscode(noInfo, "flac").first is TranscodeResult.Failed)
        // Блок за пределом файла.
        val cut = good.copyOfRange(0, 60)
        assertTrue(runTranscode(cut, "flac").first is TranscodeResult.Failed)
        // Нет кадров после метаданных.
        val noFrames = nativeFlac(emptyList())
        assertEquals(TranscodeResult.Failed(FormatTexts.NO_FRAMES), runTranscode(noFrames, "flac").first)
        // Первый кадр без синхрокода.
        val badFrame = nativeFlac(listOf(ByteArray(20) { 1 }))
        assertEquals(TranscodeResult.Failed(FormatTexts.BAD_FRAME), runTranscode(badFrame, "flac").first)
    }
}
