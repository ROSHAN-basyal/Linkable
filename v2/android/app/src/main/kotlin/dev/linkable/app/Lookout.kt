package dev.linkable.app

import dev.linkable.app.lan.LanNetworks
import dev.linkable.app.lan.NsdDiscovery
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch

/**
 * Decides when to listen for announcements of PCs. Listening keeps the Wi-Fi chip awake for every multicast packet, so
 * in the background it happens in short and ever rarer periods. The last known address is tried all the time anyway.
 */
internal class Lookout(
    scope: CoroutineScope,
    private val discovery: NsdDiscovery,
    paths: Flow<LanNetworks.Paths>,
    need: Flow<Need>,
) {
    enum class Need { None, Rarely, Always }

    private data class Plan(val paths: LanNetworks.Paths, val need: Need, val round: Int)

    private val rounds = MutableStateFlow(0)

    init {
        scope.launch {
            combine(paths, need, rounds, ::Plan).distinctUntilChanged().collectLatest { plan ->
                try {
                    follow(plan)
                } finally {
                    discovery.stop()
                }
            }
        }
    }

    /** Something has happened after which the PC may be there: start again with the short pauses. */
    fun again() = rounds.update { it + 1 }

    private suspend fun follow(plan: Plan) {
        if (plan.need == Need.None || plan.paths.networks.isEmpty() && plan.paths.hotspots.isEmpty()) {
            // Addresses of another network lead nowhere, or to somebody else.
            if (plan.need != Need.None) discovery.forgetFound()
            return
        }
        if (plan.need == Need.Always) {
            discovery.start(plan.paths)
            awaitCancellation()
        }
        var pause = 0
        while (true) {
            discovery.start(plan.paths)
            delay(LISTEN)
            discovery.stop()
            delay(PAUSES[pause])
            pause = (pause + 1).coerceAtMost(PAUSES.lastIndex)
        }
    }

    private companion object {
        const val LISTEN = 10_000L
        val PAUSES = longArrayOf(20_000, 50_000, 110_000, 290_000, 590_000)
    }
}
