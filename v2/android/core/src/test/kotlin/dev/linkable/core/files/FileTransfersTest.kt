package dev.linkable.core.files

import dev.linkable.core.api.TransferInfo
import dev.linkable.core.api.TransferState
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.features.ScriptedPeer
import dev.linkable.core.protocol.FileBad
import dev.linkable.core.protocol.FileDone
import dev.linkable.core.protocol.FileEnd
import dev.linkable.core.protocol.FileGo
import dev.linkable.core.protocol.FileInfo
import dev.linkable.core.protocol.FilePull
import dev.linkable.core.protocol.FilePush
import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.WireError
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.EOFException
import java.io.OutputStream
import java.security.MessageDigest
import java.util.HexFormat
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class FileTransfersTest {
    private val bytes = byteArrayOf(10, 20, 30, 40, 50)
    private val offer = IncomingOffer("offered", "receive.bin", bytes.size.toLong(), "application/octet-stream", 0)

    // Phone to PC

    @Test fun anInterruptedUploadResumesAndTheConnectionIsReused() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        val content = ByteArray(700_003) { it.toByte() }
        val source = Source(content, null)
        assertNotNull(pc.transfers.enqueue("pc", source))
        val first = pc.connection()
        val push = first.take<FilePush>()
        assertNull(push.size)
        first.message(FileGo(0))
        assertArrayEquals(content, first.payload(content.size))
        assertEquals(sha256(content), first.take<FileEnd>().sha256)
        first.disconnect()

        val second = pc.connection()
        assertEquals(push, second.take<FilePush>())
        val offset = 256 * 1024
        second.message(FileGo(offset.toLong()))
        assertArrayEquals(content.copyOfRange(offset, content.size), second.payload(content.size - offset))
        assertEquals(sha256(content), second.take<FileEnd>().sha256)
        second.message(FileDone("final.bin"))
        runCurrent()
        assertEquals(TransferState.Done, pc.only().state)
        assertEquals("final.bin", pc.only().name)
        assertEquals(content.size.toLong(), pc.only().done)
        assertEquals(2, source.opens)
        assertTrue(source.released && first.closed && !second.closed)

        pc.transfers.enqueue("pc", Source(byteArrayOf(8)))
        second.accept(byteArrayOf(8))
        runCurrent()
        assertEquals(2, pc.opened)
        assertTrue(pc.list().all { it.state == TransferState.Done })
    }

    @Test fun busyIsRetriedWithGrowingPauses() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.enqueue("pc", Source(bytes))
        val times = mutableListOf<Long>()
        repeat(4) {
            val peer = pc.connection()
            peer.take<FilePush>()
            times += testScheduler.currentTime
            assertNotEquals(TransferState.Failed, pc.only().state)
            peer.message(WireError("busy", "Still closing"))
        }
        assertEquals(listOf(500L, 1_000L, 2_000L), times.zipWithNext { a, b -> b - a })
        pc.connection().accept(bytes)
        runCurrent()
        assertEquals(TransferState.Done, pc.only().state)
    }

    @Test fun aRefusalHalfWayStopsSending() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        val source = Source(ByteArray(20 * 1024 * 1024))
        pc.transfers.enqueue("pc", source)
        val peer = pc.connection(limit = 2)
        peer.take<FilePush>()
        peer.message(FileGo(0))
        runCurrent()
        peer.message(FileBad("disk"))
        runCurrent()
        assertEquals(TransferState.Failed, pc.only().state)
        assertEquals("PcDisk", pc.only().error)
        assertTrue(peer.closed)
        // The source stays available for "Try again".
        assertFalse(source.released)
    }

    @Test fun aFullPcCanRefuseBeforeReadingTheSource() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        val source = Source(bytes)
        val id = requireNotNull(pc.transfers.enqueue("pc", source))
        val peer = pc.connection()
        peer.take<FilePush>()
        peer.message(FileBad("disk"))
        runCurrent()
        assertEquals(TransferState.Failed, pc.only().state)
        assertEquals("PcDisk", pc.only().error)
        assertEquals(0, source.opens)
        assertFalse(source.released)
        pc.transfers.retry(id)
        peer.accept(bytes)
        runCurrent()
        assertEquals(TransferState.Done, pc.only().state)
        assertTrue(source.released)
    }

    @Test fun afterTwoDamagedUploadsTryAgainStartsANewFile() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        val id = pc.transfers.enqueue("pc", Source(bytes))
        val peer = pc.connection()
        val first = peer.take<FilePush>()
        peer.message(FileGo(0))
        peer.finish(FileBad("hash"))
        assertEquals(first, peer.take<FilePush>())
        peer.message(FileGo(0))
        peer.finish(FileBad("hash"))
        runCurrent()
        assertEquals("Damaged", pc.only().error)
        pc.transfers.retry(requireNotNull(id))
        val again = peer.take<FilePush>()
        assertNotEquals(first.id, again.id)
        peer.message(FileGo(0))
        peer.finish(FileDone(null))
        runCurrent()
        assertEquals(TransferState.Done, pc.only().state)
        assertEquals(id, pc.only().id)
    }

    @Test fun aSourceThatChangedIsNotSent() = runTest(timeout = 5.seconds) {
        for (announced in listOf(4L, 6L)) {
            val pc = Pc(this)
            pc.transfers.enqueue("pc", Source(bytes, announced))
            val peer = pc.connection()
            peer.take<FilePush>()
            peer.message(FileGo(0))
            runCurrent()
            assertEquals("SourceUnreadable", pc.only().error)
            assertTrue(peer.closed)
            assertTrue(generateSequence { peer.outgoing.tryReceive().getOrNull() }.none { it is Frame.JsonFrame && it.message is FileEnd })
        }
    }

    @Test fun answersThatMakeNoSenseFail() = runTest(timeout = 5.seconds) {
        for (answer in listOf(FileGo(6), FileGo(-1), FileDone("x"))) {
            val pc = Pc(this)
            pc.transfers.enqueue("pc", Source(bytes))
            val peer = pc.connection()
            peer.take<FilePush>()
            peer.message(answer)
            assertEquals("bad_request", peer.take<WireError>().code)
            runCurrent()
            assertEquals("BadAnswer", pc.only().error)
            assertTrue(peer.closed)
        }
    }

    // PC to phone

    @Test fun aDamagedDownloadRestartsOnceAndIsFinishedOnceDespiteALostReceipt() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val first = pc.connection()
        assertEquals(FilePull(offer.id, 0), first.take<FilePull>())
        first.message(info(0))
        first.data(0, 2)
        runCurrent()
        first.disconnect()

        val second = pc.connection { if (it is Frame.JsonFrame && it.message is FileDone) throw EOFException() }
        assertEquals(FilePull(offer.id, 2), second.take<FilePull>())
        second.message(info(2))
        second.data(2, 5)
        second.message(FileEnd("00".repeat(32)))
        assertEquals(FileBad("hash"), second.take<FileBad>())
        assertEquals(FilePull(offer.id, 0), second.take<FilePull>())
        second.message(info(0))
        second.data(0, 5)
        second.message(FileEnd(sha256(bytes)))

        val third = pc.connection()
        assertEquals(FilePull(offer.id, offer.size), third.take<FilePull>())
        third.message(info(offer.size))
        third.message(FileEnd(sha256(bytes)))
        assertEquals(FileDone(offer.name), third.take<FileDone>())
        assertEquals(1, pc.storage.publishes)
        assertArrayEquals(bytes, pc.storage.saved)
        assertEquals(TransferState.Done, pc.only().state)
        assertEquals("content://test/received", pc.transfers.openUri(pc.only().id))
    }

    @Test fun anInterruptionAfterAChecksumFailureResumesInsteadOfStartingAgain() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val first = pc.connection()
        first.take<FilePull>()
        first.message(info(0))
        first.data(0, 5)
        first.message(FileEnd("00".repeat(32)))
        first.take<FileBad>()
        assertEquals(FilePull(offer.id, 0), first.take<FilePull>())
        first.message(info(0))
        first.data(0, 3)
        runCurrent()
        first.disconnect()
        val second = pc.connection()
        assertEquals(FilePull(offer.id, 3), second.take<FilePull>())
        second.message(info(3))
        second.data(3, 5)
        second.message(FileEnd(sha256(bytes)))
        assertEquals(FileDone(offer.name), second.take<FileDone>())
        assertArrayEquals(bytes, pc.storage.saved)
    }

    @Test fun thePcMayInsistOnStartingAtZero() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.storage.partials["offered"] = ByteArrayOutputStream().apply { write(byteArrayOf(9, 9)) }
        pc.transfers.offer("pc", offer)
        val peer = pc.connection()
        assertEquals(FilePull(offer.id, 2), peer.take<FilePull>())
        peer.message(info(0))
        peer.data(0, 5)
        peer.message(FileEnd(sha256(bytes)))
        peer.take<FileDone>()
        assertArrayEquals(bytes, pc.storage.saved)
    }

    @Test fun anOversizedPartialIsThrownAway() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.storage.partials["offered"] = ByteArrayOutputStream().apply { write(ByteArray(6)) }
        pc.transfers.offer("pc", offer)
        assertEquals(FilePull(offer.id, 0), pc.connection().take<FilePull>())
    }

    @Test fun tooMuchOrTooLittleDataIsRefused() = runTest(timeout = 5.seconds) {
        for (sent in listOf(4, 6)) {
            val pc = Pc(this)
            pc.transfers.offer("pc", offer)
            val peer = pc.connection()
            peer.take<FilePull>()
            peer.message(info(0))
            peer.incoming.send(Frame.Data(ByteArray(sent)))
            peer.message(FileEnd(sha256(ByteArray(sent))))
            assertEquals(FileBad("size"), peer.take<FileBad>())
            runCurrent()
            assertEquals("SizeChanged", pc.only().error)
            assertEquals(0, pc.storage.publishes)
            assertTrue(pc.storage.partials.isEmpty())
        }
    }

    @Test fun aFullPhoneKeepsThePartAndTriesAgainWhenOfferedAgain() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.storage.free = 200L * 1024 * 1024 + 4
        pc.transfers.offer("pc", offer)
        assertEquals(FileBad("disk"), pc.connection().take<FileBad>())
        runCurrent()
        assertEquals("PhoneFull", pc.only().error)
        pc.storage.free += 1
        pc.transfers.offer("pc", offer)
        assertEquals(FilePull(offer.id, 0), pc.connection().take<FilePull>())
    }

    @Test fun anOfferThatIsGoneFails() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val peer = pc.connection()
        peer.take<FilePull>()
        peer.message(WireError("not_found", "Gone"))
        runCurrent()
        assertEquals("NoLongerOffered", pc.only().error)
    }

    @Test fun aRepeatedOfferOfAFinishedFileIsAcknowledgedAgain() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val peer = pc.connection()
        peer.deliver()
        runCurrent()
        pc.transfers.offer("pc", offer)
        assertEquals(FilePull(offer.id, offer.size), peer.take<FilePull>())
        peer.message(info(offer.size))
        peer.message(FileEnd(sha256(bytes)))
        assertEquals(FileDone(offer.name), peer.take<FileDone>())
        assertEquals(1, pc.storage.publishes)
        assertEquals(1, pc.list().size)
    }

    // Offline and online

    @Test fun nothingIsTriedOfflineAndEverythingAtOnceWhenBack() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.online(false)
        pc.transfers.enqueue("pc", Source(bytes))
        advanceTimeBy(600_000)
        assertEquals(0, pc.opened)
        pc.online(true)
        val before = testScheduler.currentTime
        // Failing often makes the pauses long, but being back online ends them.
        repeat(8) { pc.connection().disconnect() }
        advanceTimeBy(1_000)
        pc.online(false)
        runCurrent()
        val back = testScheduler.currentTime
        assertTrue(back - before > 30_000)
        pc.online(true)
        pc.connection().accept(bytes)
        assertEquals(back, testScheduler.currentTime)
    }

    @Test fun aRunningTransferSurvivesTheLossOfTheControlConnection() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val peer = pc.connection()
        peer.take<FilePull>()
        peer.message(info(0))
        peer.data(0, 2)
        runCurrent()
        pc.online(false)
        peer.data(2, 5)
        peer.message(FileEnd(sha256(bytes)))
        peer.take<FileDone>()
        runCurrent()
        assertEquals(TransferState.Done, pc.only().state)
        assertEquals(1, pc.opened)
    }

    @Test fun aSilentPcIsGivenUpAfterThirtySeconds() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        val peer = pc.connection()
        peer.take<FilePull>()
        peer.message(info(0))
        peer.data(0, 1)
        runCurrent()
        advanceTimeBy(29_999)
        assertFalse(peer.closed)
        advanceTimeBy(1_000)
        assertTrue(peer.closed)
        assertEquals(FilePull(offer.id, 1), pc.connection().take<FilePull>())
    }

    // Cancelling

    @Test fun cancellingFreesTheLaneDeletesThePartialAndTellsThePc() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        repeat(4) { pc.transfers.offer("pc", offer.copy(id = "offer-$it", name = "file-$it")) }
        val peers = List(3) { pc.connection() }
        val pulls = peers.map { it.take<FilePull>() }
        assertEquals(3, pc.opened)
        peers[0].message(info(0).copy(id = pulls[0].id))
        peers[0].data(0, 1)
        runCurrent()
        assertEquals(1, pc.storage.partials[pulls[0].id]?.size())
        val cancelled = pc.list().first { it.name == pulls[0].id.replace("offer", "file") }
        pc.transfers.cancel(cancelled.id)
        assertEquals(FilePull("offer-3", 0), pc.connection().take<FilePull>())
        runCurrent()
        assertTrue(peers[0].closed)
        assertEquals(listOf(pulls[0].id), pc.cancelled)
        assertFalse(pulls[0].id in pc.storage.partials)
        assertEquals(TransferState.Cancelled, pc.list().first { it.id == cancelled.id }.state)
    }

    @Test fun aCancellationWaitsForThePc() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.transfers.offer("pc", offer)
        pc.connection().take<FilePull>()
        pc.online(false)
        pc.transfers.cancel(pc.only().id)
        runCurrent()
        assertEquals(emptyList<String>(), pc.cancelled)
        pc.online(true)
        runCurrent()
        assertEquals(listOf("offered"), pc.cancelled)
        // The PC had not heard it yet when it repeated its offers.
        pc.transfers.offer("pc", offer)
        runCurrent()
        assertEquals(listOf("offered", "offered"), pc.cancelled)
        assertEquals(TransferState.Cancelled, pc.only().state)
    }

    @Test fun unpairingEndsAllTransfersForGood() = runTest(timeout = 5.seconds) {
        val pc = Pc(this)
        pc.online(false)
        pc.storage.partials["from before a restart"] = ByteArrayOutputStream()
        val source = Source(bytes)
        pc.transfers.enqueue("pc", source)
        pc.transfers.offer("pc", offer)
        pc.transfers.forget("pc")
        pc.online(true)
        advanceTimeBy(60_000)
        assertEquals(0, pc.opened)
        assertEquals(emptyList<String>(), pc.cancelled)
        assertTrue(source.released)
        assertTrue(pc.storage.partials.isEmpty())
        assertTrue(pc.list().all { it.state == TransferState.Cancelled })
    }

    // The other side

    private inner class Pc(private val test: TestScope) {
        val storage = MemoryDownloads()
        val cancelled = mutableListOf<String>()
        var opened = 0
        private val waiting = Channel<ScriptedPeer>(Channel.UNLIMITED)
        private val planned = ArrayDeque<ScriptedPeer>()
        private val route = MutableStateFlow(
            FeatureRoute("pc", files = true, terminals = false, online = true) { role ->
                assertEquals(Role.File, role)
                opened++
                val peer = planned.removeFirstOrNull() ?: ScriptedPeer(beforeWrite)
                waiting.send(peer)
                peer
            },
        )
        private var beforeWrite: (Frame) -> Unit = {}
        val transfers = FileTransfers(
            test.backgroundScope, route, storage,
            sendCancel = { _, id -> cancelled.add(id) },
            describe = { _, problem -> problem.name },
            now = { 0 }, monotonicMillis = { test.testScheduler.currentTime },
            io = StandardTestDispatcher(test.testScheduler),
        )

        fun online(online: Boolean) {
            route.value = route.value.copy(online = online)
        }

        /** The next connection the phone opens. */
        suspend fun connection(limit: Int? = null, beforeWrite: (Frame) -> Unit = {}): ScriptedPeer {
            this.beforeWrite = beforeWrite
            if (limit != null) planned.addLast(ScriptedPeer(capacity = limit))
            return waiting.receive()
        }

        fun list(): List<TransferInfo> = transfers.state.value
        fun only(): TransferInfo = list().single()
    }

    private suspend inline fun <reified T : Message> ScriptedPeer.take(): T {
        while (true) {
            val message = (outgoing.receive() as? Frame.JsonFrame)?.message
            if (message is T) return message
        }
    }

    private suspend fun ScriptedPeer.payload(size: Int): ByteArray {
        val output = ByteArrayOutputStream()
        while (output.size() < size) output.write((outgoing.receive() as Frame.Data).bytes)
        return output.toByteArray()
    }

    private suspend fun ScriptedPeer.finish(answer: Message) {
        take<FileEnd>()
        message(answer)
    }

    private suspend fun ScriptedPeer.accept(content: ByteArray) {
        take<FilePush>()
        message(FileGo(0))
        assertArrayEquals(content, payload(content.size))
        assertEquals(sha256(content), take<FileEnd>().sha256)
        message(FileDone("saved.bin"))
    }

    private suspend fun ScriptedPeer.deliver() {
        take<FilePull>()
        message(info(0))
        data(0, bytes.size)
        message(FileEnd(sha256(bytes)))
        take<FileDone>()
    }

    private suspend fun ScriptedPeer.data(from: Int, to: Int) = incoming.send(Frame.Data(bytes.copyOfRange(from, to)))

    private fun info(offset: Long) = FileInfo(offer.id, offer.name, offer.size, offer.mime, offer.mtime, offset)
    private fun sha256(bytes: ByteArray): String = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes))

    private class Source(private val bytes: ByteArray, override val size: Long? = bytes.size.toLong()) : UploadSource {
        override val name = "test.bin"
        override val mime = "application/octet-stream"
        override val mtime = 0L
        var released = false
        var opens = 0
        override fun open(): ByteArrayInputStream {
            opens++
            return ByteArrayInputStream(bytes)
        }
        override fun release() { released = true }
    }

    private class MemoryDownloads : DownloadStorage {
        val partials = mutableMapOf<String, ByteArrayOutputStream>()
        private val published = mutableMapOf<String, PublishedDownload>()
        var publishes = 0
        var saved = ByteArray(0)
        var free = Long.MAX_VALUE / 2

        override fun open(pcId: String, offer: IncomingOffer): DownloadPartial = object : DownloadPartial {
            private val bytes = partials.getOrPut(offer.id) { ByteArrayOutputStream() }
            override fun length() = bytes.size().toLong()
            override fun input() = ByteArrayInputStream(bytes.toByteArray())
            override fun append(): OutputStream = bytes
            override fun clear() = bytes.reset()
            override fun publish(sha256: String): PublishedDownload {
                saved = bytes.toByteArray()
                publishes++
                partials.remove(offer.id)
                return PublishedDownload(offer.name, "content://test/received", sha256).also { published[offer.id] = it }
            }
            override fun close() = Unit
        }

        override fun discard(pcId: String, id: String) {
            partials.remove(id)
        }

        override fun discardAll(pcId: String) = partials.clear()
        override fun freeBytes() = free
        override fun published(pcId: String, id: String) = published[id]
    }
}
