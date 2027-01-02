package ru.plastinka.data

import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File

/** Местные сердца (образец — тесты `src/plugins/local_likes.rs`). */
class LocalLikesTest {
    @get:Rule
    val dir = TemporaryFolder()

    private val own1 = "600000000000001"
    private val own2 = "600000000000002"

    private fun LocalLikes.into(uid: Long, list: List<String>) = insert(uid, list, { it }, { it })

    @Test
    fun likesReturnToTheirPlaces() {
        val likes = LocalLikes()
            .set(1, own1, true, listOf("a", "b"))
            .set(1, own2, true, listOf(own1, "a", "b"))
        val list = likes.into(1, listOf("c", "b"))
        assertEquals(listOf("c", own2, own1, "b"), list)
        assertEquals(list, likes.into(1, list))
        assertEquals(listOf("c"), likes.into(2, listOf("c")))
        assertEquals(listOf(own2, "b"), likes.set(1, own1, false, list).into(1, listOf("b")))
    }

    @Test
    fun trackThatCannotBeBuiltIsSkipped() {
        val likes = LocalLikes().set(1, own1, true, emptyList())
        assertEquals(listOf("a"), likes.insert(1, listOf("a"), { it }, { null }))
    }

    @Test
    fun fileSurvivesRestartAndBrokenOneIsAnError() {
        val path = File(dir.root, LocalLikesFile.FILE_NAME)
        val file = LocalLikesFile(path)
        assertEquals(LocalLikes(), file.read())
        val likes = LocalLikes().set(7, own1, true, listOf("a"))
        file.write(likes)
        file.write(likes.set(7, own2, true, listOf("a")))
        assertEquals(listOf(own1, own2), LocalLikesFile(path).read().ids(7))
        for (broken in listOf("", "{", "[]", "{}", """{"accounts":{"x":[]}}""", """{"accounts":{"1":[{"id":5}]}}""")) {
            path.writeText(broken)
            assertThrows(broken, Exception::class.java) { file.read() }
        }
    }
}
