package ru.plastinka.download

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test
import java.io.IOException

/** Исполнитель скачивания на фейках: папка и сеть в памяти. */
class DownloadRunnerTest {
    private val audio = mp3Bytes()
    private val stem = "Артист — Песня"

    private fun run(folder: FakeFolder, net: FakeNet, job: DownloadJob = job(), maxBytes: Long = MAX_DOWNLOAD_BYTES): DownloadOutcome =
        runBlocking { DownloadRunner.run(job, env(folder, net, maxBytes)) }

    private fun fullNet(data: ByteArray = audio) = FakeNet { _, _ -> reply(data) }

    private fun assertOnlyFinal(folder: FakeFolder, name: String) {
        assertEquals(listOf(name), folder.names)
    }

    // ------------------------------------------------------------ успех и «уже есть»

    @Test
    fun savesWithRenameAndLeavesNoTemporaryFiles() {
        val folder = FakeFolder(canRename = true)
        val outcome = run(folder, fullNet())
        assertEquals(DownloadOutcome.Saved(true), outcome)
        assertOnlyFinal(folder, "$stem.mp3")
        val data = folder.files.single().data
        assertTrue(String(data, 0, 3, Charsets.ISO_8859_1) == "ID3")
        assertArrayEquals(audio, data.copyOfRange(data.size - audio.size, data.size))
    }

    @Test
    fun savesWithoutRenameDirectlyIntoFinalName() {
        val folder = FakeFolder(canRename = false)
        assertEquals(DownloadOutcome.Saved(true), run(folder, fullNet()))
        assertOnlyFinal(folder, "$stem.mp3")
    }

    @Test
    fun existingFileMeansNothingIsDownloaded() {
        for (ext in KNOWN_EXTENSIONS) {
            val folder = FakeFolder()
            folder.add("$stem.$ext")
            val net = fullNet()
            assertEquals(DownloadOutcome.Existed, run(folder, net))
            assertEquals(0, net.linkCalls)
            assertEquals(listOf("$stem.$ext"), folder.names)
        }
    }

    @Test
    fun fileThatAppearsDuringDownloadIsExistedAndAllTemporaryFilesAreRemoved() {
        for (canRename in listOf(true, false)) {
            val folder = FakeFolder(canRename)
            val net = FakeNet { _, _ ->
                folder.add("$stem.mp3")
                reply(audio)
            }
            assertEquals(DownloadOutcome.Existed, run(folder, net))
            assertEquals(listOf("$stem.mp3"), folder.names)
        }
    }

    @Test
    fun differentNameAfterRenameStillCountsAsSaved() {
        val folder = FakeFolder(renameAs = { it.replace(".mp3", " (1).mp3") })
        assertEquals(DownloadOutcome.Saved(true), run(folder, fullNet()))
        assertOnlyFinal(folder, "$stem (1).mp3")
    }

    @Test
    fun failedRenameRemovesOutput() {
        val folder = FakeFolder().also { it.renameFailure = IllegalStateException("Failed to rename") }
        assertEquals(DownloadOutcome.Failed(DownloadTexts.RENAME_FAILED), run(folder, fullNet()))
        assertTrue(folder.names.isEmpty())
    }

    // ------------------------------------------------------------ загрузка

    @Test
    fun resumesWithRangeAndNewLinkPerAttempt() {
        val folder = FakeFolder()
        val net = FakeNet { call, from ->
            if (call == 0) {
                reply(audio, failAfter = 3000)
            } else {
                reply(audio.copyOfRange(from.toInt(), audio.size), 206, "bytes $from-${audio.size - 1}/${audio.size}")
            }
        }
        assertEquals(DownloadOutcome.Saved(true), run(folder, net))
        assertEquals(listOf(0L, 3000L), net.opens)
        assertEquals(2, net.linkCalls)
        val data = folder.files.single().data
        assertArrayEquals(audio, data.copyOfRange(data.size - audio.size, data.size))
    }

