package dev.linkable.core.terminal

import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.api.TerminalLink
import dev.linkable.core.api.TerminalStatus
import dev.linkable.core.api.TerminalStatus.Phase
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.protocol.Attach
import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Exit
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Meta
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.Size
import dev.linkable.core.protocol.WireError
import dev.linkable.core.session.Backoff
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerError
import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.receiveAsFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/** One terminal page: attaches, re-attaches by itself, and reports when it is visible. */
internal class TerminalViewer(
    private val scope: CoroutineScope,
    private val route: StateFlow<FeatureRoute?>,
    private var pcId: String?,
    private val terminalId: String,
    private val monotonicMillis: () -> Long = { System.nanoTime() / 1_000_000 },
) : TerminalLink {
    private val lock = Any()
    private val display = MutableStateFlow(TerminalStatus(Phase.Connecting, 80, 24, null))

    // Small on purpose: when the emulator cannot keep up, the PC should skip ahead instead of filling our memory.
    private val events = Channel<ScreenEvent>(4)

    private var active = false
    private var finished = false
    private var wasLive = false
    private var session: Session? = null
    private var visibilityJob: Job? = null

    override val status: StateFlow<TerminalStatus> = display.asStateFlow()
    override val screen: Flow<ScreenEvent> = events.receiveAsFlow()

    private val runner = scope.launch {
        try {
            route.map { it?.let { route -> Target(route.pcId, route.terminals, route.open) } }
                .distinctUntilChanged().collectLatest { target -> follow(target) }
        } finally {
            events.close()
        }
    }

    override fun send(bytes: ByteArray): Boolean {
        if (bytes.isEmpty()) return true
        synchronized(lock) {
            val current = liveSession() ?: return false
            return current.queue.input(bytes)
        }
    }

    override fun setActive(active: Boolean) {
        synchronized(lock) {
            if (this.active == active || finished) return
            this.active = active
            visibilityJob?.cancel()
            val current = liveSession() ?: return
            if (active) {
                scheduleVisibility(current)
            } else if (current.viewing) {
                current.viewing = false
                current.queue.view(active = false)
            }
        }
    }

    override fun close() {
        synchronized(lock) { end(null) }
        runner.cancel()
        events.cancel()
    }

    private fun liveSession(): Session? = session.takeIf { display.value.phase == Phase.Live }

    private fun scheduleVisibility(current: Session) {
        visibilityJob?.cancel()
        visibilityJob = scope.launch {
            delay(VISIBILITY_DELAY)
            synchronized(lock) {
                if (liveSession() !== current || !active) return@launch
                current.viewing = true
                current.queue.view(active = true)
            }
        }
    }

    private suspend fun follow(target: Target?) {
        synchronized(lock) {
            if (finished) return
            if (pcId == null && target != null) pcId = target.id
            val allowed = target == null || target.id != pcId || target.allowed
            setPhase(if (!allowed) Phase.NotAllowed else if (wasLive) Phase.Reconnecting else Phase.Connecting)
            if (target == null || target.id != pcId || !target.allowed) return
        }
        val open = target?.open ?: return
        val backoff = Backoff()
        while (true) {
            awaitOnline(true)
            try {
                open(Role.Term).use { peer -> watch(peer) { backoff.reset() } }
                return
            } catch (error: PeerError) {
                synchronized(lock) {
                    if (error.code == "not_allowed") {
                        setPhase(Phase.NotAllowed)
                        return
                    }
                    if (error.code == "not_found") {
                        end(null)
                        events.close()
                        return
                    }
                }
            } catch (_: IOException) {
                // Attaching again brings a complete picture, so nothing is lost.
            }
            synchronized(lock) {
                if (finished) return
                setPhase(if (wasLive) Phase.Reconnecting else Phase.Connecting)
            }
            val back = withTimeoutOrNull(backoff.next()) {
                awaitOnline(false)
                awaitOnline(true)
            }
            if (back != null) backoff.reset()
        }
    }

    private suspend fun awaitOnline(online: Boolean) {
        route.first { (it?.online == true) == online }
    }

    /** Returns when the terminal has ended. */
    private suspend fun watch(peer: PeerConnection, onLive: () -> Unit) = coroutineScope {
        // The fields are required by the wire format. The PC supplies the actual grid.
        peer.send(Attach(term = terminalId, cols = 80, rows = 24))
        val current = Session(monotonicMillis())
        synchronized(lock) { session = current }
        val writer = launch { write(peer, current) }
        val guard = launch { dropWhenDead(current) }
        try {
            read(peer, current, onLive)
        } catch (error: BadRequest) {
            try {
                withTimeoutOrNull(500) { peer.send(WireError("bad_request", "Invalid terminal frame")) }
            } catch (_: IOException) {
                // The connection may be gone already.
            }
            throw error
        } finally {
            synchronized(lock) {
                session = null
                visibilityJob?.cancel()
                if (!finished) setPhase(Phase.Reconnecting)
            }
            guard.cancel()
            writer.cancel()
        }
    }

    /**
     * A terminal can be silent for hours, so silence alone says nothing. But when the control connection has lost the PC
     * and this one hears nothing either, it is dead: typing into it must be refused, not swallowed.
     */
    private suspend fun dropWhenDead(current: Session) {
        while (true) {
            awaitOnline(false)
            val lostAt = monotonicMillis()
            withTimeoutOrNull(SILENCE_LIMIT) { awaitOnline(true) }
            if (current.lastHeard <= lostAt) throw IOException("The terminal connection is dead")
        }
    }

    private suspend fun read(peer: PeerConnection, current: Session, onLive: () -> Unit) {
        val decoder = ScreenDecoder()
        while (true) {
            val frame = peer.read()
            current.lastHeard = monotonicMillis()
            when (frame) {
                is Frame.Snapshot -> decoder.snapshot(frame.bytes)?.let { picture ->
                    if (!showLive(picture.size, current)) return
                    onLive()
                    events.send(picture.event)
                }
                is Frame.Output -> events.send(decoder.output(frame.bytes))
                is Frame.JsonFrame -> when (val message = frame.message) {
                    is Size -> decoder.announce(message)
                    is Meta -> {
                        if (message.id != terminalId) throw BadRequest()
                        val age = message.pcTypedAgoMs
                        if (age != null && age < 0) throw BadRequest()
                        synchronized(lock) {
                            display.value = display.value.copy(pcInput = message.pcInput)
                        }
                    }
                    is Exit -> {
                        synchronized(lock) { end(message.code) }
                        events.close()
                        return
                    }
                    is WireError -> throw PeerError(message.code)
                    else -> throw BadRequest()
                }
                else -> throw BadRequest()
            }
        }
    }

    private fun showLive(size: Size, current: Session): Boolean = synchronized(lock) {
        if (finished) return false
        val first = display.value.phase != Phase.Live
        display.value = display.value.copy(phase = Phase.Live, columns = size.cols, rows = size.rows)
        wasLive = true
        if (first && active) scheduleVisibility(current)
        true
    }

    private suspend fun write(peer: PeerConnection, current: Session) {
        for (signal in current.queue.wake) {
            while (true) {
                val frame = synchronized(lock) { current.queue.next() } ?: break
                peer.write(frame)
            }
        }
    }

    private fun end(exitCode: Int?) {
        if (finished) return
        finished = true
        display.value = display.value.copy(phase = Phase.Ended, exitCode = exitCode)
        visibilityJob?.cancel()
    }

    private fun setPhase(phase: Phase) {
        display.value = display.value.copy(phase = phase)
    }

    private class Session(@Volatile var lastHeard: Long) {
        val queue = ViewerQueue()
        var viewing = false
    }

    private data class Target(val id: String, val allowed: Boolean, val open: suspend (Role) -> PeerConnection)

    companion object {
        private const val VISIBILITY_DELAY = 400L
        private const val SILENCE_LIMIT = 3_000L
    }
}
