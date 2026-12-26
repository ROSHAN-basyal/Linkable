package dev.linkable.core.files

import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.FileBad
import dev.linkable.core.protocol.FileDone
import dev.linkable.core.protocol.FileEnd
import dev.linkable.core.protocol.FileGo
import dev.linkable.core.protocol.FileInfo
import dev.linkable.core.protocol.FilePull
import dev.linkable.core.protocol.FilePush
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.WireError
import dev.linkable.core.protocol.safeFileName
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerError
import java.io.IOException
import java.io.InputStream
import java.security.MessageDigest
import java.util.concurrent.atomic.AtomicBoolean
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.channels.ReceiveChannel
import kotlinx.coroutines.channels.SendChannel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.launch
import kotlinx.coroutines.runInterruptible
import kotlinx.coroutines.selects.select
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/** Moves one file over one connection (docs/PROTOCOL.md 5). Disk and network work at the same time. */
internal class FileExchange(private val io: CoroutineDispatcher, private val storage: DownloadStorage) {
    sealed interface Result {
        /** False when the other side may still be sending or expecting something. */
        val reusable: Boolean

        data class Done(val name: String?, val uri: String?, val bytes: Long) : Result {
            override val reusable get() = true
        }

        data class Rejected(val problem: TransferProblem, override val reusable: Boolean) : Result
    }

    // Phone to PC

    suspend fun upload(peer: PeerConnection, id: String, source: UploadSource, progress: (Long) -> Unit): Result {
        val size = source.size
        peer.put(FilePush(id, safeFileName(source.name), size, source.mime, source.mtime))
        // To resume, the PC first reads again what it already has.
        val answerToPush = peer.message(ANSWER_LIMIT)
        if (answerToPush is FileBad && answerToPush.reason == "disk") {
            return Result.Rejected(TransferProblem.PcDisk, reusable = true)
        }
        val offset = (answerToPush as? FileGo)?.offset ?: throw BadRequest()
        if (offset < 0 || size != null && offset > size) throw BadRequest()
        progress(offset)
        val complete = AtomicBoolean()
        return coroutineScope {
            val sender = async {
                val sent = send(peer, source, offset, progress)
                complete.set(true)
                peer.put(FileEnd(sent.hash))
                sent.bytes
            }
            // The PC may refuse half-way, for example because its disk is full. Sending the rest would be a waste.
            val answer = async { peer.message(limit = null) }
            select<Unit> {
                sender.onAwait { }
                answer.onAwait { }
            }
            // A quick PC can answer the last frame before the sender has returned from writing it.
            if (answer.isCompleted && !complete.get()) {
                val early = answer.await()
                sender.cancel()
                return@coroutineScope Result.Rejected(refusal(early), reusable = false)
            }
            val sent = sender.await()
            val message = withTimeoutOrNull(ANSWER_LIMIT) { answer.await() } ?: throw IOException("No answer")
            if (message is FileDone) Result.Done(message.name?.let(::safeFileName), null, sent)
            else Result.Rejected(refusal(message), reusable = true)
        }
    }

    private fun refusal(message: Message): TransferProblem = when ((message as? FileBad)?.reason) {
        "hash" -> TransferProblem.Damaged
        "size" -> TransferProblem.SizeChanged
        "disk" -> TransferProblem.PcDisk
        else -> throw BadRequest()
    }

    private suspend fun send(peer: PeerConnection, source: UploadSource, offset: Long, progress: (Long) -> Unit): Sent =
        coroutineScope {
            val chunks = Channel<ByteArray>(QUEUE)
            val reader = async { readSource(source, offset, chunks) }
            var position = offset
            for (chunk in chunks) {
                peer.put(Frame.Data(chunk))
                position += chunk.size
                progress(position)
            }
            reader.await()
        }

    private suspend fun readSource(source: UploadSource, offset: Long, chunks: SendChannel<ByteArray>): Sent {
        val size = source.size
        val digest = MessageDigest.getInstance("SHA-256")
        val input = reading { source.open() }
        try {
            if (!reading { digest.addStart(input, offset) }) throw LocalProblem(TransferProblem.SourceUnreadable)
            var position = offset
            while (true) {
                val chunk = reading { nextChunk(input) } ?: break
                position += chunk.size
                if (size != null && position > size) break
                digest.update(chunk)
                chunks.send(chunk)
            }
            // The file grew or shrank since it was shared.
            if (size != null && position != size) throw LocalProblem(TransferProblem.SourceUnreadable)
            chunks.close()
            return Sent(digest.hex(), position)
        } finally {
            withContext(NonCancellable + io) { closeQuietly(input) }
        }
    }

    // PC to phone

