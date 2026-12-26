package dev.linkable.core.session

import dev.linkable.core.api.Allowed
import dev.linkable.core.api.Connection
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.protocol.AgentNotice
import dev.linkable.core.protocol.AgentQuestion
import dev.linkable.core.protocol.AgentQuestionClear
import dev.linkable.core.protocol.Bye
import dev.linkable.core.protocol.FileCancel
import dev.linkable.core.protocol.FileOffer
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.IconsHave
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.NotifAck
import dev.linkable.core.protocol.NotifPost
import dev.linkable.core.protocol.NotifReply
import dev.linkable.core.protocol.Perms
import dev.linkable.core.protocol.Ping
import dev.linkable.core.protocol.Pong
import dev.linkable.core.protocol.TermAlert
import dev.linkable.core.protocol.TermAlertClear
import dev.linkable.core.protocol.Terms
import dev.linkable.core.protocol.Unpair
import dev.linkable.core.protocol.WireError
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.PeerError
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.io.IOException
import java.util.concurrent.atomic.AtomicReference

fun interface ControlSender {
    /** Asks [next] for the message when it is its turn on the connection, see [PeerConnection.writeNext]. */
    suspend fun sendNext(next: suspend () -> Message?): Sending

    suspend fun send(message: Message): Boolean = sendNext { message } == Sending.Sent
}

enum class Sending { Sent, NothingToSend, ConnectionLost }

/** What the rest of the app hears about the control connection. Calls come one at a time and in order. */
interface ControlListener {
    suspend fun connected(pcId: String, pcName: String, endpoint: Endpoint, sender: ControlSender)
    suspend fun received(pcId: String, message: Message)
    suspend fun disconnected(pcId: String)
}

/**
 * Keeps exactly one control connection to the selected PC (docs/PROTOCOL.md 3).
 *
 * Without a connection it tries quickly for a few seconds and then every 30 s. Anything that makes success likely, such
 * as a new network, the opened app or the PC showing up on the network, starts the quick phase again. It holds no wake
 * lock: while the phone sleeps its timers stand still.
 */
