package ru.plastinka.data

import java.io.File
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ChangelogTest {
    private val file = File("../../assets/changelog/changelog.json")

    @Test
    fun sharedFileParsesAndStartsWithAppVersion() {
        val releases = Changelog.parse(file.readText())
        assertNotNull(releases)
        val gradle = File("build.gradle.kts").readText()
        val versionName = Regex("versionName = \"([^\"]+)\"").find(gradle)?.groupValues?.get(1)
        assertEquals(versionName, releases!!.first().version)
        assertTrue(releases.all { it.items.isNotEmpty() && it.date.isNotBlank() })
    }

    @Test
    fun androidSeesCommonAndOwnItemsOnly() {
        val json = """{"releases":[{"version":"9.9.9","date":"2026-12-10",
            "all":["общий"],"pc":["пк"],"android":["телефон"]}]}"""
        val release = Changelog.parse(json)!!.single()
        assertEquals(listOf("общий", "телефон"), release.items)
        assertEquals("10 декабря 2026", release.date)
    }

    @Test
    fun brokenInputIsNotFatal() {
        assertNull(Changelog.parse("не json"))
        assertNull(Changelog.humanDate("2026-13-01"))
    }
}
