package ru.plastinka.data

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Проверка обновлений: примеры и случаи те же, что в тестах десктопа (`src/update.rs`). */
class UpdateTest {
    private val apk = "https://github.com/o/r/releases/download/v1.0.2/plastinka-android.apk"
    private val sum = "$apk.sha256"

    private val sample = """{"tag_name":"v1.0.2","html_url":"https://github.com/o/r/releases/tag/v1.0.2",
        "draft":false,"prerelease":false,"assets":[
        {"name":"Plastinka.exe","size":10,"browser_download_url":"https://github.com/o/r/Plastinka.exe"},
        {"name":"plastinka-android.apk","size":48000000,"browser_download_url":"$apk"},
        {"name":"plastinka-android.apk.sha256","size":90,"browser_download_url":"$sum"}]}"""

    private fun release(json: String = sample) = parseRelease(json)!!

    @Test
    fun newerVersionsCompareNumerically() {
        assertTrue(isNewer("1.0.1", "v1.0.2"))
        assertTrue(isNewer("0.0.9", "0.0.10"))
        assertTrue(isNewer("1.0", "1.0.1"))
        assertTrue(isNewer("1.0.1", "2"))
        assertFalse(isNewer("1.0.2", "v1.0.2"))
        assertFalse(isNewer("1.0.2", "1.0.1"))
        assertFalse(isNewer("1.0.0", "1"))
    }

    @Test
    fun prereleaseAndGarbageAreNotUpdates() {
        assertFalse(isNewer("1.0.1", "v1.0.2-beta"))
        assertFalse(isNewer("1.0.1", "v1.0.2-rc.1"))
        for (bad in listOf("", "v", "abc", "1..2", "1.2.x", "1.2.3.4.5", "-", "1.0.-2")) {
            assertFalse(bad, isNewer("1.0.1", bad))
            assertFalse(bad, isNewer(bad, "9.9.9"))
        }
    }

    @Test
    fun buildMetadataIsIgnored() {
        assertTrue(isNewer("1.0.1+5", "1.0.2+abc"))
        assertFalse(isNewer("1.0.2", "1.0.2+build7"))
    }

    @Test
    fun cleanVersionDropsV() {
        assertEquals("1.0.2", cleanVersion(" v1.0.2 "))
        assertEquals("1.0.2", cleanVersion("V1.0.2"))
        assertEquals("1.0.2", cleanVersion("1.0.2"))
    }

    @Test
    fun releaseParsesAndPicksApk() {
        val rel = release()
        assertEquals("v1.0.2", rel.tag)
        val check = evaluate(rel, "1.0.1") as Check.Available
        assertEquals("1.0.2", check.found.version)
        assertEquals("https://github.com/o/r/releases/tag/v1.0.2", check.found.pageUrl)
        assertEquals(UpdatePackage("plastinka-android.apk", apk, sum, 48_000_000, "v1.0.2"), check.found.apk)
    }

    @Test
    fun sameOrOlderVersionIsUpToDate() {
        assertEquals(Check.UpToDate("1.0.2"), evaluate(release(), "1.0.2"))
        assertEquals(Check.UpToDate("2.0.0"), evaluate(release(), "2.0.0"))
    }

    @Test
    fun draftAndPrereleaseAreIgnored() {
        val draft = sample.replace("\"draft\":false", "\"draft\":true")
        val pre = sample.replace("\"prerelease\":false", "\"prerelease\":true")
        assertTrue(evaluate(release(draft), "1.0.1") is Check.UpToDate)
        assertTrue(evaluate(release(pre), "1.0.1") is Check.UpToDate)
    }

    @Test
    fun missingFileOrChecksumGivesLinkOnly() {
        val noSum = """{"tag_name":"v1.0.2","assets":[{"name":"plastinka-android.apk","browser_download_url":"$apk"}]}"""
        val noApk = """{"tag_name":"v1.0.2","assets":[{"name":"plastinka-android.apk.sha256","browser_download_url":"$sum"}]}"""
        for (json in listOf(noSum, noApk, """{"tag_name":"v1.0.2"}""")) {
            val found = (evaluate(release(json), "1.0.1") as Check.Available).found
            assertNull(json, found.apk)
            // Нет html_url: ссылка на последний релиз.
            assertEquals(updateLatestPage(), found.pageUrl)
        }
    }

