package dev.linkable.core.interop

import dev.linkable.core.api.Connection
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.api.PairingError
import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.api.TerminalStatus
import dev.linkable.core.api.TransferState
import dev.linkable.core.features.FeatureRoute
import dev.linkable.core.files.DownloadPartial
import dev.linkable.core.files.DownloadStorage
import dev.linkable.core.files.FileTransfers
import dev.linkable.core.files.IncomingOffer
import dev.linkable.core.files.PublishedDownload
import dev.linkable.core.files.UploadSource
import dev.linkable.core.pairing.PairClient
import dev.linkable.core.pairing.PairFailure
import dev.linkable.core.pairing.PairResult
import dev.linkable.core.protocol.FileCancel
import dev.linkable.core.protocol.FileOffer
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.NotifAck
import dev.linkable.core.protocol.NotifPost
import dev.linkable.core.protocol.NotifRemove
import dev.linkable.core.protocol.Perms
import dev.linkable.core.protocol.Role
import dev.linkable.core.protocol.TermInfo
import dev.linkable.core.protocol.Terms
import dev.linkable.core.session.ControlListener
import dev.linkable.core.session.ControlSender
import dev.linkable.core.session.ControlSession
import dev.linkable.core.session.ControlTarget
import dev.linkable.core.terminal.TerminalClient
import dev.linkable.core.transport.Endpoint
import dev.linkable.core.transport.PeerConnection
import dev.linkable.core.transport.Route
import dev.linkable.core.transport.TestIdentity
import dev.linkable.core.transport.TlsConnector
import java.io.File
import java.io.InputStream
import java.net.InetAddress
import java.net.Socket
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.atomic.AtomicInteger
import kotlin.concurrent.thread
import kotlin.random.Random
import kotlin.time.Duration.Companion.seconds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test

/**
 * The phone's code against the PC's. Runs only on request, because it needs programs of the other half of the project:
 *
 *     ./gradlew :core:test --tests '*RealPcTest' -Plinkable.daemon=/path/to/daemon -Plinkable.cli=/path/to/linkable
 */
class RealPcTest {
    private val identity = TestIdentity()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
    private lateinit var pc: RealPc

    private fun program(name: String): String {
        val path = System.getProperty(name)
        assumeTrue("$name is not set", path != null)
        return path
    }

    @Before fun start() {
        pc = RealPc(program("linkable.daemon"))
    }

    @After fun stop() {
        scope.cancel()
        if (::pc.isInitialized) pc.close()
    }

    private fun connector(identity: TestIdentity = this.identity) = TlsConnector(
        identity.keyManager(), { Route({ Socket() }, { true }) }, "Test phone", allowLoopback = true,
    )

    private fun endpoint() = Endpoint(InetAddress.getLoopbackAddress(), pc.state().getValue("port").jsonPrimitive.content.toInt())

    private fun pairing() = pc.state().getValue("pairing").jsonObject

    private suspend fun pair(): PairResult {
        check(pc.request("pair_open") !is JsonArray)
        return withTimeout(20.seconds) {
            PairClient(connector(), identity.spki).pair(endpoint()) { _, code ->
                eventually("the PC shows the same code") { pairing()["code"] == JsonPrimitive(code.replace(" ", "")) }
                pc.request("pair_confirm", buildJsonObject { put("attempt", pairing().getValue("attempt")) }) !is JsonArray
            }
        }
    }

    /** The parts of the app that belong to one PC, wired in the same way. */
    private inner class Phone(result: PairResult) : ControlListener {
        val received = CopyOnWriteArrayList<Message>()
        val terminals = MutableStateFlow<List<TermInfo>>(emptyList())
        val folder = File(pc.home, "phone").apply { check(isDirectory || mkdirs()) }
        private val route = MutableStateFlow<FeatureRoute?>(null)
        private val open: suspend (Role) -> PeerConnection = { connector().open(endpoint(), it, result.spki) }
        val control = ControlSession(scope, connector(), { true }, MutableStateFlow(emptyList()), this)
        val transfers = FileTransfers(
            scope, route, FolderStorage(folder), { id, transfer -> control.sendTo(id, FileCancel(transfer)) }, { _, problem -> problem.name },
        )
        val views = TerminalClient(scope, route)

        init {
            control.select(ControlTarget("pc", result.spki, endpoint()))
        }

        fun online() = eventually("connected") { control.state.value is Connection.Connected && route.value?.online == true }

        override suspend fun connected(pcId: String, pcName: String, endpoint: Endpoint, sender: ControlSender) = Unit
        override suspend fun disconnected(pcId: String) = route.update { it?.copy(online = false) }
        override suspend fun received(pcId: String, message: Message) {
            when (message) {
                is Perms -> route.value = FeatureRoute(pcId, message.files, message.terminals, true, open)
                is Terms -> terminals.value = message.list
                is FileOffer -> transfers.offer(pcId, IncomingOffer(message.id, message.name, message.size, message.mime, message.mtime))
                else -> check(received.add(message))
            }
        }
    }