    /** [commit] runs the step that makes the file visible; it decides whether that may still happen. */
    suspend fun download(
        peer: PeerConnection,
        pcId: String,
        offer: IncomingOffer,
        known: PublishedDownload?,
        progress: (Long) -> Unit,
        commit: suspend (() -> PublishedDownload) -> PublishedDownload,
    ): Result {
        val published = known ?: saving { storage.published(pcId, offer.id) }
        if (published != null) return confirm(peer, offer, published, commit)
        val partial = saving { storage.open(pcId, offer) }
        val result = try {
            receive(peer, offer, partial, progress, commit)
        } catch (error: LocalProblem) {
            // Tell the PC why. It may not listen until it has sent everything, so do not wait for that.
            tell(peer, FileBad(if (error.problem == TransferProblem.SizeChanged) "size" else "disk"))
            if (error.problem == TransferProblem.SizeChanged) saving { storage.discard(pcId, offer.id) }
            throw error
        } finally {
            withContext(NonCancellable + io) { closeQuietly(partial) }
        }
        when (result) {
            is Result.Done -> peer.put(FileDone(result.name))
            is Result.Rejected -> {
                // Without the partial the next attempt starts at 0, and later interruptions resume from there.
                saving { storage.discard(pcId, offer.id) }
                peer.put(FileBad(if (result.problem == TransferProblem.Damaged) "hash" else "size"))
            }
        }
        return result
    }

    /** The file is here already, but the PC did not hear about it. */
    private suspend fun confirm(
        peer: PeerConnection,
        offer: IncomingOffer,
        published: PublishedDownload,
        commit: suspend (() -> PublishedDownload) -> PublishedDownload,
    ): Result {
        var left = offer.size - pull(peer, offer, offer.size)
        while (true) {
            val frame = peer.next(FRAME_LIMIT)
            if (frame !is Frame.Data) {
                if (frame.endHash() != published.sha256.lowercase()) throw BadRequest()
                break
            }
            // The PC may insist on sending it all again.
            left -= frame.bytes.size
            if (frame.bytes.isEmpty() || left < 0) throw BadRequest()
        }
        val file = commit { published }
        peer.put(FileDone(file.name))
        return Result.Done(file.name, file.uri, offer.size)
    }

    private suspend fun receive(
        peer: PeerConnection,
        offer: IncomingOffer,
        partial: DownloadPartial,
        progress: (Long) -> Unit,
        commit: suspend (() -> PublishedDownload) -> PublishedDownload,
    ): Result {
        val digest = MessageDigest.getInstance("SHA-256")
        // Reading a big partial again takes seconds. Do it before the PC starts to wait for us.
        var have = saving { partial.length() }
        if (have > offer.size || have > 0 && !saving { partial.input().use { digest.addStart(it, have) } }) {
            saving { partial.clear() }
            digest.reset()
            have = 0
        }
        requireSpace(offer.size - have)
        val offset = pull(peer, offer, have)
        if (offset != have) {
            saving { partial.clear() }
            digest.reset()
        }
        progress(offset)
        val end = coroutineScope {
            val chunks = Channel<ByteArray>(QUEUE)
            val writer = launch { save(partial, digest, offset, offer.size, chunks, progress) }
            val end = receiveData(peer, offer.size - offset, chunks)
            chunks.close()
            writer.join()
            end
        }
        val hash = digest.hex()
        return when {
            !end.complete -> Result.Rejected(TransferProblem.SizeChanged, reusable = true)
            end.hash != hash -> Result.Rejected(TransferProblem.Damaged, reusable = true)
            else -> {
                val file = commit { partial.publish(hash) }
                Result.Done(file.name, file.uri, offer.size)
            }
        }
    }

    private suspend fun receiveData(peer: PeerConnection, expected: Long, chunks: SendChannel<ByteArray>): End {
        var left = expected
        while (true) {
            val frame = peer.next(FRAME_LIMIT)
            if (frame !is Frame.Data) return End(frame.endHash(), complete = left == 0L)
            left -= frame.bytes.size
            if (frame.bytes.isEmpty()) throw BadRequest()
            if (left < 0) throw LocalProblem(TransferProblem.SizeChanged)
            chunks.send(frame.bytes)
        }
    }

    private suspend fun save(
        partial: DownloadPartial,
        digest: MessageDigest,
        offset: Long,
        size: Long,
        chunks: ReceiveChannel<ByteArray>,
        progress: (Long) -> Unit,
    ) {
        val output = saving { partial.append() }
        var position = offset
        var checkedAt = offset
        try {
            for (chunk in chunks) {
                saving { output.write(chunk) }
                digest.update(chunk)
                position += chunk.size
                progress(position)
                if (position - checkedAt >= SPACE_CHECK_EVERY) {
                    // Something else on the phone may be filling the storage at the same time.
                    checkedAt = position
                    requireSpace(size - position)
                }
            }
            saving { output.close() }
        } finally {
            withContext(NonCancellable + io) { closeQuietly(output) }
        }
    }

