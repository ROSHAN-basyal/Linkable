package dev.linkable.core.transport

import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Frames
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Welcome
import dev.linkable.core.protocol.WireError
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import java.io.BufferedInputStream
import java.io.IOException
import java.net.SocketTimeoutException
import javax.net.ssl.SSLSocket

internal class SocketPeer(
    private val owner: SocketOwner,
    socket: SSLSocket,
    spki: ByteArray,
    private val clientSpki: ByteArray,
    private val role: Role,
) : PeerConnection {
    override lateinit var welcome: Welcome
    override val peerSpki: ByteArray get() = spkiBytes.copyOf()
    override val localSpki: ByteArray get() = clientSpki.copyOf()
    private val spkiBytes = spki.copyOf()
    private val input = BufferedInputStream(socket.inputStream, 64 * 1024)
    private val output = socket.outputStream
    private val readLock = Mutex()
    private val writeLock = Mutex()

    override suspend fun read(): Frame = readLock.withLock {
        try {
            var frame = owner.blocking { Frames.read(input) }
            while (frame == Frame.Unknown) frame = owner.blocking { Frames.read(input) }
            when (frame) {
                is Frame.JsonFrame -> frame
                is Frame.Data -> if (role == Role.File) frame else throw BadRequest()
                is Frame.Snapshot, is Frame.Output -> if (role == Role.Term) frame else throw BadRequest()
                else -> throw BadRequest()
            }
        } catch (_: BadRequest) {
            reject()
        } catch (error: IOException) {
            close()
            throw error
        }
    }

    override suspend fun writeNext(next: suspend () -> Frame?): Boolean {
        try {
            return withTimeoutOrNull(WRITE_TIMEOUT_MS) {
                writeLock.withLock {
                    val frame = next() ?: return@withLock false
                    owner.blocking { Frames.write(output, frame) }
                    true
                }
            } ?: throw SocketTimeoutException("Linkable socket write timed out")
        } catch (error: IOException) {
            close()
            throw error
        }
    }

    suspend fun reject(): Nothing {
        try {
            withTimeoutOrNull(500) { send(WireError("bad_request", "Invalid request")) }
        } catch (_: IOException) {
            // The peer may already have closed its side.
        } finally {
            close()
        }
        throw BadRequest()
    }

    override fun close() = owner.close()

    private companion object {
        const val WRITE_TIMEOUT_MS = 20_000L
    }
}
