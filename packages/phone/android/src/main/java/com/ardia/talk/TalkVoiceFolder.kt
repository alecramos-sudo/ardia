package com.ardia.talk

import java.io.File
import java.io.FileOutputStream
import java.io.InputStream
import java.io.RandomAccessFile
import java.nio.file.Files
import java.nio.file.LinkOption
import java.security.MessageDigest
import java.util.UUID

object TalkVoiceFolder {
    data class Pinned(val path: String, val bytes: Long, val sha256: String)

    const val MARKER = "voice.sha256"
    private const val READY_PREFIX = "voice-"
    private const val INCOMING_PREFIX = "incoming-"
    private const val LOCK = ".lock"
    private const val SPACE_MARGIN = 16L shl 20

    val VOICES = listOf("Harper", "Juniper", "Miles", "Preston", "Maeve", "Hugh")

    val VOICE_SHA256 = mapOf(
        "Harper" to "007d6468bcc85bad68590a567d2bc6ab37b14730ba302eba2b0b6152c263ad77",
        "Juniper" to "0cde0e23b22e64f39a8f6fb00444c0cb979a6a268078d0a4830c15dfd11bb491",
        "Miles" to "ec7785c2747f7360797cfdfcf440aa06685dc9de7f7c781491ef46647d6be17f",
        "Preston" to "a29262436888526ed283292cdc86cd74c53bae7b522df495aeec25907cc9a014",
        "Maeve" to "5cf22b2ee74b2033180bb3fc14af79c58bbc02f0f0fa0db10f70172915c21599",
        "Hugh" to "ad1a4c6cdc5a1bed165b6aa6e28ce9d1deb1a9e1ab3d4d6b1aa3442292464d2b",
    )

    val FILES: List<Pinned> = listOf(
        Pinned("config.json", 4_634, "b5d0f88353638370d94035b7d73d7d6577c0554d78f8d7ecfd40490aae39ae85"),
        Pinned("tokenizer.json", 277_967, "691a00068fa7b989f2f3e5ae5daa2d1a5bb319f2d5360deafcfb19a8bb6e7936"),
        Pinned("model.q8.gguf", 64_512_352, "a7d9aad2cd6dc66473f24a08bc6d2939030ef4d751ef82349361fbef3272dbae"),
    ) + VOICES.map { Pinned("voices/$it.safetensors", 256_080, VOICE_SHA256.getValue(it)) }

    fun voiceName(name: String?): String? = VOICES.firstOrNull { it == name }

    fun key(files: List<Pinned> = FILES): String =
        hex(MessageDigest.getInstance("SHA-256").digest(files.joinToString("\n") { "${it.path}\t${it.bytes}\t${it.sha256}" }.toByteArray())).take(16)

    fun staged(store: File, files: List<Pinned> = FILES): File? {
        val key = key(files)
        return store.listFiles()
            ?.filter { it.name.startsWith("$READY_PREFIX$key-") }
            ?.sortedBy { it.name }
            ?.firstOrNull { isStaged(it, key, files) }
    }

    private fun isStaged(folder: File, key: String, files: List<Pinned>): Boolean {
        val marker = File(folder, MARKER)
        if (!Files.isRegularFile(marker.toPath(), LinkOption.NOFOLLOW_LINKS)) return false
        if (runCatching { marker.readText() }.getOrNull() != key) return false
        return layoutProblem(folder, files, extra = setOf(MARKER)) == null
    }

    class Lease internal constructor(val folder: File, val copied: Boolean, private val release: () -> Unit) : AutoCloseable {
        private var closed = false

        override fun close() {
            synchronized(this) {
                if (closed) return
                closed = true
            }
            release()
        }
    }

    private class Leases {
        private val counts = mutableMapOf<String, Int>()

        fun take(name: String) {
            synchronized(counts) { counts[name] = (counts[name] ?: 0) + 1 }
        }

        fun give(name: String): Boolean =
            synchronized(counts) {
                val left = (counts[name] ?: 1) - 1
                if (left <= 0) counts.remove(name) else counts[name] = left
                left <= 0
            }

        fun held(name: String): Boolean = synchronized(counts) { name in counts }
    }