    @Test
    fun status200AfterPartialDataStartsOver() {
        val folder = FakeFolder()
        val net = FakeNet { call, _ -> if (call == 0) reply(audio, failAfter = 2000) else reply(audio) }
        assertEquals(DownloadOutcome.Saved(true), run(folder, net))
        assertEquals(listOf(0L, 2000L), net.opens)
        val data = folder.files.single().data
        // Источник очищен, а не дописан: размер = тег + один экземпляр звука.
        assertArrayEquals(audio, data.copyOfRange(data.size - audio.size, data.size))
        assertTrue(data.size < audio.size + 1000)
    }

    @Test
    fun status206FromWrongPlaceRestartsFromScratch() {
        val folder = FakeFolder()
        val net = FakeNet { call, from ->
            when (call) {
                0 -> reply(audio, failAfter = 2000)
                1 -> reply(audio.copyOfRange(0, 100), 206, "bytes 0-99/${audio.size}")
                else -> reply(audio)
            }.also { assertTrue(call < 2 || from == 0L) }
        }
        assertEquals(DownloadOutcome.Saved(true), run(folder, net))
        assertEquals(listOf(0L, 2000L, 0L), net.opens)
        assertEquals(3, net.linkCalls)
        val data = folder.files.single().data
        assertArrayEquals(audio, data.copyOfRange(data.size - audio.size, data.size))
    }

    @Test
    fun interruptedBeforeContentLengthIsRetried() {
        // Тело кончилось раньше обещанного: повтор с докачкой.
        val net = FakeNet { call, from ->
            if (call == 0) reply(audio.copyOfRange(0, 1000), announce = audio.size.toLong())
            else reply(audio.copyOfRange(from.toInt(), audio.size), 206, "bytes $from-${audio.size - 1}/${audio.size}")
        }
        assertEquals(DownloadOutcome.Saved(true), run(FakeFolder(), net))
        assertEquals(listOf(0L, 1000L), net.opens)
    }