    private suspend fun requireSpace(bytes: Long) {
        if (saving { storage.freeBytes() } - bytes < KEEP_FREE) throw LocalProblem(TransferProblem.PhoneFull)
    }

    /** Returns where the PC starts: at [offset], or at 0 if it does not trust our earlier part. */
    private suspend fun pull(peer: PeerConnection, offer: IncomingOffer, offset: Long): Long {
        peer.put(FilePull(offer.id, offset))
        val info = peer.message(ANSWER_LIMIT) as? FileInfo ?: throw BadRequest()
        if (info.id != offer.id || info.size != offer.size) throw BadRequest()
        if (info.offset != offset && info.offset != 0L) throw BadRequest()
        return info.offset
    }

    // Helpers

    private suspend fun PeerConnection.next(limit: Long?): Frame {
        val frame = if (limit == null) read()
        else withTimeoutOrNull(limit) { read() } ?: throw IOException("The PC stopped answering")
        val error = (frame as? Frame.JsonFrame)?.message as? WireError
        if (error != null) throw PeerError(error.code)
        return frame
    }

    private suspend fun PeerConnection.message(limit: Long?): Message =
        (next(limit) as? Frame.JsonFrame)?.message ?: throw BadRequest()

    private suspend fun PeerConnection.put(message: Message) = put(Frame.JsonFrame(message))

    private suspend fun PeerConnection.put(frame: Frame) {
        withTimeoutOrNull(FRAME_LIMIT) {
            write(frame)
            true
        } ?: throw IOException("The PC stopped reading")
    }

    private suspend fun tell(peer: PeerConnection, message: Message) {
        try {
            withTimeoutOrNull(500) { peer.send(message) }
        } catch (_: IOException) {
            // The connection is given up anyway.
        }
    }

    private fun Frame.endHash(): String {
        val hash = ((this as? Frame.JsonFrame)?.message as? FileEnd)?.sha256?.lowercase() ?: throw BadRequest()
        if (hash.length != 64 || hash.any { it !in HEX }) throw BadRequest()
        return hash
    }

    private suspend fun <T> saving(block: () -> T): T = local(TransferProblem.PhoneDisk, block)
    private suspend fun <T> reading(block: () -> T): T = local(TransferProblem.SourceUnreadable, block)

    /** Content providers throw whatever they like, so everything counts as a failure of the file. */
    private suspend fun <T> local(problem: TransferProblem, block: () -> T): T = try {
        runInterruptible(io, block)
    } catch (error: CancellationException) {
        throw error
    } catch (error: LocalProblem) {
        throw error
    } catch (_: Exception) {
        throw LocalProblem(problem)
    }

    private fun closeQuietly(resource: AutoCloseable) {
        try {
            resource.close()
        } catch (_: Exception) {
            // Everything that matters was written and closed before.
        }
    }

    /** InputStream.readNBytes would do this, but Android has it only since version 13. */
    private fun nextChunk(input: InputStream): ByteArray? {
        val buffer = ByteArray(CHUNK)
        var count = 0
        while (count < buffer.size) {
            val n = input.read(buffer, count, buffer.size - count)
            if (n <= 0) break
            count += n
        }
        return when (count) {
            0 -> null
            buffer.size -> buffer
            else -> buffer.copyOf(count)
        }
    }

    /** Adds the first [count] bytes. False if there are fewer. */
    private fun MessageDigest.addStart(input: InputStream, count: Long): Boolean {
        val buffer = ByteArray(CHUNK)
        var left = count
        while (left > 0) {
            val n = input.read(buffer, 0, minOf(buffer.size.toLong(), left).toInt())
            if (n <= 0) return false
            update(buffer, 0, n)
            left -= n
        }
        return true
    }

    private fun MessageDigest.hex(): String = digest().joinToString("") { byte ->
        val value = byte.toInt() and 255
        "${HEX[value ushr 4]}${HEX[value and 15]}"
    }

    private class Sent(val hash: String, val bytes: Long)
    private class End(val hash: String, val complete: Boolean)

    private companion object {
        const val HEX = "0123456789abcdef"
        const val CHUNK = 256 * 1024
        const val QUEUE = 4

        /** The other side stores or fetches one frame. */
        const val FRAME_LIMIT = 30_000L

        /** The other side may have to read a big file from its disk first. */
        const val ANSWER_LIMIT = 120_000L
        const val KEEP_FREE = 200L * 1024 * 1024
        const val SPACE_CHECK_EVERY = 32L * 1024 * 1024
    }
}
