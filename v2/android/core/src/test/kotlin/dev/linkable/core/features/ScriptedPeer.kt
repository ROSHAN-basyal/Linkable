package dev.linkable.core.features

import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Welcome
import dev.linkable.core.transport.PeerConnection
import java.io.EOFException
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock

/** The other end of a connection, played by a test. [capacity] is how many frames it takes without reading them. */
internal class ScriptedPeer(
    private val beforeWrite: (Frame) -> Unit = {},
    capacity: Int = Channel.UNLIMITED,
) : PeerConnection {
    override val welcome = Welcome(2, "test peer", "2.0.0")
    override val peerSpki = ByteArray(0)
    val incoming = Channel<Frame>(Channel.UNLIMITED)
    val outgoing = Channel<Frame>(capacity)
    private val turn = Mutex()
    var closed = false
        private set

    suspend fun message(message: Message) = incoming.send(Frame.JsonFrame(message))

    override suspend fun read(): Frame {
        val result = incoming.receiveCatching()
        return result.getOrNull() ?: throw (result.exceptionOrNull() ?: EOFException())
    }

    override suspend fun writeNext(next: suspend () -> Frame?): Boolean = turn.withLock {
        if (closed) throw EOFException()
        val frame = next() ?: return@withLock false
        beforeWrite(frame)
        outgoing.send(frame)
        true
    }

    fun disconnect() = incoming.close(EOFException())

    override fun close() {
        closed = true
        disconnect()
    }
}
