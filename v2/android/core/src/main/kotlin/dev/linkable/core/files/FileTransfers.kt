package dev.linkable.core.files

import dev.linkable.core.api.TransferDirection
import dev.linkable.core.api.TransferInfo
import dev.linkable.core.api.TransferState
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.WireError
import dev.linkable.core.protocol.safeFileName
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.PeerError
import java.io.IOException
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.CoroutineStart
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitCancellation
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.currentCoroutineContext
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.supervisorScope
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

/**
 * The list of transfers and the three lanes that work through it, each with its own connection.
 *
 * An interrupted transfer waits and resumes by itself. Only a [TransferProblem] ends it, and then the user can retry.
 */
class FileTransfers(
    private val scope: CoroutineScope,
    private val route: StateFlow<FeatureRoute?>,
    private val storage: DownloadStorage,
    /** Tells the PC over the control connection; false if that did not work. */
    private val sendCancel: suspend (pcId: String, id: String) -> Boolean,
    private val describe: (pcId: String, TransferProblem) -> String,
    private val now: () -> Long = System::currentTimeMillis,
    private val monotonicMillis: () -> Long = { System.nanoTime() / 1_000_000 },
    private val io: CoroutineDispatcher = Dispatchers.IO,
) {
    private val lock = Any()

    /** By the id the screens use. The id on the wire can change, see [retry]. */
    private val records = LinkedHashMap<String, Transfer>()
    private val changes = MutableStateFlow(0L)
    private val cancellations = MutableStateFlow<Set<WireId>>(emptySet())
    private val list = MutableStateFlow<List<TransferInfo>>(emptyList())
    private val exchange = FileExchange(io, storage)

    /** Newest first. */
    val state: StateFlow<List<TransferInfo>> = list.asStateFlow()

    init {
        scope.launch {
            route.map { route -> route?.takeIf { it.files }?.let { Destination(it.pcId, it.open) } }
                .distinctUntilChanged().collectLatest { destination ->
                    if (destination != null) coroutineScope {
                        val idle = IdleConnections(this)
                        try {
                            repeat(LANES) { launch { lane(destination, idle) } }
                            awaitCancellation()
                        } finally {
                            idle.close()
                        }
                    }
                }
        }
        scope.launch {
            route.map { it?.pcId?.takeIf { _ -> it.online } }.distinctUntilChanged().collect { pcId ->
                if (pcId != null) synchronized(lock) { hurry(pcId) }
            }
        }
        scope.launch {
            val reachable = route.map { it?.pcId?.takeIf { _ -> it.online && it.files } }.distinctUntilChanged()
            combine(reachable, cancellations) { pcId, ids -> ids.filter { it.pcId == pcId } }.collect { pending ->
                for (id in pending) if (sendCancel(id.pcId, id.id)) cancellations.update { it - id }
            }
        }
    }

    /** Returns the id of the transfer, or null when the list is full. */
    fun enqueue(pcId: String, source: UploadSource): String? = synchronized(lock) {
        if (!makeRoom()) {
            release(source)
            return null
        }
        val size = source.size?.takeIf { it >= 0 }
        val info = info(safeFileName(source.name), TransferDirection.ToPc, size)
        add(Transfer(info, WireId(pcId, UUID.randomUUID().toString()), source, null))
        return info.id
    }

    /** The PC repeats its offers after every reconnect until it knows how they ended. */
    fun offer(pcId: String, offer: IncomingOffer) {
        if (offer.size < 0 || !OFFER_ID.matches(offer.id)) return
        synchronized(lock) {
            val known = find(pcId, offer.id)
            if (known != null) offeredAgain(known)
            else if (makeRoom()) {
                val safe = offer.copy(name = safeFileName(offer.name))
                add(Transfer(info(safe.name, TransferDirection.ToPhone, safe.size), WireId(pcId, offer.id), null, safe))
            }
        }
    }

    private fun offeredAgain(record: Transfer) {
        when (record.info.state) {
            TransferState.Done -> record.awaitingReceipt = true
            TransferState.Cancelled -> cancellations.update { it + record.wire }
            // The PC missed our refusal, or a full disk has space again.
            TransferState.Failed -> if (record.problem !in setOf(TransferProblem.Damaged, TransferProblem.SizeChanged)) restart(record)
            TransferState.Waiting, TransferState.Active -> return
        }
        changed()
    }

    fun cancel(id: String) = synchronized(lock) {
        records[id]?.let { stop(it, tellPc = true) }
        changed()
    }

    fun remoteCancel(pcId: String, id: String) = synchronized(lock) {
        find(pcId, id)?.let { stop(it, tellPc = false) }
        changed()
    }

    /** The PC was unpaired: nothing of it may start again, not even after pairing again. */
    fun forget(pcId: String) = synchronized(lock) {
        val affected = records.values.filter { it.wire.pcId == pcId }
        val running = affected.mapNotNull { it.work?.finished }
        affected.forEach {
            it.awaitingReceipt = false
            stop(it, tellPc = false)
        }
        scope.launch(io) {
            running.forEach { it.await() }
            // Also what is left from before the app was last started.
            quietly { storage.discardAll(pcId) }
        }
        cancellations.update { ids -> ids.filterTo(LinkedHashSet()) { it.pcId != pcId } }
        changed()
    }

    fun retry(id: String) = synchronized(lock) {
        val record = records[id]?.takeIf { it.info.state == TransferState.Failed } ?: return@synchronized
        // The PC remembers a file that it has refused, so another try must be a new file to it.
        if (record.source != null && record.problem in setOf(TransferProblem.Damaged, TransferProblem.Refused, TransferProblem.SizeChanged)) {
            record.wire = WireId(record.wire.pcId, UUID.randomUUID().toString())
            record.info = record.info.copy(done = 0)
        }
        restart(record)
        changed()
    }

    fun clearFinished() = synchronized(lock) {
        records.values.filter { it.removable() }.forEach(::drop)
        changed()
    }

    fun openUri(id: String): String? = synchronized(lock) { records[id]?.published?.uri }

    // Bookkeeping, always under the lock

    private fun find(pcId: String, wireId: String): Transfer? {
        val wire = WireId(pcId, wireId)
        return records.values.firstOrNull { it.wire == wire }
    }

    private fun add(record: Transfer) {
        records[record.info.id] = record
        changed()
    }

    private fun restart(record: Transfer) {
        record.problem = null
        record.hashRetried = false
        record.attempts = 0
        record.readyAt = Long.MIN_VALUE
        record.info = record.info.copy(state = TransferState.Waiting, bytesPerSecond = null, error = null)
    }

    /** The PC is back: nobody should have to sit out a pause from before. */
    private fun hurry(pcId: String) {
        for (record in records.values) if (record.wire.pcId == pcId) {
            record.attempts = 0
            record.readyAt = Long.MIN_VALUE
        }
        changed()
    }

    private fun stop(record: Transfer, tellPc: Boolean) {
        if (record.committing || record.info.state in setOf(TransferState.Done, TransferState.Cancelled)) return
        record.info = record.info.copy(state = TransferState.Cancelled, bytesPerSecond = null, error = null)
        val work = record.work
        val source = record.source
        val wire = record.wire
        record.source = null
        work?.job?.cancel()
        if (tellPc && (record.offer != null || record.contacted)) cancellations.update { it + wire }
        scope.launch(io) {
            // The partial and the source may only go once nobody uses them any more.
            work?.finished?.await()
            if (record.offer != null) quietly { storage.discard(wire.pcId, wire.id) }
            if (source != null) quietly { source.release() }
        }
    }

    private fun makeRoom(): Boolean {
        if (records.size < MAX_RECORDS) return true
        drop(records.values.firstOrNull { it.removable() } ?: return false)
        return true
    }

    private fun Transfer.removable(): Boolean = work == null && !awaitingReceipt &&
        info.state in setOf(TransferState.Done, TransferState.Failed, TransferState.Cancelled)

    private fun drop(record: Transfer) {
        records.remove(record.info.id)
        record.source?.let(::release)
        record.source = null
    }

    private fun release(source: UploadSource) {
        scope.launch(io) { quietly { source.release() } }
    }

    private fun info(name: String, direction: TransferDirection, size: Long?) = TransferInfo(
        UUID.randomUUID().toString(), name, direction, size, 0, null, TransferState.Waiting, null, false, now(),
    )

    private fun publish() {
        list.value = records.values.map { it.info }.asReversed()
    }

    private fun changed() {
        publish()
        changes.value += 1
    }

    // Lanes

    private suspend fun lane(destination: Destination, idle: IdleConnections) {
        while (true) {
            if (route.value?.online != true) {
                // What is running may finish, but nothing new starts on a connection that is probably dead.
                idle.close()
                route.first { it?.online == true }
            }
            val version = changes.value
            val plan = synchronized(lock) { next(destination.pcId) }
            if (plan.transfer == null || plan.work == null) {
                if (plan.wait == Long.MAX_VALUE) changes.first { it != version }
                else withTimeoutOrNull(plan.wait) { changes.first { it != version } }
                continue
            }
            var peer = idle.take()
            val reused = peer != null
            try {
                val keep = attempt(plan.transfer, plan.work, reused) {
                    peer ?: destination.open(Role.File).also { peer = it }
                }
                if (keep) {
                    peer?.let(idle::put)
                    peer = null
                }
            } finally {
                peer?.close()
                giveBack(plan.transfer, plan.work)
            }
        }
    }

    private fun next(pcId: String): Plan {
        val tick = monotonicMillis()
        var wait = Long.MAX_VALUE
        for (record in records.values) {
            if (record.wire.pcId != pcId || record.work != null) continue
            if (record.info.state != TransferState.Waiting && !record.awaitingReceipt) continue
            if (record.readyAt > tick) {
                wait = minOf(wait, record.readyAt - tick)
                continue
            }
            val work = Work(tick, record.info.done)
            record.work = work
            record.contacted = true
            if (record.info.state == TransferState.Waiting) {
                record.info = record.info.copy(state = TransferState.Active, bytesPerSecond = null)
                publish()
            }
            return Plan(record, work, 0)
        }
        return Plan(null, null, wait)
    }

    /** Returns whether the connection can carry the next file. */
    private suspend fun attempt(
        record: Transfer,
        work: Work,
        reused: Boolean,
        connect: suspend () -> PeerConnection,
    ): Boolean = supervisorScope {
        val job = async(start = CoroutineStart.LAZY) { run(record, work, connect()) }
        synchronized(lock) {
            work.job = job
            if (record.info.state == TransferState.Cancelled) job.cancel()
        }
        try {
            val result = job.await()
            synchronized(lock) {
                when (result) {
                    is FileExchange.Result.Done -> finish(record, result)
                    is FileExchange.Result.Rejected -> rejected(record, result.problem)
                }
            }
            result.reusable
        } catch (_: CancellationException) {
            // Either this one transfer was cancelled or the whole lane.
            currentCoroutineContext().ensureActive()
            false
        } catch (error: IOException) {
            synchronized(lock) { failed(record, error, reused) }
            false
        } finally {
            withContext(NonCancellable) { job.join() }
        }
    }

    private suspend fun run(record: Transfer, work: Work, peer: PeerConnection): FileExchange.Result = withContext(io) {
        val (source, published) = synchronized(lock) { record.source to record.published }
        val offer = record.offer
        val progress = { bytes: Long -> synchronized(lock) { progress(record, work, bytes) } }
        try {
            when {
                offer != null -> exchange.download(peer, record.wire.pcId, offer, published, progress) { commit(record, it) }
                source != null -> exchange.upload(peer, record.wire.id, source, progress)
                else -> throw CancellationException("The transfer was cancelled")
            }
        } catch (error: BadRequest) {
            try {
                withTimeoutOrNull(500) { peer.send(WireError("bad_request", "Invalid file frame")) }
            } catch (_: IOException) {
                // The connection is given up anyway.
            }
            throw error
        }
    }

    private suspend fun commit(record: Transfer, publishFile: () -> PublishedDownload): PublishedDownload {
        synchronized(lock) {
            if (record.info.state == TransferState.Cancelled) throw CancellationException("The transfer was cancelled")
            record.committing = true
        }
        // From here on the file will be there, whatever happens to the connection.
        return withContext(NonCancellable + io) {
            try {
                val file = try {
                    publishFile()
                } catch (_: Exception) {
                    throw LocalProblem(TransferProblem.PhoneDisk)
                }
                synchronized(lock) {
                    record.published = file
                    record.awaitingReceipt = true
                    complete(record, file.name, record.offer?.size ?: record.info.done)
                }
                file
            } finally {
                synchronized(lock) { record.committing = false }
            }
        }
    }

    private fun giveBack(record: Transfer, work: Work) {
        synchronized(lock) {
            record.work = null
            if (record.info.state == TransferState.Active) {
                record.info = record.info.copy(state = TransferState.Waiting, bytesPerSecond = null)
            }
            changed()
        }
        work.finished.complete(Unit)
    }

    private fun progress(record: Transfer, work: Work, bytes: Long) {
        if (record.info.state != TransferState.Active) return
        val tick = monotonicMillis()
        val elapsed = tick - work.tick
        if (elapsed < PROGRESS_INTERVAL) return
        val current = (bytes - work.bytes).coerceAtLeast(0) * 1_000 / elapsed
        // Averaged over about two seconds, or the number would be unreadable.
        val speed = record.info.bytesPerSecond?.let { it + (current - it) * minOf(elapsed, 2_000) / 2_000 } ?: current
        work.tick = tick
        work.bytes = bytes
        record.info = record.info.copy(done = bytes, bytesPerSecond = speed)
        publish()
    }

    private fun finish(record: Transfer, result: FileExchange.Result.Done) {
        record.awaitingReceipt = false
        if (record.info.state != TransferState.Cancelled) complete(record, result.name ?: record.info.name, result.bytes)
    }

    private fun complete(record: Transfer, name: String, bytes: Long) {
        record.info = record.info.copy(
            name = name, done = bytes, state = TransferState.Done, bytesPerSecond = null, error = null,
            canOpen = record.published != null,
        )
        record.source?.let(::release)
        record.source = null
        publish()
    }

    private fun rejected(record: Transfer, problem: TransferProblem) {
        if (problem == TransferProblem.Damaged && !record.hashRetried && record.info.state == TransferState.Active) {
            record.hashRetried = true
            record.info = record.info.copy(state = TransferState.Waiting, done = 0, bytesPerSecond = null)
        } else fail(record, problem)
    }

    private fun failed(record: Transfer, error: IOException, reused: Boolean) {
        val problem = when (error) {
            is LocalProblem -> error.problem
            is BadRequest -> TransferProblem.BadAnswer
            is PeerError -> when (error.code) {
                // The PC may still be closing the attempt before this one.
                "busy", "internal" -> null
                "not_found" -> TransferProblem.NoLongerOffered
                "bad_request" -> TransferProblem.BadAnswer
                else -> TransferProblem.Refused
            }
            else -> null
        }
        if (problem != null) return fail(record, problem)
        // A connection that had been idle was simply closed in the meantime.
        if (reused && error !is PeerError) return
        record.readyAt = monotonicMillis() + PAUSES[record.attempts.coerceAtMost(PAUSES.lastIndex)]
        record.attempts++
    }

    private fun fail(record: Transfer, problem: TransferProblem) {
        record.awaitingReceipt = false
        if (record.info.state in setOf(TransferState.Cancelled, TransferState.Done)) return
        record.problem = problem
        record.info = record.info.copy(
            state = TransferState.Failed, bytesPerSecond = null, error = describe(record.wire.pcId, problem),
        )
    }

    private fun quietly(block: () -> Unit) {
        try {
            block()
        } catch (_: Exception) {
            // Cleaning up is best effort. Old partials are also removed by age.
        }
    }

    /** Open connections that nobody uses right now, so that many small files do not need a handshake each. */
    private class IdleConnections(private val scope: CoroutineScope) {
        private val peers = ArrayDeque<PeerConnection>()

        @Synchronized
        fun take(): PeerConnection? = peers.removeLastOrNull()

        @Synchronized
        fun put(peer: PeerConnection) {
            peers.addLast(peer)
            scope.launch {
                delay(IDLE_LIMIT)
                if (withdraw(peer)) peer.close()
            }
        }

        @Synchronized
        private fun withdraw(peer: PeerConnection): Boolean = peers.remove(peer)

        @Synchronized
        fun close() {
            peers.forEach(PeerConnection::close)
            peers.clear()
        }
    }

    private data class Destination(val pcId: String, val open: suspend (Role) -> PeerConnection)
    private data class WireId(val pcId: String, val id: String)
    private class Plan(val transfer: Transfer?, val work: Work?, val wait: Long)

    private class Work(var tick: Long, var bytes: Long) {
        var job: Job? = null
        val finished = CompletableDeferred<Unit>()
    }

    private class Transfer(var info: TransferInfo, var wire: WireId, var source: UploadSource?, val offer: IncomingOffer?) {
        var work: Work? = null
        var problem: TransferProblem? = null
        var attempts = 0
        var readyAt = Long.MIN_VALUE
        var hashRetried = false
        var contacted = false
        var published: PublishedDownload? = null

        /** The file is here, but the PC may not know. */
        var awaitingReceipt = false
        var committing = false
    }

    private companion object {
        const val LANES = 3
        const val MAX_RECORDS = 2_000
        const val PROGRESS_INTERVAL = 200L
        const val IDLE_LIMIT = 15_000L
        val PAUSES = longArrayOf(500, 1_000, 2_000, 5_000, 10_000, 30_000)
        val OFFER_ID = Regex("[A-Za-z0-9_-]{1,128}")
    }
}
