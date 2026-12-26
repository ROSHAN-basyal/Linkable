package dev.linkable.core.session

import dev.linkable.core.protocol.Ping
import dev.linkable.core.protocol.Pong
import dev.linkable.core.transport.PeerConnection
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.isActive
import kotlinx.coroutines.withTimeoutOrNull
import java.net.SocketTimeoutException
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/**
 * Finds out that the PC is gone (docs/PROTOCOL.md 3.1). It never wakes a sleeping phone: the timers stand still during
 * sleep, and [run] compares with a clock that does not, so an overdue ping goes out as soon as the phone is awake.
 */
internal class ControlHeartbeat(
    private val peer: PeerConnection,
    private val isVisible: () -> Boolean,
    private val monotonicMillis: () -> Long,
) {
    private class Pending(val n: Long, val received: CompletableDeferred<Unit>)

    private val current = AtomicReference<Pending?>()
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private val asked = AtomicBoolean()

    fun receive(pong: Pong) {
        val pending = current.get()?.takeIf { it.n == pong.n } ?: return
        pending.received.complete(Unit)
    }

    /** Ask now whether the PC is there, for example after a network change or an important message. */
    fun check() {
        asked.set(true)
        wake.trySend(Unit)
    }

    /** The app was opened or left, which changes how often to ping. */
    fun reschedule() {
        wake.trySend(Unit)
    }

    suspend fun run() {
        var lastPing = monotonicMillis()
        var sequence = 0L
        while (currentCoroutineContext().isActive) {
            val wait = (if (isVisible()) VISIBLE_INTERVAL else HIDDEN_INTERVAL) - (monotonicMillis() - lastPing)
            if (!asked.getAndSet(false) && wait > 0) {
                // Either the time is up or something changed; both are decided at the top of the loop.
                withTimeoutOrNull(wait) { wake.receive() }
                continue
            }
            lastPing = monotonicMillis()
            val ping = Pending(++sequence, CompletableDeferred())
            current.set(ping)
            val answered = withTimeoutOrNull(ANSWER_LIMIT) {
                peer.send(Ping(ping.n))
                ping.received.await()
                true
            }
            current.set(null)
            if (answered == null) throw SocketTimeoutException("Linkable heartbeat timed out")
        }
    }

    private companion object {
        const val VISIBLE_INTERVAL = 15_000L
        const val HIDDEN_INTERVAL = 60_000L
        const val ANSWER_LIMIT = 10_000L
    }
}