class ControlSession(
    scope: CoroutineScope,
    private val connector: PeerConnector,
    private val networkAvailable: () -> Boolean,
    private val discovered: StateFlow<List<DiscoveredPeer>>,
    private val listener: ControlListener,
    private val wallMillis: () -> Long = System::currentTimeMillis,
    private val monotonicMillis: () -> Long = { System.nanoTime() / 1_000_000 },
    private val backoff: Backoff = Backoff(),
) {
    private class Live(val id: String, val peer: PeerConnection, val heartbeat: ControlHeartbeat)

    private val selected = MutableStateFlow<ControlTarget?>(null)
    private val status = MutableStateFlow<Connection>(Connection.NoPc)
    val state: StateFlow<Connection> = status.asStateFlow()

    private val visible = MutableStateFlow(false)
    private val wake = Channel<Unit>(Channel.CONFLATED)
    private val active = AtomicReference<Live?>()

    init {
        scope.launch {
            selected.collectLatest { target ->
                if (target == null) status.value = Connection.NoPc else stayConnected(target)
            }
        }
        scope.launch { watchDiscovery() }
    }

    fun select(target: ControlTarget?) {
        selected.value = target
    }

    fun setVisible(isVisible: Boolean) {
        if (visible.value == isVisible) return
        visible.value = isVisible
        val live = active.get()
        if (live != null) live.heartbeat.reschedule() else if (isVisible) wake.trySend(Unit)
    }

    /**
     * Something suggests that the PC can be reached now, or that the present connection is dead: try at once, or make
     * the PC prove that it is there. A healthy connection is never dropped for this.
     */
    fun retryNow() {
        val live = active.get()
        if (live != null) live.heartbeat.check() else wake.trySend(Unit)
    }

    suspend fun sendTo(pcId: String, message: Message): Boolean =
        active.get()?.takeIf { it.id == pcId }?.let { sendOn(it) { message } } == Sending.Sent

    /** Stops using this PC, whether it is there or not. Returns false if it could not be told. */
    suspend fun unpair(pcId: String): Boolean {
        val told = withTimeoutOrNull(500) { sendTo(pcId, Unpair) } == true
        selected.update { if (it?.id == pcId) null else it }
        return told
    }

    private suspend fun sendOn(live: Live, next: suspend () -> Message?): Sending {
        if (active.get() !== live) return Sending.ConnectionLost
        var message: Message? = null
        return try {
            val written = live.peer.writeNext { next()?.also { message = it }?.let(Frame::JsonFrame) }
            // The user waits for this one on the PC. If the link is dead, find out now and not at the next ping.
            if (message is NotifPost) live.heartbeat.check()
            if (written) Sending.Sent else Sending.NothingToSend
        } catch (_: IOException) {
            live.peer.close()
            Sending.ConnectionLost
        }
    }

    private suspend fun watchDiscovery() {
        val lastWake = HashMap<Endpoint, Long>()
        discovered.collect { found ->
            val id = selected.value?.id
            if (id == null || active.get() != null) return@collect
            val now = monotonicMillis()
            lastWake.values.removeAll { now - it >= SAME_HIT_PAUSE }
            // A PC that announces itself but refuses connections must not keep us in the quick phase for ever.
            val news = found.filter { it.mayBe(id) && it.endpoint !in lastWake }
            if (news.isEmpty()) return@collect
            news.forEach { lastWake[it.endpoint] = now }
            wake.trySend(Unit)
        }
    }

    private suspend fun stayConnected(target: ControlTarget) {
        var lastEndpoint = target.lastEndpoint
        backoff.reset()
        // A wake-up that was meant for the PC before this one.
        wake.tryReceive().getOrNull()
        while (currentCoroutineContext().isActive) {
            if (!networkAvailable()) {
                status.value = Connection.Offline(OfflineReason.NoWifi, null)
                wake.receive()
                backoff.reset()
                continue
            }
            if (backoff.failures < QUICK_TRIES) status.value = Connection.Connecting
            var connectedAt: Long? = null
            val reason = try {
                val won = raceControl(connector, target, lastEndpoint, discovered)
                lastEndpoint = won.endpoint
                connectedAt = monotonicMillis()
                converse(target.id, won)
                OfflineReason.Failed
            } catch (error: IOException) {
                val cause = error.offlineReason()
                if (connectedAt != null && cause == OfflineReason.PcNotFound) OfflineReason.Failed else cause
            }
            // A PC that accepts and hangs up at once counts as a failure, or this would become a tight loop.
            val worked = connectedAt?.let { monotonicMillis() - it >= STABLE } == true
            if (worked) backoff.reset()
            if (worked && reason !in HOPELESS) {
                // Try again at once and without a timer: on a sleeping phone the packet that ended the connection keeps
                // the processor awake just long enough for this, but not for a delay.
                status.value = Connection.Connecting
            } else {
                pause(reason)
            }
        }
    }

    private suspend fun pause(reason: OfflineReason) {
        val wait = if (reason in HOPELESS) HOPELESS_PAUSE else backoff.next()
        if (reason in HOPELESS || backoff.failures >= QUICK_TRIES) {
            status.value = Connection.Offline(if (networkAvailable()) reason else OfflineReason.NoWifi, wallMillis() + wait)
        }
        if (withTimeoutOrNull(wait) { wake.receive() } != null) backoff.reset()
    }

    /** Returns when the PC says goodbye; throws when the connection breaks. */
    private suspend fun converse(id: String, connection: ConnectedPeer) {
        val live = Live(id, connection.peer, ControlHeartbeat(connection.peer, { visible.value }, monotonicMillis))
        try {
            active.set(live)
            listener.connected(id, connection.peer.welcome.name, connection.endpoint) { sendOn(live, it) }
            exchange(live)
        } finally {
            active.compareAndSet(live, null)
            live.peer.close()
            withContext(NonCancellable) { listener.disconnected(id) }
        }
    }

    private suspend fun exchange(live: Live) = coroutineScope {
        val since = wallMillis()
        // The reader answers pings even while the listener is busy with an earlier message. When the listener falls far
        // behind, TCP slows the PC down.
        val incoming = Channel<Message>(256)
        val ticker = launch { live.heartbeat.run() }
        val reader = launch {
            try {
                read(live, incoming)
            } finally {
                incoming.close()
            }
        }
        try {
            for (message in incoming) {
                if (message is Perms) {
                    // Only now is it known what this phone may do, so "connected" starts here.
                    val allowed = Allowed(message.notifications, message.files, message.terminals)
                    status.value = Connection.Connected(since, allowed)
                }
                listener.received(live.id, message)
            }
        } finally {
            reader.cancel()
            ticker.cancel()
            incoming.cancel()
        }
    }

    private suspend fun read(live: Live, incoming: Channel<Message>) {
        while (currentCoroutineContext().isActive) {
            val message = (live.peer.read() as? Frame.JsonFrame)?.message
            // If this packet woke the phone, use the moment for a ping that is overdue.
            live.heartbeat.reschedule()
            when (message) {
                Bye -> return
                is Ping -> live.peer.send(Pong(message.n))
                is Pong -> live.heartbeat.receive(message)
                is Perms, is IconsHave, is Terms, is NotifAck, is NotifReply,
                is TermAlert, is TermAlertClear, is FileOffer, is FileCancel,
                is AgentNotice, is AgentQuestion, is AgentQuestionClear -> incoming.send(message)
                Unpair -> {
                    incoming.send(message)
                    return
                }
                is WireError -> throw PeerError(message.code)
                else -> {
                    withTimeoutOrNull(500) { live.peer.send(WireError("bad_request", "Invalid request")) }
                    throw ControlFailure(OfflineReason.Failed)
                }
            }
        }
    }

    private companion object {
        /** While the first tries run the user sees "Connecting…", after that the reason. */
        const val QUICK_TRIES = 2
        const val STABLE = 10_000L
        const val HOPELESS_PAUSE = 600_000L
        /** Trying again helps only after the user has done something about it. */
        val HOPELESS = setOf(OfflineReason.NotTrusted, OfflineReason.WrongVersion)
        const val SAME_HIT_PAUSE = 60_000L
    }
}