    @Test
    fun foreignHostsAreRejected() {
        val foreign = sample.replace("https://github.com/o/r/releases/download", "https://evil.example/o/r")
        val found = (evaluate(release(foreign), "1.0.1") as Check.Available).found
        assertNull(found.apk)
        val page = sample.replace("\"html_url\":\"https://github.com/o/r/releases/tag/v1.0.2\"", "\"html_url\":\"https://evil.example/x\"")
        assertEquals(updateLatestPage(), (evaluate(release(page), "1.0.1") as Check.Available).found.pageUrl)
    }

    @Test
    fun brokenJsonIsAnError() {
        for (bad in listOf("", "<html>", "[]", "{}", """{"tag_name":5}""", """{"tag_name":null}""")) {
            assertNull(bad, parseRelease(bad))
        }
        // Битые элементы assets пропускаются, релиз остаётся.
        val odd = parseRelease("""{"tag_name":"v1","assets":[5,{"name":1},{"name":"a","browser_download_url":"u"}]}""")
        assertEquals(1, odd?.assets?.size)
    }

    @Test
    fun sha256FileIsParsed() {
        val hex = "a".repeat(63) + "B"
        assertEquals(hex.lowercase(), parseSha256("$hex  plastinka-android.apk\n"))
        assertEquals("0".repeat(64), parseSha256("  " + "0".repeat(64)))
        assertNull(parseSha256(""))
        assertNull(parseSha256("abc"))
        assertNull(parseSha256("g".repeat(64)))
        assertNull(parseSha256("a".repeat(63)))
        assertNull(parseSha256("a".repeat(65)))
    }

    @Test
    fun hashIsComputedAndVerified() {
        val abc = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        assertEquals(abc, sha256Hex("abc".toByteArray()))
        assertTrue(sha256Matches(abc.uppercase(), abc))
        assertFalse(sha256Matches(abc, "0".repeat(64)))
    }

    @Test
    fun onlyGithubHttpsIsAllowed() {
        assertTrue(hostAllowed("github.com"))
        assertTrue(hostAllowed("API.GitHub.com"))
        assertTrue(hostAllowed("objects.githubusercontent.com"))
        assertTrue(hostAllowed("release-assets.githubusercontent.com"))
        assertFalse(hostAllowed("evilgithub.com"))
        assertFalse(hostAllowed("githubusercontent.com.evil.org"))
        assertFalse(hostAllowed("githubusercontent.com"))
        assertTrue(urlAllowed("https://github.com/o/r"))
        assertFalse(urlAllowed("http://github.com/o/r"))
        assertFalse(urlAllowed("https://evil.example/o/r"))
        assertFalse(urlAllowed("ftp://github.com/x"))
        assertFalse(urlAllowed("не адрес"))
        assertNotNull(updateApiUrl().takeIf { urlAllowed(it) })
        assertEquals("welcomeforalone/plastinka-yamusic-rust", UPDATE_REPO)
    }

    @Test
    fun autoCheckIsDueEverySixHours() {
        val h = 60 * 60 * 1000L
        assertTrue(autoCheckDue(0, 1000))
        assertFalse(autoCheckDue(10 * h, 15 * h))
        assertTrue(autoCheckDue(10 * h, 16 * h))
        // Метка из будущего (часы переведены): проверяем.
        assertTrue(autoCheckDue(20 * h, 10 * h))
    }

    private val found = (evaluate(release(), "1.0.1") as Check.Available).found