    @Test
    fun retriesAreExhausted() {
        val folder = FakeFolder()
        val net = FakeNet { _, _ -> throw IOException("нет сети") }
        val outcome = run(folder, net)
        assertEquals(DownloadOutcome.Failed("не удалось скачать после 3 повторов: нет связи с сервером"), outcome)
        assertEquals(4, net.linkCalls)
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun storageStatusesAreRetriedOthersAreFatal() {
        val net = FakeNet { call, _ -> if (call == 0) reply(ByteArray(0), 503) else reply(audio) }
        assertEquals(DownloadOutcome.Saved(true), run(FakeFolder(), net))
        for (status in listOf(401, 403, 404, 410, 429)) {
            val folder = FakeFolder()
            val always = FakeNet { _, _ -> reply(ByteArray(0), status) }
            val outcome = run(folder, always) as DownloadOutcome.Failed
            assertTrue(outcome.text, outcome.text.contains("код $status"))
            assertEquals(4, always.opens.size)
            assertTrue(folder.names.isEmpty())
        }
        val fatal = FakeFolder()
        val bad = FakeNet { _, _ -> reply(ByteArray(0), 400) }
        assertEquals(DownloadOutcome.Failed(DownloadTexts.unexpected(400)), run(fatal, bad))
        assertEquals(1, bad.opens.size)
        assertTrue(fatal.names.isEmpty())
    }

    @Test
    fun notAudioByContentTypeIsRejected() {
        for (type in listOf("text/html", "application/json", "application/xml")) {
            val folder = FakeFolder()
            val outcome = run(folder, FakeNet { _, _ -> reply("<html>".toByteArray(), type = type) })
            assertEquals(DownloadOutcome.Failed(FormatTexts.NOT_AUDIO), outcome)
            assertTrue(folder.names.isEmpty())
        }
    }

    @Test
    fun notAudioByContentIsRejected() {
        val folder = FakeFolder()
        val outcome = run(folder, FakeNet { _, _ -> reply("<html>это не звук</html>".toByteArray()) })
        assertEquals(DownloadOutcome.Failed(FormatTexts.NOT_AUDIO), outcome)
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun sizeLimitStopsDownload() {
        val folder = FakeFolder()
        val outcome = run(folder, fullNet(), maxBytes = 1000)
        assertEquals(DownloadOutcome.Failed(DownloadTexts.TOO_BIG), outcome)
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun unavailableTrackIsSkipped() {
        val folder = FakeFolder()
        val net = FakeNet(link = { LinkResult.Unavailable }) { _, _ -> reply(audio) }
        assertEquals(DownloadOutcome.Skipped, run(folder, net))
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun unauthorizedLinkAndMetaStopTheBatch() {
        val folder = FakeFolder()
        assertEquals(DownloadOutcome.Unauthorized, run(folder, FakeNet(link = { LinkResult.Unauthorized }) { _, _ -> reply(audio) }))
        assertTrue(folder.names.isEmpty())
        val meta = FakeNet(meta = MetaResult.Unauthorized) { _, _ -> reply(audio) }
        assertEquals(DownloadOutcome.Unauthorized, run(folder, meta))
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun linkErrorsAreRetriedOnlyWhenNetwork() {
        val net = FakeNet(link = { call -> if (call < 2) LinkResult.Error(true) else LinkResult.Url("https://s", "mp3") }) { _, _ -> reply(audio) }
        assertEquals(DownloadOutcome.Saved(true), run(FakeFolder(), net))
        val hard = FakeNet(link = { LinkResult.Error(false) }) { _, _ -> reply(audio) }
        assertEquals(DownloadOutcome.Failed(DownloadTexts.NO_LINK), run(FakeFolder(), hard))
        assertEquals(1, hard.linkCalls)
    }

    // ------------------------------------------------------------ теги

    private fun saved(net: FakeNet): ByteArray {
        val folder = FakeFolder()
        assertEquals(DownloadOutcome.Saved(true), run(folder, net, job(cover = "avatars.yandex.net/get-music-content/1/%%")))
        return folder.files.single().data
    }

    @Test
    fun failedMetadataGivesFileWithoutYearAndNumber() {
        val with = saved(FakeNet { _, _ -> reply(audio) })
        assertTrue(indexOf(with, "TYER".toByteArray()) > 0)
        assertTrue(indexOf(with, "TRCK".toByteArray()) > 0)
        val without = saved(FakeNet(meta = MetaResult.Failed) { _, _ -> reply(audio) })
        assertEquals(-1, indexOf(without, "TYER".toByteArray()))
        assertEquals(-1, indexOf(without, "TRCK".toByteArray()))
        assertTrue(indexOf(without, "TIT2".toByteArray()) > 0)
    }

    @Test
    fun coverIsWrittenOnlyWhenTheNetGivesOne() {
        val none = saved(FakeNet { _, _ -> reply(audio) })
        assertEquals(-1, indexOf(none, "APIC".toByteArray()))
        val cover = Cover.fromBytes(jpegBytes())
        val some = saved(FakeNet(cover = cover) { _, _ -> reply(audio) })
        assertTrue(indexOf(some, "APIC".toByteArray()) > 0)
    }

    // ------------------------------------------------------------ отмена, сбои папки

    @Test
    fun cancelInTheMiddleOfDownloadLeavesNothing() {
        val folder = FakeFolder()
        runBlocking {
            lateinit var task: kotlinx.coroutines.Deferred<DownloadOutcome>
            val net = FakeNet { _, _ -> reply(audio, onRead = { task.cancel() }) }
            task = async(Dispatchers.Default) { DownloadRunner.run(job(), env(folder, net)) }
            try {
                task.await()
                fail("отмена должна дойти до вызывающего")
            } catch (_: CancellationException) {
            }
        }
        assertTrue(folder.names.toString(), folder.names.isEmpty())
    }

    @Test
    fun cancelInTheMiddleOfTranscodeLeavesNothing() {
        for (canRename in listOf(true, false)) {
            val folder = FakeFolder(canRename)
            runBlocking {
                lateinit var task: kotlinx.coroutines.Deferred<DownloadOutcome>
                // Выход пишется в файл с .mp3 в имени: первая запись отменяет, вторая уже не проходит.
                folder.onWrite = { file, _ -> if (file.name.contains(".mp3")) task.cancel() }
                task = async(Dispatchers.Default) { DownloadRunner.run(job(), env(folder, fullNet())) }
                try {
                    task.await()
                    fail("отмена должна дойти до вызывающего")
                } catch (_: CancellationException) {
                }
            }
            assertTrue("canRename=$canRename: ${folder.names}", folder.names.isEmpty())
        }
    }

    @Test
    fun failedDeletionPutsFileNameIntoTheError() {
        val folder = FakeFolder().also { it.failDelete = setOf("$stem$TEMP_SUFFIX") }
        val net = FakeNet { _, _ -> reply("<html>".toByteArray(), type = "text/html") }
        val outcome = run(folder, net) as DownloadOutcome.Failed
        assertTrue(outcome.text, outcome.text.startsWith(FormatTexts.NOT_AUDIO))
        assertTrue(outcome.text, outcome.text.contains("$stem$TEMP_SUFFIX"))
    }

    @Test
    fun failedSourceDeletionAfterSuccessIsAWarning() {
        val folder = FakeFolder().also { it.failDelete = setOf("$stem$TEMP_SUFFIX") }
        val outcome = run(folder, fullNet()) as DownloadOutcome.Saved
        assertTrue(outcome.tagged)
        assertTrue(outcome.warning.orEmpty().contains("$stem$TEMP_SUFFIX"))
        assertTrue("$stem.mp3" in folder.names)
    }

    @Test
    fun noSpaceGivesPlainText() {
        val folder = FakeFolder()
        folder.writeFailure = IOException("write failed: ENOSPC (No space left on device)")
        assertEquals(DownloadOutcome.Failed(DownloadTexts.NO_SPACE), run(folder, fullNet()))
        folder.writeFailure = null
        assertTrue(folder.names.isEmpty())
    }

    @Test
    fun otherWriteErrorHidesExceptionText() {
        val folder = FakeFolder().also { it.writeFailure = IOException("content://secret/path") }
        val outcome = run(folder, fullNet()) as DownloadOutcome.Failed
        assertEquals(DownloadTexts.disk("IOException"), outcome.text)
        assertFalse(outcome.text.contains("secret"))
    }

    @Test
    fun takenTemporaryNameIsDeletedAndFails() {
        val folder = FakeFolder()
        val foreign = folder.add("$stem$TEMP_SUFFIX")
        val net = fullNet()
        assertEquals(DownloadOutcome.Failed(DownloadTexts.TEMP_FAILED), run(folder, net))
        // Чужой (или оставшийся) файл не тронут, созданный нами «(1)» удалён.
        assertEquals(listOf(foreign.name), folder.names)
        assertEquals(0, net.linkCalls)
    }

    @Test
    fun inaccessibleFolderIsReported() {
        val folder = FakeFolder().also { it.checkFailure = FolderException(FolderProblem.Inaccessible, DownloadTexts.FOLDER_GONE) }
        assertEquals(DownloadOutcome.Failed(DownloadTexts.FOLDER_GONE), run(folder, fullNet()))
    }

    @Test
    fun leftoversAreCleanedButForeignPartFilesAreNot() {
        val folder = FakeFolder()
        folder.add("A — B.plastinka.part")
        folder.add("C — D.flac.plastinka.part")
        folder.add("чужой.part")
        folder.add("музыка.mp3")
        assertEquals(2, cleanupLeftovers(folder))
        assertEquals(listOf("чужой.part", "музыка.mp3"), folder.names)
    }

    // ------------------------------------------------------------ мелочи

    @Test
    fun rangeStartIsParsed() {
        assertEquals(100L, DownloadRunner.rangeStart("bytes 100-199/1000"))
        assertNull(DownloadRunner.rangeStart("bytes */1000"))
        assertNull(DownloadRunner.rangeStart(null))
        assertNull(DownloadRunner.rangeStart("items 1-2/3"))
    }
}