    @Test fun pairingConnectingAndRevoking() = runBlocking {
        val stranger = assertThrows(PairFailure::class.java) {
            runBlocking { PairClient(connector(), identity.spki).pair(endpoint()) { _, _ -> true } }
        }
        assertEquals(PairingError.NotOpenOnPc, stranger.reason)
        val phone = Phone(pair())
        phone.online()
        // Another phone with the PC's address and key is still a stranger.
        assertThrows(Exception::class.java) {
            runBlocking { connector(TestIdentity()).open(endpoint(), Role.Control, identity.spki) }
        }
        pc.restart()
        phone.control.select(ControlTarget("pc", identity.spki, endpoint()))
        eventually("a wrong key is refused") {
            (phone.control.state.value as? Connection.Offline)?.reason in setOf(OfflineReason.NotTrusted, OfflineReason.PcNotFound)
        }
    }

    @Test fun revokedByThePc() = runBlocking {
        val phone = Phone(pair())
        phone.online()
        val id = pc.state().getValue("phones").jsonArray.single().jsonObject.getValue("id")
        check(pc.request("unpair", buildJsonObject { put("phone", id) }) !is JsonArray)
        eventually("not trusted any more") {
            (phone.control.state.value as? Connection.Offline)?.reason == OfflineReason.NotTrusted
        }
    }

    @Test fun notificationsAppearInTheRecentList() = runBlocking {
        val phone = Phone(pair())
        phone.online()
        val post = NotifPost(1, "0|a|1|null|10001", "Chat", "com.example.chat", "Mom", null, "Home?", System.currentTimeMillis(), true, "r1", null, null)
        assertTrue(phone.control.sendTo("pc", post))
        eventually("acknowledged") { phone.received.contains(NotifAck(1)) }
        val recent = pc.state().getValue("recent").jsonArray.single().jsonObject
        assertEquals("Home?", recent.getValue("text").jsonPrimitive.content)
        assertEquals("true", recent.getValue("can_reply").jsonPrimitive.content)
        assertTrue(phone.control.sendTo("pc", NotifRemove(post.key)))
        assertTrue(phone.control.sendTo("pc", post.copy(seq = 2, popup = false, text = "x".repeat(5_000))))
        eventually("a long quiet one too") { phone.received.contains(NotifAck(2)) }
        assertTrue(phone.control.state.value is Connection.Connected)
    }

