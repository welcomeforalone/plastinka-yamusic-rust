package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** ID3v2.3 для MP3 и ADTS: разбор своего тега назад, пропуск старого. */
class Id3Test {
    private class Frame(val id: String, val body: ByteArray)

    /** Минимальный разбор ID3v2.3: заголовок, syncsafe-размер, кадры с обычными размерами. */
    private fun parse(file: ByteArray): Pair<List<Frame>, Int> {
        val bin = Bin(file)
        assertEquals("ID3", String(file, 0, 3, Charsets.ISO_8859_1))
        assertEquals(3, bin.u8(3))
        assertEquals(0, bin.u8(4))
        assertEquals(0, bin.u8(5))
        val size = (0 until 4).fold(0) { acc, i ->
            val part = bin.u8(6 + i)
            assertTrue("syncsafe", part < 0x80)
            (acc shl 7) or part
        }
        val frames = ArrayList<Frame>()
        var at = 10
        while (at < 10 + size) {
            val id = bin.fourcc(at)
            val length = bin.u32i(at + 4)
            assertEquals(0, bin.u16(at + 8))
            frames.add(Frame(id, bin.bytes(at + 10, length)))
            at += 10 + length
        }
        assertEquals(10 + size, at)
        return frames to at
    }

    private fun text(frame: Frame): String {
        assertEquals(1, frame.body[0].toInt())
        assertEquals(0xFF.toByte(), frame.body[1])
        assertEquals(0xFE.toByte(), frame.body[2])
        return String(frame.body, 3, frame.body.size - 3, Charsets.UTF_16LE)
    }

    @Test
    fun mp3GetsFullTagAndKeepsAudio() {
        val mp3 = mp3Bytes()
        val (result, out) = runTranscode(mp3, "mp3")
        assertEquals(TranscodeResult.Done(AudioFormat.Mp3, true), result)
        val (frames, end) = parse(out)
        assertEquals(listOf("TIT2", "TPE1", "TALB", "TYER", "TRCK", "APIC"), frames.map { it.id })
        assertEquals("Дурак и молния", text(frames[0]))
        assertEquals("Король и Шут", text(frames[1]))
        assertEquals("Камнем по голове", text(frames[2]))
        assertEquals("1996", text(frames[3]))
        assertEquals("13", text(frames[4]))
        val picture = frames[5].body
        assertEquals(0, picture[0].toInt())
        val mime = "image/jpeg"
        assertEquals(mime, String(picture, 1, mime.length, Charsets.ISO_8859_1))
        // Нуль после MIME, тип 3, пустое описание (нуль), затем сама картинка.
        assertEquals(listOf<Byte>(0, 3, 0), picture.copyOfRange(1 + mime.length, 4 + mime.length).toList())
        assertArrayEquals(jpegBytes(), picture.copyOfRange(4 + mime.length, picture.size))
        assertArrayEquals(mp3, out.copyOfRange(end, out.size))
    }

    @Test
    fun adtsGetsTagToo() {
        val adts = adtsBytes()
        val (result, out) = runTranscode(adts, "aac")
        assertEquals(TranscodeResult.Done(AudioFormat.Aac, true), result)
        val (_, end) = parse(out)
        assertArrayEquals(adts, out.copyOfRange(end, out.size))
    }

    private fun oldTag(footer: Boolean, size: Int = 300): ByteArray {
        val flags = if (footer) 0x10 else 0
        val head = Out().ascii("ID3").u8(4).u8(0).u8(flags)
            .u8(size shr 21 and 0x7F).u8(size shr 14 and 0x7F).u8(size shr 7 and 0x7F).u8(size and 0x7F)
        val body = ByteArray(size) { 0x55 }
        val tail = if (footer) Out().ascii("3DI").u8(4).u8(0).u8(flags).bytes(ByteArray(4)).toByteArray() else ByteArray(0)
        return head.bytes(body).bytes(tail).toByteArray()
    }

    @Test
    fun oldId3TagIsSkippedWithAndWithoutFooter() {
        val mp3 = mp3Bytes()
        for (footer in listOf(false, true)) {
            val (result, out) = runTranscode(oldTag(footer) + mp3, "mp3")
            assertEquals(TranscodeResult.Done(AudioFormat.Mp3, true), result)
            val (frames, end) = parse(out)
            assertEquals("TIT2", frames.first().id)
            assertArrayEquals("footer=$footer", mp3, out.copyOfRange(end, out.size))
        }
    }

    @Test
    fun brokenOldTagIsAnErrorNotAnException() {
        val mp3 = mp3Bytes()
        val tooBig = oldTag(false).also { it[9] = 0x7F; it[8] = 0x7F }
        assertTrue(runTranscode(tooBig + mp3, "mp3").first is TranscodeResult.Failed)
        val notSyncsafe = oldTag(false).also { it[6] = 0x80.toByte() }
        assertEquals(TranscodeResult.Failed(FormatTexts.BAD_ID3), runTranscode(notSyncsafe + mp3, "mp3").first)
    }

    @Test
    fun emptyTagsWriteNothing() {
        val mp3 = mp3Bytes()
        val (result, out) = runTranscode(mp3, "mp3", Tags())
        assertEquals(TranscodeResult.Done(AudioFormat.Mp3, false), result)
        assertArrayEquals(mp3, out)
    }

    @Test
    fun sizeFieldIsSyncsafeForBigTags() {
        // Обложка в 300 тысяч байт даёт размер, которому нужны все четыре байта.
        val cover = Cover(byteArrayOf(0xFF.toByte(), 0xD8.toByte(), 0xFF.toByte()) + ByteArray(300_000), Cover.JPEG)
        val (_, out) = runTranscode(mp3Bytes(), "mp3", sampleTags(cover))
        val (frames, _) = parse(out)
        assertEquals("APIC", frames.last().id)
    }
}
