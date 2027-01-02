package ru.plastinka.offline

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import ru.plastinka.data.ArtistRef
import ru.plastinka.data.Loudness
import ru.plastinka.data.Track
import java.io.File

class OfflineStoreTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val track = Track("1", "Песня", listOf(ArtistRef("7", "Артист")), "5", "Диск", 1000, true, null)

    private fun store() = OfflineStore(folder.root)

    private fun save(store: OfflineStore, id: String, bytes: Int, cap: Long = 100, reason: Reason = Reason.Manual): Boolean {
        store.load()
        val part = store.partOf(id)!!
        part.writeBytes(ByteArray(bytes))
        val entry = OfflineEntry(id, setOf(reason), 0, "mp3", 320, "yandex:$id", likeRank = 0, loudness = Loudness(-10.0, -1.0), track = track.copy(id = id))
        return store.commit(entry, part, cap, null)
    }

    @Test
    fun indexSurvivesReopenWithoutExtension() {
        assertTrue(save(store(), "1", 10))
        assertTrue(File(folder.root, "1").isFile)
        val entry = store().verified("1")
        assertNotNull(entry)
        assertEquals(10L, entry?.size)
        assertEquals(track, entry?.track)
        assertEquals(320, entry?.kbps)
        assertEquals(Loudness(-10.0, -1.0), entry?.loudness)
    }

    @Test
    fun wrongSizeAndLeftoversAreRemoved() {
        assertTrue(save(store(), "1", 10))
        File(folder.root, "1").writeBytes(ByteArray(3))
        File(folder.root, "2.4.part").writeBytes(ByteArray(3))
        File(folder.root, "9").writeBytes(ByteArray(3))
        val opened = store()
        assertNull(opened.verified("1"))
        assertFalse(File(folder.root, "1").exists())
        assertFalse(File(folder.root, "2.4.part").exists())
        assertFalse(File(folder.root, "9").exists())
    }

    @Test
    fun brokenIndexIsRecoveredFromFiles() {
        val first = store()
        assertTrue(save(first, "1", 10))
        first.writeLikes(listOf(track))
        File(folder.root, "index.json").writeText("{мусор")
        val entry = store().verified("1")
        assertEquals(setOf(Reason.Manual), entry?.reasons)
        assertEquals(track, entry?.track)
        assertEquals(listOf(track), store().readLikes())
    }

    @Test
    fun unsafeIdsNeverBecomeFiles() {
        for (id in listOf("", "..", "a/b", "a\\b", "index.json", "1.part", "x".repeat(65))) {
            assertFalse(id, OfflineStore.safeId(id))
            assertNull(store().partOf(id))
            assertNull(store().fileOf(id))
        }
        assertTrue(OfflineStore.safeId("0b1d3c5e-1111-2222"))
    }

    @Test
    fun capEvictsLessImportantAndRejectsWhenManualFillsAll() {
        val store = store()
        assertTrue(save(store, "played", 60, reason = Reason.Played))
        assertTrue(save(store, "manual", 60))
        assertNull(store.verified("played"))
        assertFalse(save(store, "more", 60))
        assertNotNull(store.verified("manual"))
        assertEquals(listOf("index.json", "manual"), folder.root.list()?.sorted())
    }
}
