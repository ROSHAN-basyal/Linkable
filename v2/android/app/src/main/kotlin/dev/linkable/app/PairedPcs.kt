package dev.linkable.app

import dev.linkable.core.api.PairedPc
import dev.linkable.core.pairing.PairResult
import dev.linkable.core.pairing.deviceId
import dev.linkable.core.transport.Endpoint
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext

/** The PCs this phone trusts and the one it uses. A change counts only once it is on disk. */
internal class PairedPcs(scope: CoroutineScope, private val store: PcStore) {
    private val current = MutableStateFlow<SavedPcs?>(null)

    /** Null until it has been read. */
    val state: StateFlow<SavedPcs?> = current.asStateFlow()
    private val writing = Mutex()

    init {
        scope.launch { current.value = withContext(Dispatchers.IO) { store.read() } }
    }

    suspend fun loaded(): SavedPcs = current.filterNotNull().first()

    fun selected(): SavedPc? = current.value?.current()

    suspend fun select(pcId: String): Boolean = change { list ->
        list.copy(selected = pcId).takeIf { list.pcs.any { it.info.id == pcId } }
    }

    /** Pairing the same PC again replaces its entry. Null if there is no room. */
    suspend fun add(result: PairResult, endpoint: Endpoint): SavedPc? {
        val id = deviceId(result.spki)
        val pc = SavedPc(PairedPc(id, result.name, null), result.spki, endpoint)
        val saved = change { list ->
            val others = list.pcs.filterNot { it.info.id == id }
            SavedPcs(others + pc, id).takeIf { others.size < PcStore.LIMIT }
        }
        return pc.takeIf { saved }
    }

    /** Keeps the name and the address up to date with each connection. */
    suspend fun met(pcId: String, name: String, endpoint: Endpoint, at: Long): Boolean = change { list ->
        list.copy(pcs = list.pcs.map {
            if (it.info.id == pcId) SavedPc(it.info.copy(name = name.ifBlank { it.info.name }, lastConnected = at), it.pin, endpoint, it.pairing) else it
        })
    }

    suspend fun remove(pcId: String): SavedPc? {
        var removed: SavedPc? = null
        val saved = change { list ->
            removed = list.pcs.firstOrNull { it.info.id == pcId } ?: return@change null
            val left = list.pcs - setOfNotNull(removed)
            SavedPcs(left, if (list.selected == pcId) left.firstOrNull()?.info?.id else list.selected)
        }
        return removed.takeIf { saved }
    }

    private suspend fun change(update: (SavedPcs) -> SavedPcs?): Boolean = writing.withLock {
        val next = update(loaded()) ?: return false
        if (!withContext(Dispatchers.IO) { store.write(next) }) return false
        current.value = next
        true
    }
}
