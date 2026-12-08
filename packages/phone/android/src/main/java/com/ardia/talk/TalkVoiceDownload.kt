package com.ardia.talk

import java.io.Closeable
import java.io.File
import java.io.FileOutputStream
import java.io.FilterInputStream
import java.io.IOException
import java.io.InputStream
import java.net.URI
import java.security.MessageDigest
import java.util.UUID
import java.util.concurrent.CancellationException
import java.util.zip.ZipEntry
import java.util.zip.ZipFile

class TalkVoiceDownload(
    private val store: File,
    private val scratch: File,
    private val transport: Transport,
    private val pin: TalkVoicePack.Pin = TalkVoicePack.PINNED,
    private val files: List<TalkVoiceFolder.Pinned> = TalkVoiceFolder.FILES,
    private val freeBytes: (File) -> Long = { it.usableSpace },
) {
    fun interface Transport {
        fun get(url: String): Response
    }

    class Response(val status: Int, val location: String?, val length: Long?, val body: InputStream) : Closeable {
        override fun close() = body.close()
    }

    sealed class Problem(message: String, cause: Throwable? = null) : Exception(message, cause) {
        class Offline(cause: IOException) : Problem("the network failed: ${cause.message ?: cause.javaClass.simpleName}", cause)
        class Status(val code: Int) : Problem("the server answered $code")
        class Redirects(reason: String) : Problem(reason)
        class WrongSize(val got: Long) : Problem("the download is $got bytes or more, not the pinned size")
        class WrongHash : Problem("the download isn't the pinned file")
        class Archive(reason: String, cause: Throwable? = null) : Problem("the voice archive is unusable: $reason", cause)
        class NoRoom(val needed: Long, val free: Long) : Problem("not enough free space: $needed bytes needed, $free free")
    }

    fun fetch(isCancelled: () -> Boolean = { false }, progress: (Double) -> Unit = {}): TalkVoiceFolder.Lease {
        reclaimArchives(scratch)
        if (!scratch.isDirectory && !scratch.mkdirs() && !scratch.isDirectory) throw Problem.Archive("the download folder can't be made")
        val needed = pin.bytes + files.sumOf { it.bytes } + SPACE_MARGIN
        val free = freeBytes(scratch)
        if (free < needed) throw Problem.NoRoom(needed, free)
        val archive = File(scratch, ARCHIVE_PREFIX + UUID.randomUUID() + ".zip")
        try {
            download(archive, isCancelled, progress)
            return unpack(archive, isCancelled)
        } finally {
            archive.delete()
        }
    }

    private fun download(archive: File, isCancelled: () -> Boolean, progress: (Double) -> Unit) {
        var url = pin.url
        val plainAllowed = URI(pin.url).scheme == "http"
        for (hop in 0..MAX_REDIRECTS) {
            checkCancelled(isCancelled)
            val response = try {
                transport.get(url)
            } catch (failure: IOException) {
                throw Problem.Offline(failure)
            }
            response.use {
                when (it.status) {
                    in 300..399 -> url = redirected(url, it.location, plainAllowed)
                    200 -> return receive(it, archive, isCancelled, progress)
                    else -> throw Problem.Status(it.status)
                }
            }
        }
        throw Problem.Redirects("more than $MAX_REDIRECTS redirects")
    }

    private fun redirected(from: String, location: String?, plainAllowed: Boolean): String {
        if (location.isNullOrEmpty() || location.length > MAX_URL || location.any { it.code < 0x20 || it.code == 0x7f }) throw Problem.Redirects("a redirect without a usable address")
        val next = runCatching { URI(from).resolve(location) }.getOrNull() ?: throw Problem.Redirects("a redirect to an address that can't be read")
        val scheme = next.scheme?.lowercase()
        if (scheme != "https" && !(plainAllowed && scheme == "http")) throw Problem.Redirects("a redirect away from https")
        if (next.rawUserInfo != null || next.host.isNullOrEmpty()) throw Problem.Redirects("a redirect to an address with no host or with a login")
        val resolved = next.toASCIIString()
        if (resolved.length > MAX_URL) throw Problem.Redirects("a redirect to an address longer than $MAX_URL characters")
        return resolved
    }

    private fun receive(response: Response, archive: File, isCancelled: () -> Boolean, progress: (Double) -> Unit) {
        response.length?.let { if (it >= 0 && it != pin.bytes) throw Problem.WrongSize(it) }
        val digest = MessageDigest.getInstance("SHA-256")
        var total = 0L
        var reported = -1.0
        progress(0.0)
        FileOutputStream(archive).use { output ->
            val buffer = ByteArray(BUFFER)
            while (true) {
                checkCancelled(isCancelled)
                val read = try {
                    response.body.read(buffer, 0, minOf(buffer.size.toLong(), pin.bytes + 1 - total).toInt().coerceAtLeast(1))
                } catch (failure: IOException) {
                    throw Problem.Offline(failure)
                }
                if (read < 0) break
                total += read
                if (total > pin.bytes) throw Problem.WrongSize(total)
                digest.update(buffer, 0, read)
                output.write(buffer, 0, read)
                val fraction = total.toDouble() / pin.bytes
                if (fraction - reported >= PROGRESS_STEP || total == pin.bytes) {
                    reported = fraction
                    progress(fraction)
                }
            }
            output.fd.sync()
        }
        if (total != pin.bytes) throw Problem.WrongSize(total)
        if (digest.digest().joinToString("") { "%02x".format(it) } != pin.sha256) throw Problem.WrongHash()
    }

    private fun unpack(archive: File, isCancelled: () -> Boolean): TalkVoiceFolder.Lease {
        checkCancelled(isCancelled)
        val zip = try {
            ZipFile(archive)
        } catch (failure: IOException) {
            throw Problem.Archive("it can't be opened", failure)
        }
        zip.use {
            val entries = entriesOf(it)
            return try {
                TalkVoiceFolder.install(store, files, freeBytes) { pinned -> Cancellable(it.getInputStream(entries.getValue(pinned.path)), isCancelled) }
            } catch (failure: CancellationException) {
                throw failure
            } catch (failure: IllegalStateException) {
                throw Problem.Archive(failure.message ?: "an entry isn't the pinned file", failure)
            } catch (failure: IOException) {
                throw Problem.Archive(failure.message ?: "an entry can't be read", failure)
            }
        }
    }

    private fun entriesOf(zip: ZipFile): Map<String, ZipEntry> {
        val listed = try {
            zip.entries().toList()
        } catch (failure: RuntimeException) {
            throw Problem.Archive("its list of entries can't be read", failure)
        }
        if (listed.size != files.size) throw Problem.Archive("${listed.size} entries, not ${files.size}")
        val byName = listed.associateBy { it.name }
        if (byName.size != listed.size) throw Problem.Archive("an entry is listed twice")
        for (pinned in files) {
            val entry = byName[pinned.path] ?: throw Problem.Archive("an entry that isn't pinned, in place of ${pinned.path}")
            if (entry.isDirectory || entry.size != pinned.bytes) throw Problem.Archive("${pinned.path} isn't ${pinned.bytes} bytes")
            if (entry.method != ZipEntry.STORED && entry.method != ZipEntry.DEFLATED) throw Problem.Archive("${pinned.path} is packed in a way the phone doesn't read")
        }
        return byName
    }

    private class Cancellable(input: InputStream, private val isCancelled: () -> Boolean) : FilterInputStream(input) {
        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            checkCancelled(isCancelled)
            return super.read(buffer, offset, length)
        }
    }

    companion object {
        const val MAX_REDIRECTS = 5
        private const val MAX_URL = 4096
        private const val BUFFER = 1 shl 16
        private const val PROGRESS_STEP = 0.005
        private const val SPACE_MARGIN = 32L shl 20
        private const val ARCHIVE_PREFIX = "voice-pack-"

        fun reclaimArchives(scratch: File) {
            scratch.listFiles()?.filter { it.name.startsWith(ARCHIVE_PREFIX) }?.forEach { it.delete() }
        }

        internal fun checkCancelled(isCancelled: () -> Boolean) {
            if (isCancelled()) throw CancellationException("the download was cancelled")
        }
    }
}