    @Volatile
    internal var beforeLeaseCheck: (File) -> Unit = {}

    private val stores = mutableMapOf<String, Leases>()

    private fun leasesOf(store: File): Leases = synchronized(stores) { stores.getOrPut(store.absoluteFile.normalize().path) { Leases() } }

    internal fun makeStore(store: File, makeDirectories: (File) -> Boolean = { it.mkdirs() }) {
        if (store.isDirectory) return
        if (!makeDirectories(store) && !store.isDirectory) throw IllegalStateException("the voice store can't be made")
    }

    private fun <T> exclusive(store: File, work: (Leases) -> T): T {
        makeStore(store)
        val leases = leasesOf(store)
        synchronized(leases) {
            RandomAccessFile(File(store, LOCK), "rw").use { file ->
                file.channel.lock().use { return work(leases) }
            }
        }
    }

    private fun lease(leases: Leases, folder: File, copied: Boolean = false): Lease {
        leases.take(folder.name)
        return Lease(folder, copied) {
            if (leases.give(folder.name)) {
                val store = folder.parentFile ?: return@Lease
                Thread({ runCatching { exclusive(store) { deleteRetired(store, it) } } }, "talk-voice-cleanup").start()
            }
        }
    }

    private fun readyFolders(store: File): List<File> = store.listFiles()?.filter { it.name.startsWith(READY_PREFIX) }.orEmpty()

    private fun retire(folder: File, leases: Leases) {
        val marker = File(folder, MARKER)
        if (Files.exists(marker.toPath(), LinkOption.NOFOLLOW_LINKS) && !marker.delete()) throw IllegalStateException("the voice copy can't be retired")
        beforeLeaseCheck(folder)
        if (!leases.held(folder.name)) folder.deleteRecursively()
    }

    private fun retireAllBut(store: File, leases: Leases, keep: File?) {
        reclaimAbandoned(store)
        for (folder in readyFolders(store)) if (folder != keep) retire(folder, leases)
    }

    private fun deleteRetired(store: File, leases: Leases) {
        for (folder in readyFolders(store)) {
            if (!Files.exists(File(folder, MARKER).toPath(), LinkOption.NOFOLLOW_LINKS) && !leases.held(folder.name)) folder.deleteRecursively()
        }
    }

    private fun reclaimAbandoned(store: File) {
        store.listFiles()?.filter { it.name.startsWith(INCOMING_PREFIX) }?.forEach { it.deleteRecursively() }
    }

    fun use(store: File, files: List<Pinned> = FILES): Lease? =
        if (!store.isDirectory) null else exclusive(store) { leases ->
            reclaimAbandoned(store)
            staged(store, files)?.let { lease(leases, it) }
        }

    fun reclaim(store: File, files: List<Pinned> = FILES) {
        if (!store.isDirectory) return
        exclusive(store) { leases -> retireAllBut(store, leases, staged(store, files)) }
    }

    fun remove(store: File) {
        if (!store.isDirectory) return
        exclusive(store) { leases -> retireAllBut(store, leases, keep = null) }
    }

    fun install(
        store: File,
        files: List<Pinned> = FILES,
        freeBytes: (File) -> Long = { it.usableSpace },
        open: (Pinned) -> InputStream,
    ): Lease = exclusive(store) { leases ->
        staged(store, files)?.let { current ->
            retireAllBut(store, leases, keep = current)
            return@exclusive lease(leases, current)
        }
        retireAllBut(store, leases, keep = null)
        val key = key(files)
        val needed = files.sumOf { it.bytes } + SPACE_MARGIN
        val free = freeBytes(store)
        if (free < needed) throw IllegalStateException("not enough free space for the voice: $needed bytes needed, $free free")
        val incoming = File(store, INCOMING_PREFIX + UUID.randomUUID())
        val ready = File(store, "$READY_PREFIX$key-${UUID.randomUUID()}")
        try {
            for (pinned in files) copyChecked(pinned, File(incoming, pinned.path), open)
            File(incoming, MARKER).writeText(key)
            if (!incoming.renameTo(ready)) throw IllegalStateException("the voice can't be moved into place")
        } finally {
            if (incoming.exists()) incoming.deleteRecursively()
        }
        lease(leases, ready, copied = true)
    }

