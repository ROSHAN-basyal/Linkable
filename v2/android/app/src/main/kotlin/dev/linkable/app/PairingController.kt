package dev.linkable.app

import dev.linkable.app.lan.NsdDiscovery
import dev.linkable.core.api.FoundPc
import dev.linkable.core.api.PairingError
import dev.linkable.core.api.PairingState
import dev.linkable.core.pairing.PairClient
import dev.linkable.core.pairing.PairFailure
import dev.linkable.core.pairing.PairResult
import dev.linkable.core.transport.Endpoint
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.launch

internal class PairingController(
    private val scope: CoroutineScope,
    private val discovery: StateFlow<List<NsdDiscovery.Hit>>,
    private val client: suspend () -> PairClient?,
    private val save: suspend (PairResult, Endpoint) -> Boolean,
) {
    private val current = MutableStateFlow<PairingState>(PairingState.Idle)
    val state = current.asStateFlow()
    private var attempt: Job? = null
    private var settling: Job? = null
    private var approval: CompletableDeferred<Boolean>? = null
    private var generation = 0L

    init {
        scope.launch {
            discovery.collect { if (current.value is PairingState.Searching) current.value = searching() }
        }
    }

    fun start() {
        cancel()
        current.value = searching()
    }

    fun stop() {
        if (current.value is PairingState.Searching) current.value = PairingState.Idle
    }

    fun pair(endpoint: Endpoint?, name: String) {
        cancel()
        if (endpoint == null) {
            current.value = PairingState.Failed(PairingError.Unreachable)
            return
        }
        val epoch = generation
        val previous = settling
        current.value = PairingState.Working(name)
        attempt = scope.launch {
            try {
                previous?.join()
                val pairing = client() ?: throw PairFailure(PairingError.Failed)
                val result = pairing.pair(endpoint) { verifiedName, code ->
                    current.value = PairingState.Compare(verifiedName, code, confirmed = false)
                    val decision = CompletableDeferred<Boolean>()
                    approval = decision
                    try {
                        decision.await()
                    } finally {
                        if (approval === decision) approval = null
                    }
                }
                if (epoch == generation && save(result, endpoint)) {
                    if (epoch == generation) current.value = PairingState.Done(result.name)
                } else if (epoch == generation) {
                    current.value = PairingState.Failed(PairingError.Failed)
                }
            } catch (error: CancellationException) {
                throw error
            } catch (error: PairFailure) {
                if (epoch == generation) current.value = PairingState.Failed(error.reason)
            } catch (_: Exception) {
                if (epoch == generation) current.value = PairingState.Failed(PairingError.Failed)
            }
        }
    }

    fun confirm() {
        val compare = current.value as? PairingState.Compare ?: return
        val decision = approval ?: return
        current.value = compare.copy(confirmed = true)
        decision.complete(true)
    }

    fun cancel() {
        val pending = attempt
        val decision = approval
        generation++
        approval = null
        attempt = null
        current.value = PairingState.Idle
        if (pending != null) {
            settling = pending
            // Let the live comparison send a decline before returning to discovery.
            if (decision?.complete(false) != true) pending.cancel()
        }
    }

    private fun searching(): PairingState.Searching {
        val found = discovery.value.map { it.found }.groupBy { it.idHint ?: it.address to it.port }
            .values.map { candidates -> candidates.firstOrNull(FoundPc::ready) ?: candidates.first() }
        return PairingState.Searching(found.sortedWith(compareByDescending<FoundPc> { it.ready }.thenBy { it.name }))
    }
}
