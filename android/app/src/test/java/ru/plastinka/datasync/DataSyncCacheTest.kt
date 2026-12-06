package ru.plastinka.datasync

import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.nio.file.Files

class DataSyncCacheTest {
    private lateinit var dir: File

    @Before
    fun setUp() {
        dir = Files.createTempDirectory("plastinka-cache").toFile()
    }

    @After
    fun tearDown() {
        dir.deleteRecursively()
    }

    private fun cache() = Cache(
        syncedAt = 1_764_870_316,
        revision = 42,
        resetPending = true,
        own = mapOf("devices/abc" to Long.MAX_VALUE, "days/abc_2026" to -5L),
        devices = mapOf(OTHER_ID to device(OTHER_ID, "Ноутбук", d(2026, 12, 4) to 300)),
    )

    @Test
    fun saveAndLoadRoundTrip() {
        val file = File(dir, "listen_devices.json")
        assertTrue(cache().saveTo(file))
        assertEquals(cache(), Cache.loadFrom(file))
        assertFalse(File(dir, "listen_devices.json.tmp").exists())
    }

    @Test
    fun missingOrBrokenFileIsEmptyCache() {
        val file = File(dir, "listen_devices.json")
        assertEquals(Cache(), Cache.loadFrom(file))
        file.writeText("не json")
        assertEquals(Cache(), Cache.loadFrom(file))
        file.writeText("""{"v":9,"devices":{}}""")
        assertEquals(Cache(), Cache.loadFrom(file))
        file.writeText("[1]")
        assertEquals(Cache(), Cache.loadFrom(file))
    }

    @Test
    fun badEntryIsSkippedButOthersStay() {
        val base = Cache.fromJson(cache().toJson())
        val text = cache().toJson().replace(
            "\"devices\":{",
            "\"devices\":{\"bad\":{},\"cccccccccccccccccccccccccccccccc\":{\"v\":1},",
        )
        assertEquals(base, Cache.fromJson(text))
    }

    @Test
    fun badDateInCachedDeviceDropsIt() {
        val text = cache().toJson().replace("2026-12-04", "2026-02-30")
        assertTrue(Cache.fromJson(text).devices.isEmpty())
    }

    @Test
    fun devicesAreSortedByName() {
        val cache = cache().copy(
            devices = cache().devices + ("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" to device("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "Ава")),
        )
        assertEquals(listOf("Ава", "Ноутбук"), cache.deviceList().map { it.info.name })
    }

    @Test
    fun forgettingRemoteKeepsTheResetFlag() {
        val forgotten = cache().forgetRemote()
        assertEquals(null, forgotten.revision)
        assertTrue(forgotten.own.isEmpty() && forgotten.devices.isEmpty())
        assertTrue(forgotten.resetPending)
    }
}
