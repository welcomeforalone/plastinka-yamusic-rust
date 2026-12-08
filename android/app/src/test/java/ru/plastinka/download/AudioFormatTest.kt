package ru.plastinka.download

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Порт тестов `sniff`, `prepare` и STREAMINFO десктопа. */
class AudioFormatTest {
    private fun b(vararg v: Int) = ByteArray(v.size) { v[it].toByte() }

    @Test
    fun sniffsContainers() {
        assertEquals(Container.Flac, sniff("fLaC\u0000\u0000".toByteArray(Charsets.ISO_8859_1)))
        assertEquals(Container.Mp4, sniff(b(0, 0, 0, 0x18) + "ftypM4A ".toByteArray()))
        assertEquals(Container.Mp3, sniff("ID3\u0004\u0000".toByteArray(Charsets.ISO_8859_1)))
        assertEquals(Container.Mp3, sniff(b(0xFF, 0xFB, 0x90, 0)))
        assertEquals(Container.Adts, sniff(b(0xFF, 0xF1, 0x50, 0x80)))
        assertNull(sniff("<html>".toByteArray()))
        assertNull(sniff(ByteArray(0)))
        assertNull(sniff(b(0xFF)))
    }

    @Test
    fun planFollowsContentAndCodec() {
        val mp4 = b(0, 0, 0, 0x18) + "ftypM4A ".toByteArray()
        assertEquals(Plan.Mp3, probePlan(ByteArrayRead(mp3Bytes()), "mp3"))
        assertEquals("mp3", probePlan(ByteArrayRead(mp3Bytes()), "mp3")?.format?.extension)
        assertEquals("m4a", probePlan(ByteArrayRead(mp4), "aac-mp4")?.format?.extension)
        assertEquals("m4a", probePlan(ByteArrayRead(mp4), "he-aac")?.format?.extension)
        assertEquals("m4a", probePlan(ByteArrayRead(mp4), null)?.format?.extension)
        assertEquals("flac", probePlan(ByteArrayRead("fLaC....".toByteArray()), "flac")?.format?.extension)
        assertEquals("aac", probePlan(ByteArrayRead(adtsBytes()), "aac")?.format?.extension)
        assertNull(probePlan(ByteArrayRead("<html>".toByteArray()), "mp3"))
        // FLAC в mp4 берётся из контейнера: расширение .flac, но разбор потребует дорожку FLAC.
        assertEquals(Plan.FlacFromMp4, probePlan(ByteArrayRead(mp4), "flac-mp4"))
        assertEquals(Plan.FlacFromMp4, probePlan(ByteArrayRead(mp4), "FLAC"))
    }

    @Test
    fun streamInfoMatchesReferenceLayout() {
        val bytes = checkNotNull(sampleInfo().toBytes())
        assertEquals(34, bytes.size)
        // Блоки по 4096.
        assertArrayEquals(b(0x10, 0x00, 0x10, 0x00), bytes.copyOfRange(0, 4))
        // Размеры кадров: 1000 = 0x0003E8, 12345 = 0x003039.
        assertArrayEquals(b(0x00, 0x03, 0xE8, 0x00, 0x30, 0x39), bytes.copyOfRange(4, 10))
        // 44100 Гц = 0x0AC44 (20 бит), каналов 2 -> 001, бит 16 -> 01111, отсчётов 441000 = 0x6BAA8 (36 бит).
        assertArrayEquals(b(0x0A, 0xC4, 0x42, 0xF0, 0x00, 0x06, 0xBA, 0xA8), bytes.copyOfRange(10, 18))
        assertArrayEquals(ByteArray(16) { 7 }, bytes.copyOfRange(18, 34))
    }

    @Test
    fun streamInfoRoundtrips() {
        val info = sampleInfo()
        assertEquals(info, StreamInfo.fromBytes(checkNotNull(info.toBytes())))
        assertNull(StreamInfo.fromBytes(ByteArray(10)))
        val big = StreamInfo(16, 65535, 0, 0, 192_000, 8, 32, FLAC_MAX_TOTAL, ByteArray(16))
        assertEquals(big, StreamInfo.fromBytes(checkNotNull(big.toBytes())))
    }

    @Test
    fun streamInfoRejectsValuesThatDoNotFit() {
        val base = sampleInfo()
        fun with(channels: Int = base.channels, rate: Int = base.sampleRate, total: Long = base.total, bits: Int = base.bits) =
            StreamInfo(base.minBlock, base.maxBlock, base.minFrame, base.maxFrame, rate, channels, bits, total, base.md5)
        assertNull(with(channels = 9).toBytes())
        assertNull(with(channels = 0).toBytes())
        assertNull(with(rate = 1 shl 20).toBytes())
        assertNull(with(total = 1L shl 36).toBytes())
        assertNull(with(bits = 3).toBytes())
    }

    @Test
    fun paramsFallbackUsesLegalBlockRange() {
        val info = StreamInfo.fromParams(48_000, 2, 24, 0)
        assertEquals(info, StreamInfo.fromBytes(checkNotNull(info.toBytes())))
        assertEquals(16 to 65_535, info.minBlock to info.maxBlock)
    }

    @Test
    fun frameSyncIsChecked() {
        fun frame(vararg v: Int) = isFlacFrame(b(*v))
        assertTrue(frame(0xFF, 0xF8, 0xC9, 0x18))
        assertTrue(frame(0xFF, 0xF9, 0xC9, 0x18))
        assertFalse(frame(0xFF, 0xFB, 0x90, 0x00))
        assertFalse(frame(0x00, 0xF8, 0xC9))
        assertFalse(frame(0xFF, 0xF8))
    }

    @Test
    fun coverOnlyForImages() {
        assertNull(Cover.fromBytes("<html>".toByteArray()))
        assertEquals(Cover.PNG, Cover.fromBytes(pngWithSize())?.mime)
        assertEquals(Cover.JPEG, Cover.fromBytes(jpegBytes())?.mime)
        assertNull(Cover.fromBytes(ByteArray(MAX_COVER_BYTES + 1) { 0xFF.toByte() }))
    }

    @Test
    fun byteArrayReadStaysInBounds() {
        val source = ByteArrayRead(byteArrayOf(1, 2, 3))
        val into = ByteArray(8)
        assertEquals(2, source.read(1, into, 0, 8))
        assertEquals(0, source.read(3, into, 0, 8))
        assertEquals(0, source.read(-1, into, 0, 2))
        assertEquals(0, source.read(0, into, 7, 2))
        assertFalse(source.readFully(1, into, 0, 8))
    }
}
