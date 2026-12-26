package dev.linkable.core.transport

import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import java.io.Closeable
import java.io.IOException
import java.net.Socket
import java.net.SocketException
import javax.net.ssl.SSLSocket
import kotlin.coroutines.EmptyCoroutineContext

private val socketDispatcher = Dispatchers.IO.limitedParallelism(40, "Linkable sockets")

/** Closing the raw socket first interrupts a TLS read or write that is holding a provider lock. */
internal class SocketOwner : Closeable {
    private var raw: Socket? = null
    private var tls: SSLSocket? = null
    private var closed = false

    @Synchronized
    fun installRaw(socket: Socket) {
        if (closed) {
            closeQuietly(socket)
            throw SocketException("Linkable socket closed")
        }
        raw = socket
    }

    @Synchronized
    fun installTls(socket: SSLSocket) {
        if (closed) {
            closeQuietly(socket)
            throw SocketException("Linkable socket closed")
        }
        tls = socket
    }

    /** Callable from any thread, also Android's main thread. */
    override fun close() {
        val (socket, session) = synchronized(this) {
            if (closed) return
            closed = true
            raw to tls
        }
        closeQuietly(socket)
        // Android treats closing a TLS socket as network access and forbids it on the main thread.
        if (session != null) socketDispatcher.dispatch(EmptyCoroutineContext) { closeQuietly(session) }
    }

    /** Runs a blocking socket call. Cancelling it closes the socket, because nothing else can interrupt the call. */
    suspend fun <T> blocking(operation: () -> T): T = suspendCancellableCoroutine { result ->
        result.invokeOnCancellation { close() }
        socketDispatcher.dispatch(result.context) {
            if (result.isActive) result.resumeWith(runCatching(operation))
        }
    }

    private fun closeQuietly(socket: Socket?) {
        try {
            socket?.close()
        } catch (_: IOException) {
            // Another side of the same socket may already have stopped.
        } catch (_: RuntimeException) {
            // TLS providers report a session that is already gone in their own ways.
        }
    }
}
