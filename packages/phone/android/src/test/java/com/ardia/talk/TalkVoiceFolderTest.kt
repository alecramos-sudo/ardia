package com.ardia.talk

import java.io.File
import java.nio.file.Files
import java.security.MessageDigest
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.json.JSONArray
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class TalkVoiceFolderTest {
    private val repo: File by lazy {
        var root: File? = File("").absoluteFile
        while (root != null && !File(root, "scripts/security/hostile-inputs.mjs").exists()) root = root.parentFile
        root ?: error("the repo root was not found")
    }

    @Test
    fun theVoicesAreIphonesVoicesTsv() {
        val rows = File(repo, "apps/phone/ios/TalkToMe/voices.tsv").readLines().filter { it.isNotBlank() }.map { it.split('\t') }
        assertEquals(rows.map { it[0] }, TalkVoiceFolder.VOICES)
        assertEquals(rows.associate { it[0] to it[1] }, TalkVoiceFolder.VOICE_SHA256)
    }

    private val contents = mapOf("config.json" to "{}", "model.q8.gguf" to "weights", "voices/Harper.safetensors" to "harper")
    private val pinned = contents.map { (path, text) -> TalkVoiceFolder.Pinned(path, text.length.toLong(), sha256(text)) }

    private fun lay(folder: File) {
        folder.deleteRecursively()
        contents.forEach { (path, text) -> File(folder, path).apply { parentFile!!.mkdirs() }.writeText(text) }
    }

    @Test
    fun onlyTheExactPinnedLayoutInsideTheAppsStoragePasses() {
        val root = Files.createTempDirectory("talk-root").toFile()
        val folder = File(root, "TalkToMe")
        lay(folder)
        assertNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        val outside = Files.createTempDirectory("talk-elsewhere").toFile()
        assertNotNull(TalkVoiceFolder.check(folder, listOf(outside), pinned))
        File(folder, "voices/Evil.safetensors").writeText("x")
        assertNotNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        lay(folder)
        File(folder, "default-voice.safetensors").writeText("x")
        assertNotNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        lay(folder)
        File(folder, "model.q8.gguf").writeText("weights!")
        assertNotNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        lay(folder)
        File(folder, "config.json").delete()
        assertNotNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        lay(folder)
        File(folder, "config.json").delete()
        Files.createSymbolicLink(File(folder, "config.json").toPath(), File(outside, "config.json").apply { writeText("{}") }.toPath())
        assertNotNull(TalkVoiceFolder.check(folder, listOf(root), pinned))
        lay(folder)
        assertNotNull(TalkVoiceFolder.check(File(folder, "../TalkToMe/../../"), listOf(root), pinned))
        assertNull(TalkVoiceFolder.check(File(root, "./TalkToMe"), listOf(root), pinned))
        root.deleteRecursively()
        outside.deleteRecursively()
    }

    @Test
    fun theStagedCopyHoldsTheBytesThatWereHashedAndALaterLoadReadsNothing() {
        val root = Files.createTempDirectory("talk-stage").toFile()
        val source = File(root, "source").apply { lay(this) }
        val link = File(root, "link").toPath()
        Files.createSymbolicLink(link, source.toPath())
        val store = File(root, "store")
        val staged = TalkVoiceFolder.installFrom(link.toFile(), listOf(root), store, pinned).use { it.folder }
        assertTrue(staged.canonicalPath.startsWith(store.canonicalPath + File.separator))
        File(source, "model.q8.gguf").writeText("weightz")
        Files.delete(link)
        Files.createSymbolicLink(link, File(root, "elsewhere").apply { mkdirs() }.toPath())
        assertEquals("weights", File(staged, "model.q8.gguf").readText())
        var opened = 0
        assertEquals(staged, TalkVoiceFolder.install(store, pinned) { opened++; error("a staged voice is never read again") }.use { it.folder })
        assertEquals(0, opened)
        assertEquals(staged, TalkVoiceFolder.installFrom(link.toFile(), listOf(root), store, pinned).use { it.folder })
        root.deleteRecursively()
    }

    @Test
    fun bytesThatDifferFromThePinsAreRefusedAndLeaveNothingStaged() {
        val root = Files.createTempDirectory("talk-refuse").toFile()
        val store = File(root, "store")
        for (served in listOf("weightz", "weights!", "weight")) {
            val failure = runCatching {
                TalkVoiceFolder.install(store, pinned) { pin -> (if (pin.path == "model.q8.gguf") served else contents.getValue(pin.path)).byteInputStream() }
            }
            assertTrue(served, failure.isFailure)
            assertNull(served, TalkVoiceFolder.staged(store, pinned))
            assertTrue(served, entries(store).isEmpty())
        }
        val source = File(root, "source").apply { lay(this) }
        File(source, "model.q8.gguf").writeText("weightz")
        assertTrue(runCatching { TalkVoiceFolder.installFrom(source, listOf(root), store, pinned) }.isFailure)
        assertNull(TalkVoiceFolder.staged(store, pinned))
        root.deleteRecursively()
    }

    @Test
    fun twoInstallsAtOnceShareOneCopyAndNeitherRemovesTheOther() {
        val root = Files.createTempDirectory("talk-race").toFile()
        val store = File(root, "store")
        val firstIsCopying = CountDownLatch(1)
        val letFirstFinish = CountDownLatch(1)
        var secondOpened = 0
        val results = arrayOfNulls<Result<File>>(2)
        val copied = arrayOfNulls<Boolean>(2)
        val first = Thread {
            results[0] = runCatching {
                TalkVoiceFolder.install(store, pinned) { pin ->
                    firstIsCopying.countDown()
                    assertTrue(letFirstFinish.await(30, TimeUnit.SECONDS))
                    contents.getValue(pin.path).byteInputStream()
                }.use { copied[0] = it.copied; it.folder }
            }
        }
        val second = Thread {
            results[1] = runCatching {
                TalkVoiceFolder.install(store, pinned) { pin -> secondOpened++; contents.getValue(pin.path).byteInputStream() }.use { copied[1] = it.copied; it.folder }
            }
        }
        first.start()
        assertTrue(firstIsCopying.await(30, TimeUnit.SECONDS))
        second.start()
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(30)
        while (second.state != Thread.State.BLOCKED && second.state != Thread.State.WAITING && System.nanoTime() < deadline) Thread.onSpinWait()
        assertTrue("the second install waits for the first", second.state == Thread.State.BLOCKED || second.state == Thread.State.WAITING)
        letFirstFinish.countDown()
        first.join(30_000)
        second.join(30_000)
        assertTrue(results[0]!!.isSuccess)
        assertTrue(results[1]!!.isSuccess)
        assertEquals(results[0]!!.getOrThrow(), results[1]!!.getOrThrow())
        assertEquals(0, secondOpened)
        assertEquals("the first copied, the second reused that copy after waiting", listOf(true, false), copied.toList())
        assertEquals(listOf(results[0]!!.getOrThrow().name), entries(store))
        assertEquals("weights", File(results[0]!!.getOrThrow(), "model.q8.gguf").readText())
        root.deleteRecursively()
    }

    @Test
    fun aLeasedCopyOutlivesANewerInstallAndGoesOnceReleased() {
        val root = Files.createTempDirectory("talk-lease").toFile()
        val store = File(root, "store")
        fun pins(weights: String) = contents.plus("model.q8.gguf" to weights).map { (path, text) -> TalkVoiceFolder.Pinned(path, text.length.toLong(), sha256(text)) }
        fun serve(weights: String): (TalkVoiceFolder.Pinned) -> java.io.InputStream = { pin -> (if (pin.path == "model.q8.gguf") weights else contents.getValue(pin.path)).byteInputStream() }
        val old = TalkVoiceFolder.install(store, pins("old"), open = serve("old"))
        TalkVoiceFolder.install(store, pins("newer"), open = serve("newer")).close()
        assertTrue("a copy still being loaded stays", File(old.folder, "model.q8.gguf").isFile)
        old.close()
        TalkVoiceFolder.install(store, pins("newest"), open = serve("newest")).close()
        assertFalse(old.folder.exists())
        assertEquals(1, entries(store).size)
        root.deleteRecursively()
    }

    @Test
    fun abandonedCopiesAreReclaimedAndTooLittleSpaceIsRefusedBeforeCopying() {
        val root = Files.createTempDirectory("talk-space").toFile()
        val store = File(root, "store")
        repeat(3) { File(store, "incoming-abandoned-$it/model.q8.gguf").apply { parentFile!!.mkdirs() }.writeBytes(ByteArray(4096)) }
        var opened = 0
        assertTrue(runCatching { TalkVoiceFolder.install(store, pinned, freeBytes = { 1024L }) { opened++; contents.getValue(it.path).byteInputStream() } }.isFailure)
        assertEquals(0, opened)
        assertTrue(entries(store).isEmpty())
        repeat(3) { File(store, "incoming-abandoned-$it/model.q8.gguf").apply { parentFile!!.mkdirs() }.writeBytes(ByteArray(4096)) }
        TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }.close()
        assertEquals(1, entries(store).size)
        assertTrue(entries(store).single().startsWith("voice-"))
        root.deleteRecursively()
    }

    @Test
    fun abandonedCopiesAreReclaimedEvenWhenTheVoiceIsAlreadyStaged() {
        val root = Files.createTempDirectory("talk-staged-hit").toFile()
        val store = File(root, "store")
        TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }.close()
        File(store, "incoming-abandoned/model.q8.gguf").apply { parentFile!!.mkdirs() }.writeBytes(ByteArray(4096))
        TalkVoiceFolder.use(store, pinned)!!.close()
        assertEquals(1, entries(store).size)
        File(store, "incoming-abandoned/model.q8.gguf").apply { parentFile!!.mkdirs() }.writeBytes(ByteArray(4096))
        var opened = 0
        TalkVoiceFolder.install(store, pinned) { opened++; contents.getValue(it.path).byteInputStream() }.close()
        assertEquals(0, opened)
        assertEquals(1, entries(store).size)
        assertTrue(entries(store).single().startsWith("voice-"))
        root.deleteRecursively()
    }

    @Test
    fun aStoreAnotherLaunchCreatedFirstIsAcceptedButAFileInItsPlaceIsNot() {
        val root = Files.createTempDirectory("talk-store-race").toFile()
        val store = File(root, "store")
        TalkVoiceFolder.makeStore(store) { racing -> racing.mkdirs(); false }
        assertTrue(store.isDirectory)
        val occupied = File(root, "occupied").apply { writeText("not a folder") }
        assertTrue(runCatching { TalkVoiceFolder.makeStore(occupied) { false } }.isFailure)
        root.deleteRecursively()
    }

    private fun gone(folder: File): Boolean {
        val deadline = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
        while (folder.exists() && System.nanoTime() < deadline) Thread.onSpinWait()
        return !folder.exists()
    }

    @Test
    fun aVoiceRemovedWhileItLoadsIsGoneAtOnceForReadersAndDeletedWhenTheLoadEnds() {
        val root = Files.createTempDirectory("talk-remove-leased").toFile()
        val store = File(root, "store")
        val loading = TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }
        TalkVoiceFolder.remove(store)
        assertNull("a removed voice no longer counts as in", TalkVoiceFolder.staged(store, pinned))
        assertTrue("the load still reads its files", File(loading.folder, "model.q8.gguf").isFile)
        loading.close()
        assertTrue("the copy goes once the load lets go", gone(loading.folder))
        root.deleteRecursively()
    }

    @Test
    fun anOutdatedCopyStillLoadingIsDeletedWhenItsLoadEnds() {
        val root = Files.createTempDirectory("talk-outdated-leased").toFile()
        val store = File(root, "store")
        val loading = TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }
        val newPins = pinned.map { if (it.path == "config.json") it.copy(sha256 = "0".repeat(64)) else it }
        TalkVoiceFolder.reclaim(store, newPins)
        assertTrue(loading.folder.isDirectory)
        loading.close()
        assertTrue(gone(loading.folder))
        root.deleteRecursively()
    }

    @Test
    fun installingTheSamePinsAgainWhileARemovedCopyStillLoadsMakesAFreshCopyAndTheOldOneGoes() {
        val root = Files.createTempDirectory("talk-reinstall").toFile()
        val store = File(root, "store")
        val loading = TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }
        TalkVoiceFolder.remove(store)
        var opened = 0
        val again = TalkVoiceFolder.install(store, pinned) { opened++; contents.getValue(it.path).byteInputStream() }
        assertTrue("a removed voice is copied again, not brought back", opened > 0)
        assertFalse(loading.folder == again.folder)
        assertEquals(again.folder, TalkVoiceFolder.staged(store, pinned))
        assertTrue("the old load still reads its files", File(loading.folder, "model.q8.gguf").isFile)
        loading.close()
        again.close()
        assertTrue(gone(loading.folder))
        assertEquals(again.folder, TalkVoiceFolder.staged(store, pinned))
        assertEquals(listOf(again.folder.name), entries(store))
        root.deleteRecursively()
    }

    @Test
    fun theLastLoadEndingWhileRemoveDecidesStillDeletesTheCopy() {
        val root = Files.createTempDirectory("talk-remove-race").toFile()
        val store = File(root, "store")
        val loading = TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }
        TalkVoiceFolder.beforeLeaseCheck = { loading.close() }
        try {
            TalkVoiceFolder.remove(store)
        } finally {
            TalkVoiceFolder.beforeLeaseCheck = {}
        }
        assertNull(TalkVoiceFolder.staged(store, pinned))
        assertTrue("nothing reads the copy any more, so it goes", gone(loading.folder))
        root.deleteRecursively()
    }

    @Test
    fun aVoiceRemovedWhileItLoadsStaysRemovedWhenTheAppDiesBeforeTheLoadEnds() {
        val root = Files.createTempDirectory("talk-remove-death").toFile()
        val store = File(root, "store")
        val loading = TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }
        TalkVoiceFolder.remove(store)
        val restarted = File(root, "restarted")
        Files.walk(store.toPath()).use { paths ->
            paths.forEach { path -> Files.copy(path, restarted.toPath().resolve(store.toPath().relativize(path).toString())) }
        }
        val copied = File(restarted, loading.folder.name)
        assertTrue("the files outlived the app", File(copied, "model.q8.gguf").isFile)
        assertNull("a new process sees no voice", TalkVoiceFolder.staged(restarted, pinned))
        assertNull(TalkVoiceFolder.use(restarted, pinned))
        TalkVoiceFolder.reclaim(restarted, pinned)
        assertFalse("the next check deletes what the dead process left", copied.exists())
        loading.close()
        root.deleteRecursively()
    }

    @Test
    fun aRemovedCopyWithTwoLoadsGoesOnlyWhenBothEnd() {
        val root = Files.createTempDirectory("talk-two-leases").toFile()
        val store = File(root, "store")
        TalkVoiceFolder.install(store, pinned) { contents.getValue(it.path).byteInputStream() }.close()
        val first = TalkVoiceFolder.use(store, pinned)!!
        val second = TalkVoiceFolder.use(store, pinned)!!
        TalkVoiceFolder.remove(store)
        assertNull(TalkVoiceFolder.staged(store, pinned))
        first.close()
        TalkVoiceFolder.reclaim(store, pinned)
        assertTrue("the second load still reads it", File(second.folder, "model.q8.gguf").isFile)
        second.close()
        assertTrue(gone(second.folder))
        root.deleteRecursively()
    }

    private fun entries(store: File): List<String> = store.listFiles().orEmpty().map { it.name }.filter { !it.startsWith(".") }.sorted()

    @Test
    fun everySharedHostileValueIsRefusedAsAFolderAndAVoice() {
        val hostile = sharedHostileStrings()
        assertTrue("the shared list loaded", hostile.size > 50)
        val root = Files.createTempDirectory("talk-hostile").toFile()
        for ((id, value) in hostile) {
            assertNull(id, TalkVoiceFolder.voiceName(value))
            assertNotNull(id, TalkVoiceFolder.check(File(value), listOf(root)))
            assertNotNull(id, TalkVoiceFolder.check(File(root, value), listOf(root)))
            assertTrue(id, runCatching { TalkVoiceFolder.installFrom(File(root, value), listOf(root), File(root, "store")) }.isFailure)
            assertFalse(id, Phonon.plain(value).contains(0.toByte()))
            assertFalse(id, Phonon.names(Phonon.plain(value) + byteArrayOf(0, 0)).any { it.isEmpty() || it.contains('\u0000') })
        }
        assertEquals("Harper", TalkVoiceFolder.voiceName("Harper"))
        assertTrue(entries(File(root, "store")).isEmpty())
        root.deleteRecursively()
    }

    private fun sha256(text: String) = MessageDigest.getInstance("SHA-256").digest(text.toByteArray()).joinToString("") { "%02x".format(it) }

    private fun sharedHostileStrings(): List<Pair<String, String>> {
        val module = File(repo, "scripts/security/hostile-inputs.mjs")
        val output = Files.createTempFile("hostile", ".json").toFile()
        val process = ProcessBuilder(
            "node",
            "--input-type=module",
            "-e",
            "const m = await import(process.argv[1]); console.log(JSON.stringify(m.HOSTILE_STRINGS.map((v) => [v.id, v.value])))",
            module.toURI().toString(),
        ).redirectErrorStream(true).redirectOutput(output).start()
        val finished = process.waitFor(30, TimeUnit.SECONDS)
        if (!finished) process.destroyForcibly()
        assertTrue("node finished within 30 s", finished)
        val text = output.readText().also { output.delete() }
        assertEquals(text, 0, process.exitValue())
        val rows = JSONArray(text.trim())
        return (0 until rows.length()).map { rows.getJSONArray(it).let { row -> row.getString(0) to row.getString(1) } }
    }
}