    @Test fun filesInBothDirectionsAndAcrossARestart() = runBlocking {
        val pin = pair()
        val phone = Phone(pin)
        phone.online()
        val before = endpoint()
        val downloads = File(pc.home, "downloads")
        val big = Random(1).nextBytes(60 * 1024 * 1024)
        val interrupted = AtomicInteger()
        val small = phone.transfers.enqueue("pc", Memory("a.txt", "hello".encodeToByteArray()))
        val upload = phone.transfers.enqueue("pc", object : Memory("big é.bin", big) {
            override fun open(): InputStream {
                val restart = interrupted.getAndIncrement() == 0
                return object : InputStream() {
                    private val inner = big.inputStream()
                    private var count = 0L
                    override fun read() = throw UnsupportedOperationException()
                    override fun skip(n: Long) = inner.skip(n)
                    override fun read(bytes: ByteArray, offset: Int, length: Int): Int {
                        // The PC goes away in the middle of the file. Not on this thread: it is interrupted when that happens.
                        if (restart && count in 0..<30_000_000 && count + length >= 30_000_000) thread { pc.restart() }.join()
                        return inner.read(bytes, offset, length).also { count += it }
                    }
                }
            }
        })
        fun state(id: String?) = phone.transfers.state.value.first { it.id == id }.state
        eventually("the small file") { state(small) == TransferState.Done }
        // The port is a new one after the restart, as if the PC had another address.
        eventually("the restart") { runCatching { endpoint() != before }.getOrDefault(false) }
        phone.control.select(ControlTarget("pc", pin.spki, endpoint()))
        eventually("the interrupted file") { state(upload) == TransferState.Done }
        assertEquals("resumed and not started from the beginning", 2, interrupted.get())
        assertArrayEquals(big, File(downloads, "big é.bin").readBytes())
        assertEquals("hello", File(downloads, "a.txt").readText())

        phone.online()
        val outgoing = File(pc.home, "outgoing.bin").apply { writeBytes(big) }
        val request = buildJsonObject {
            put("phone", JsonNull)
            put("paths", JsonArray(listOf(JsonPrimitive(outgoing.path))))
        }
        check(pc.request("send_files", request) !is JsonArray)
        eventually("received") { File(phone.folder, "outgoing.bin").let { it.exists() && it.length() == outgoing.length() } }
        assertArrayEquals(big, File(phone.folder, "outgoing.bin").readBytes())
        eventually("the PC knows") {
            pc.state().getValue("transfers").jsonArray.any {
                val row = it.jsonObject
                row["name"] == JsonPrimitive("outgoing.bin") && row["state"] == JsonPrimitive("done")
            }
        }
    }

    @Test fun aSharedTerminalCanBeReadAndTypedInto() = runBlocking {
        val cli = program("linkable.cli")
        val phone = Phone(pair())
        phone.online()
        pc.shareTerminal(cli)
        eventually("listed") { phone.terminals.value.size == 1 }
        val view = phone.views.open(phone.terminals.value.single().id, "pc")
        val screen = StringBuffer()
        val reader = scope.launch {
            view.screen.collect {
                val bytes = when (it) {
                    is ScreenEvent.Snapshot -> it.bytes
                    is ScreenEvent.Output -> it.bytes
                }
                check(screen.append(bytes.decodeToString()).isNotEmpty() || bytes.isEmpty())
            }
        }
        view.setActive(true)
        eventually("live") { view.status.value.phase == TerminalStatus.Phase.Live }
        for (key in "echo \$((40+2)) \$COLUMNS; stty size\r") assertTrue(view.send(key.toString().encodeToByteArray()))
        eventually("the command ran at the PC's size") { "42" in screen && "30 100" in screen }
        assertEquals(100 to 30, view.status.value.columns to view.status.value.rows)
        assertTrue(view.send("exit 3\r".encodeToByteArray()))
        eventually("ended") { view.status.value.phase == TerminalStatus.Phase.Ended }
        assertEquals(3, view.status.value.exitCode)
        eventually("gone") { phone.terminals.value.isEmpty() }
        reader.cancel()
        view.close()
    }

    private open class Memory(override val name: String, private val bytes: ByteArray) : UploadSource {
        override val size: Long? get() = bytes.size.toLong()
        override val mime = "application/octet-stream"
        override val mtime = 1_700_000_000_000
        override fun open(): InputStream = bytes.inputStream()
    }

    private class FolderStorage(private val folder: File) : DownloadStorage {
        private val done = HashMap<String, PublishedDownload>()
        private fun part(id: String) = File(folder, "$id.part")
        override fun freeBytes() = Long.MAX_VALUE
        override fun published(pcId: String, id: String) = done[id]
        override fun discard(pcId: String, id: String) = check(part(id).delete() || !part(id).exists())
        override fun discardAll(pcId: String) = Unit
        override fun open(pcId: String, offer: IncomingOffer) = object : DownloadPartial {
            private val file = part(offer.id).apply { check(createNewFile() || exists()) }
            override fun length() = file.length()
            override fun input() = file.inputStream()
            override fun append() = java.io.FileOutputStream(file, true)
            override fun clear() = file.writeBytes(ByteArray(0))
            override fun publish(sha256: String): PublishedDownload {
                check(file.renameTo(File(folder, offer.name)))
                return PublishedDownload(offer.name, offer.name, sha256).also { done[offer.id] = it }
            }
            override fun close() = Unit
        }
    }
}