    fun installFrom(source: File, allowedRoots: List<File>, store: File, files: List<Pinned> = FILES): Lease {
        use(store, files)?.let { return it }
        val root = checkedSource(source, allowedRoots, files).getOrElse { throw IllegalStateException(it.message) }
        return install(store, files) { pinned -> Files.newInputStream(root.toPath().resolve(pinned.path), LinkOption.NOFOLLOW_LINKS) }
    }

    fun check(folder: File?, allowedRoots: List<File>, files: List<Pinned> = FILES): String? =
        checkedSource(folder, allowedRoots, files).exceptionOrNull()?.message

    private fun checkedSource(folder: File?, allowedRoots: List<File>, files: List<Pinned>): Result<File> {
        fun refuse(reason: String) = Result.failure<File>(IllegalStateException(reason))
        if (folder == null || folder.path.isEmpty() || folder.path.length > 1024 || folder.path.any { it.code < 0x20 }) return refuse("no voice folder")
        val roots = allowedRoots.mapNotNull { root -> runCatching { root.canonicalFile }.getOrNull() }
        val canonical = runCatching { folder.canonicalFile }.getOrNull() ?: return refuse("the voice folder can't be read")
        if (roots.none { root -> canonical.path.startsWith(root.path + File.separator) }) return refuse("the voice folder is outside the app's own storage")
        if (!Files.isDirectory(canonical.toPath(), LinkOption.NOFOLLOW_LINKS)) return refuse("the voice folder is missing")
        layoutProblem(canonical, files, extra = emptySet())?.let { return refuse(it) }
        return Result.success(canonical)
    }

    private fun layoutProblem(folder: File, files: List<Pinned>, extra: Set<String>): String? {
        val expected = files.associateBy { it.path }
        val directories = expected.keys.mapNotNull { it.substringBeforeLast('/', "").takeIf(String::isNotEmpty) }.toSet()
        val found = mutableSetOf<String>()
        val walk = ArrayDeque(listOf(folder to ""))
        while (walk.isNotEmpty()) {
            val (dir, prefix) = walk.removeFirst()
            val entries = dir.listFiles() ?: return "the voice folder can't be listed"
            if (entries.size > files.size + directories.size + extra.size) return "the voice folder holds more than the voice"
            for (entry in entries) {
                val relative = prefix + entry.name
                val path = entry.toPath()
                when {
                    Files.isSymbolicLink(path) -> return "the voice folder holds a link: $relative"
                    Files.isDirectory(path, LinkOption.NOFOLLOW_LINKS) && relative in directories -> walk.addLast(entry to "$relative/")
                    Files.isRegularFile(path, LinkOption.NOFOLLOW_LINKS) && (relative in expected || relative in extra) -> found += relative
                    else -> return "the voice folder holds something it shouldn't: $relative"
                }
            }
        }
        for (pinned in files) {
            if (pinned.path !in found) return "the voice folder is missing ${pinned.path}"
            val size = File(folder, pinned.path).length()
            if (size != pinned.bytes) return "${pinned.path} is $size bytes, not ${pinned.bytes}"
        }
        return null
    }

    private fun copyChecked(pinned: Pinned, target: File, open: (Pinned) -> InputStream) {
        target.parentFile?.mkdirs()
        val digest = MessageDigest.getInstance("SHA-256")
        var size = 0L
        open(pinned).use { input ->
            FileOutputStream(target).use { output ->
                val buffer = ByteArray(1 shl 20)
                while (true) {
                    val read = input.read(buffer)
                    if (read < 0) break
                    size += read
                    if (size > pinned.bytes) throw IllegalStateException("${pinned.path} is longer than the pinned file")
                    digest.update(buffer, 0, read)
                    output.write(buffer, 0, read)
                }
                output.fd.sync()
            }
        }
        if (size != pinned.bytes) throw IllegalStateException("${pinned.path} is $size bytes, not ${pinned.bytes}")
        if (hex(digest.digest()) != pinned.sha256) throw IllegalStateException("${pinned.path} isn't the pinned file")
    }

    private fun hex(bytes: ByteArray): String = bytes.joinToString("") { "%02x".format(it) }
}