    @Test
    fun manualCheckShowsResultAndErrors() {
        var state: UpdateState = UpdateState.Idle
        state = state.startCheck()!!
        assertEquals("Проверяем…", state.status())
        assertNull(state.startCheck())
        val (failed, toast) = state.finishCheck(Result.failure(UpdateException("нет сети")), true)
        assertEquals(UpdateState.Failed("нет сети"), failed)
        assertNull(toast)
        val (avail, toast2) = failed.startCheck()!!.finishCheck(Result.success(Check.Available(found)), true)
        assertNull(toast2)
        assertEquals("Доступна версия 1.0.2", avail.status())
        assertEquals("Доступна версия 1.0.2", avail.summary("1.0.1"))
        assertEquals("Версия 1.0.1", UpdateState.Idle.summary("1.0.1"))
    }

    @Test
    fun autoCheckIsQuietAndToastsOnFind() {
        val (idle, none) = UpdateState.Idle.finishCheck(Result.failure(UpdateException("нет сети")), false)
        assertEquals(UpdateState.Idle, idle)
        assertNull(none)
        val (avail, toast) = UpdateState.Idle.finishCheck(Result.success(Check.Available(found)), false)
        assertEquals("1.0.2", toast)
        assertTrue(avail is UpdateState.Available)
        // Идёт ручная проверка или скачано: автоматический итог не вмешивается.
        val (busy, t1) = UpdateState.Checking.finishCheck(Result.success(Check.UpToDate("1.0.1")), false)
        assertEquals(UpdateState.Checking, busy)
        assertNull(t1)
        val ready = UpdateState.Ready(found)
        assertEquals(ready, ready.finishCheck(Result.success(Check.UpToDate("1.0.1")), false).first)
    }

    @Test
    fun downloadNeedsApk() {
        val state = UpdateState.Available(found)
        val down = state.startDownload()!!
        assertEquals(48_000_000L, down.total)
        assertTrue(down.busy)
        assertNull(UpdateState.Idle.startDownload())
        assertNull(UpdateState.Available(found.copy(apk = null)).startDownload())
    }

    @Test
    fun statusTexts() {
        assertEquals("Скачиваем… 12,0 из 48,0 МБ", UpdateState.Downloading(found, 12L * 1024 * 1024, 48L * 1024 * 1024).status())
        assertEquals("Скачиваем… 1,0 МБ", UpdateState.Downloading(found, 1024L * 1024, 0).status())
        assertTrue(UpdateState.Ready(found, true).status().startsWith("Разрешите Plastinka"))
        assertEquals("У вас последняя версия 1.0.2", UpdateState.UpToDate("1.0.2").status())
    }

    // ---------------------------------------------------------- запасные адреса

    @Test
    fun mirrorHostIsExactMatch() {
        assertTrue(hostAllowed("welcomeforalone.github.io"))
        assertTrue(hostAllowed("WelcomeForAlone.GitHub.io"))
        assertFalse(hostAllowed("github.io"))
        assertFalse(hostAllowed("evil.welcomeforalone.github.io"))
        assertFalse(hostAllowed("welcomeforalone.github.io.evil.org"))
        assertTrue(urlAllowed(updateMirrorUrl()))
        assertFalse(urlAllowed("http://welcomeforalone.github.io/x"))
    }

    @Test
    fun tagFromPageReadsReleaseTag() {
        assertEquals("v1.0.2", tagFromPage("https://github.com/o/r/releases/tag/v1.0.2"))
        assertEquals("v1.0.2", tagFromPage("https://github.com/o/r/releases/tag/v1.0.2?x=1"))
        assertNull(tagFromPage("https://github.com/o/r/releases/latest"))
        assertNull(tagFromPage("https://github.com/o/r/releases/tag/"))
        assertNull(tagFromPage("https://github.com/o/r/releases/tag/v1/x"))
        assertNull(tagFromPage("не адрес"))
    }

