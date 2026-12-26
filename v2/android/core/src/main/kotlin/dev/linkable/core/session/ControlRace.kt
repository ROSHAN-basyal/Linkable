package dev.linkable.core.session

import dev.linkable.core.api.OfflineReason
import dev.linkable.core.protocol.Role
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.NoLanRoute
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerConnector
import dev.linkable.core.transport.PeerError
import dev.linkable.core.transport.PendingPeer
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import java.io.IOException

internal class ControlFailure(val reason: OfflineReason) : IOException("No Linkable control connection")

data class DiscoveredPeer(val endpoint: Endpoint, val idHint: String?) {
    fun mayBe(deviceId: String): Boolean = idHint == null || idHint == deviceId.take(16)
}

/** The PC to stay connected to. Two targets are the same only if they are the same object: pairing again starts over. */
class ControlTarget(val id: String, pin: ByteArray, val lastEndpoint: Endpoint?) {
    private val spki = pin.copyOf()
    val pin: ByteArray get() = spki.copyOf()
}

internal data class ConnectedPeer(val endpoint: Endpoint, val peer: PeerConnection)

internal suspend fun raceControl(
    connector: PeerConnector,
    target: ControlTarget,
    lastEndpoint: Endpoint?,
    discoveries: StateFlow<List<DiscoveredPeer>>,
): ConnectedPeer {
    var owned: ConnectedPeer? = null
    try {
        return coroutineScope {
            val attempts = Channel<Attempt>(32, onUndeliveredElement = { attempt ->
                if (attempt is Attempt.Ready) attempt.pending.close()
            })
            val seen = mutableSetOf<Endpoint>()
            val producers = launch(start = CoroutineStart.UNDISPATCHED) {
                fun attempt(endpoint: Endpoint) {
                    if (seen.size >= 8 || !seen.add(endpoint)) return
                    attempts.trySend(Attempt.Started)
                    launch {
                        try {
                            val pending = connector.prepare(endpoint, Role.Control, target.pin)
                            if (attempts.trySend(Attempt.Ready(endpoint, pending)).isFailure) pending.close()
                        } catch (error: IOException) {
                            attempts.trySend(Attempt.Failed(error.offlineReason()))
                        }
                    }
                }
                lastEndpoint?.let(::attempt)
                discoveries.collect { found ->
                    // A PC that announces another id cannot be the one with this pin.
                    found.asSequence().filter { it.mayBe(target.id) }
                        .sortedBy { if (it.idHint == null) 1 else 0 }
                        .forEach { attempt(it.endpoint) }
                }
            }
            val window = launch {
                delay(750)
                attempts.send(Attempt.WindowClosed)
            }
            try {
                var outstanding = 0
                var browsing = true
                var best = OfflineReason.PcNotFound
                while (outstanding > 0 || browsing) {
                    when (val attempt = attempts.receive()) {
                        Attempt.Started -> outstanding++
                        Attempt.WindowClosed -> browsing = false
                        is Attempt.Failed -> {
                            outstanding--
                            best = prefer(best, attempt.reason)
                        }
                        is Attempt.Ready -> {
                            outstanding--
                            try {
                                // A second hello would evict the current PC control session, even if its TLS won.
                                val winner = ConnectedPeer(attempt.endpoint, attempt.pending.hello())
                                owned = winner
                                return@coroutineScope winner
                            } catch (error: IOException) {
                                attempt.pending.close()
                                best = prefer(best, error.offlineReason())
                            } catch (error: Throwable) {
                                attempt.pending.close()
                                throw error
                            }
                        }
                    }
                }
                throw ControlFailure(best)
            } finally {
                producers.cancel()
                window.cancel()
                attempts.cancel()
            }
        }
    } catch (error: Throwable) {
        owned?.peer?.close()
        throw error
    }
}

private sealed interface Attempt {
    data object Started : Attempt
    data object WindowClosed : Attempt
    data class Ready(val endpoint: Endpoint, val pending: PendingPeer) : Attempt
    data class Failed(val reason: OfflineReason) : Attempt
}

internal fun IOException.offlineReason(): OfflineReason = when (this) {
    is NoLanRoute -> OfflineReason.NoWifi
    is PeerError -> when (code) {
        "not_paired" -> OfflineReason.NotTrusted
        "version" -> OfflineReason.WrongVersion
        else -> OfflineReason.Failed
    }
    is ControlFailure -> reason
    else -> OfflineReason.PcNotFound
}

private fun prefer(previous: OfflineReason, candidate: OfflineReason): OfflineReason {
    val priority = listOf(
        OfflineReason.PcNotFound, OfflineReason.NoWifi, OfflineReason.Failed,
        OfflineReason.WrongVersion, OfflineReason.NotTrusted,
    )
    return if (priority.indexOf(candidate) > priority.indexOf(previous)) candidate else previous
}