    @Test
    fun releaseByTagBuildsKnownUrls() {
        val rel = releaseByTag("v1.0.2")!!
        assertEquals("v1.0.2", rel.tag)
        assertEquals("https://github.com/$UPDATE_REPO/releases/tag/v1.0.2", rel.htmlUrl)
        val found = (evaluate(rel, "1.0.1") as Check.Available).found
        assertEquals("1.0.2", found.version)
        val pkg = found.apk!!
        assertEquals("https://github.com/$UPDATE_REPO/releases/download/v1.0.2/plastinka-android.apk", pkg.url)
        assertEquals("${pkg.url}.sha256", pkg.shaUrl)
        assertEquals("v1.0.2", pkg.tag)
    }

    @Test
    fun badTagsAreRejected() {
        for (bad in listOf("", "latest", "v1/../x", "v1.0.2/evil", "1.0 2", "v1.0.2?x", "abc")) {
            assertNull(bad, releaseByTag(bad))
            assertNull(bad, mirrorFileUrl(bad, "f"))
        }
    }

    @Test
    fun mirrorFileUrlUsesTagAndName() {
        assertEquals(
            "https://welcomeforalone.github.io/plastinka-yamusic-rust/dl/v1.0.2/plastinka-android.apk.sha256",
            mirrorFileUrl("v1.0.2", "plastinka-android.apk.sha256"),
        )
        assertEquals("https://welcomeforalone.github.io/plastinka-yamusic-rust/latest.json", updateMirrorUrl())
    }

    @Test
    fun unreachableReplacesOnlyNetworkErrors() {
        assertEquals(UpdateTexts.UNREACHABLE, unreachable(UpdateException(UpdateTexts.NETWORK, network = true)).message)
        assertEquals(UpdateTexts.RATE_LIMITED, unreachable(UpdateException(UpdateTexts.RATE_LIMITED)).message)
        assertEquals(UpdateTexts.NOT_FOUND, unreachable(UpdateException(UpdateTexts.NOT_FOUND)).message)
        assertEquals(UpdateTexts.BAD_RESPONSE, unreachable(UpdateException(UpdateTexts.BAD_RESPONSE)).message)
        assertTrue(UpdateTexts.UNREACHABLE.contains("VPN"))
    }

    @Test
    fun mainAnswerWinsWithoutStartingBackup() = runBlocking {
        var backupStarted = false
        val result = withBackup(
            200,
            { "main" },
            {
                backupStarted = true
                "backup"
            },
        )
        assertEquals("main", result)
        delay(300)
        assertFalse(backupStarted)
    }

    @Test
    fun backupStartsRightAfterMainError() = runBlocking {
        val result = withTimeout(2_000) {
            withBackup(60_000, { throw UpdateException("main", network = true) }, { "backup" })
        }
        assertEquals("backup", result)
    }

    @Test
    fun silentMainStartsBackupAfterWaitAndLosesToIt() = runBlocking {
        var mainCancelled = false
        val result = withTimeout(3_000) {
            withBackup(
                100,
                {
                    try {
                        delay(60_000)
                        "main"
                    } catch (e: CancellationException) {
                        mainCancelled = true
                        throw e
                    }
                },
                { "backup" },
            )
        }
        assertEquals("backup", result)
        assertTrue(mainCancelled)
    }

    @Test
    fun slowMainStillWinsIfFirstToAnswer() = runBlocking {
        val result = withBackup(
            50,
            {
                delay(150)
                "main"
            },
            {
                delay(5_000)
                "backup"
            },
        )
        assertEquals("main", result)
    }

    @Test
    fun bothFailGivesMainError() = runBlocking {
        val error = try {
            withBackup<String>(
                50,
                { throw UpdateException("главный", network = true) },
                { throw UpdateException("запасной") },
            )
            null
        } catch (e: UpdateException) {
            e
        }
        assertEquals("главный", error?.message)
    }

    @Test
    fun nestedBackupsGoInOrder() = runBlocking {
        val result = withTimeout(3_000) {
            withBackup(
                60_000,
                { throw UpdateException("api", network = true) },
                { withBackup(60_000, { throw UpdateException("page", network = true) }, { "mirror" }) },
            )
        }
        assertEquals("mirror", result)
    }
}
