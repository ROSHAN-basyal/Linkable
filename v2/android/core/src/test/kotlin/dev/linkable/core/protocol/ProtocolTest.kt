package dev.linkable.core.protocol

import dev.linkable.core.Protocol
import dev.linkable.core.pairing.hex
import dev.linkable.core.pairing.pairCode
import dev.linkable.core.pairing.pairCommit
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.File
import java.nio.ByteBuffer

class ProtocolTest {
    private val vectors = Json.parseToJsonElement(
        File(requireNotNull(System.getProperty("linkable.vectors"))).readText(),
    ).jsonObject

    @Test
    fun pairingVectors() {
        for (entry in vectors.getValue("pairing").jsonArray) {
            val vector = entry.jsonObject
            val phoneNonce = vector.string("phone_nonce").fromHex()
            assertEquals(vector.string("commit"), pairCommit(phoneNonce).hex())
            assertEquals(
                vector.string("code"),
                pairCode(
                    vector.string("spki_phone").fromHex(),
                    vector.string("spki_pc").fromHex(),
                    phoneNonce,
                    vector.string("pc_nonce").fromHex(),
                ),
            )
        }
    }

    @Test
    fun fileNamesAndDeviceNames() {
        for (entry in vectors.getValue("file_names").jsonArray) {
            val vector = entry.jsonObject
            assertEquals(vector.string("safe"), safeFileName(vector.string("raw")))
        }
        assertEquals("hidden.txt", safeFileName(".. . .hidden.txt"))
        assertEquals(200, safeFileName("é".repeat(120)).encodeToByteArray().size)
        assertEquals("☃".repeat(64), cleanDeviceName("☃".repeat(70)))
        assertEquals("Pix el", cleanDeviceName("Pi\u202ex\n el"))
    }

    @Test
    fun allMessageVectorsRoundTrip() {
        for (value in vectors.getValue("messages").jsonObject.values) {
            for (sample in value.jsonArray) {
                val message = requireNotNull(Frames.decodeMessage(sample.toString().encodeToByteArray()))
                val encoded = Json.parseToJsonElement(Frames.encodeMessage(message).decodeToString()).jsonObject
                assertEquals(sample.jsonObject.filterValues { it != JsonNull }, encoded)
            }
        }
    }

    @Test
    fun ignoresUnknownFieldsAndMessagesButRejectsMalformedFrames() {
        assertEquals(Ping(2), decode("""{"t":"ping","n":2,"extra":{"ignored":[1]}}"""))
        assertNull(decode("""{"t":"future","extra":null}"""))
        assertThrows(BadRequest::class.java) { decode("""{"t":"ping"}""") }
        assertThrows(BadRequest::class.java) { decode("""{"t":"ping","n":null}""") }
        assertThrows(BadRequest::class.java) { decode("""{"t":9}""") }
        assertThrows(BadRequest::class.java) { decode("""{"t":"future","extra":invalid}""") }
        assertThrows(BadRequest::class.java) { decode("""{"t":"attach","cols":5,"rows":5}""") }
        assertThrows(BadRequest::class.java) { decode("""{"t":"attach","term":"term","viewer":"pc","cols":5,"rows":5}""") }
        assertThrows(BadRequest::class.java) { decode("""[]""") }
        assertThrows(BadRequest::class.java) { Frames.decodeMessage(byteArrayOf(0xc3.toByte(), 0x28)) }
    }

    @Test
    fun theTerminalBackgroundMayBeUnknown() {
        fun dark(field: String): Boolean? {
            val info = """{"id":"a","title":"","cwd":"","program":"sh","kind":"shell","created":1,"cols":80,"rows":24,"busy":false,"attention":false,"pc_open":true$field}"""
            return (decode("""{"t":"terms","list":[$info]}""") as Terms).list.single().dark
        }
        assertEquals(true, dark(""","dark":true"""))
        assertEquals(false, dark(""","dark":false"""))
        assertNull(dark(""","dark":null"""))
        assertNull(dark(""))
    }

    @Test
    fun longNamesKeepTheirEnding() {
        val name = safeFileName("é".repeat(120) + ".tar.gz")
        assertTrue(name.endsWith(".gz"))
        assertTrue(name.encodeToByteArray().size <= 200)
        assertEquals("ab", "ab\uD83D\uDE00".cutToUtf8(5))
        assertEquals(6, "ab\uD83D\uDE00".utf8Size())
    }

    @Test
    fun frameLimitsAndBinaryKinds() {
        val max = ByteArray(Protocol.MAX_PAYLOAD) { 0xff.toByte() }
        val output = ByteArrayOutputStream()
        Frames.write(output, Frame.Data(max))
        assertArrayEquals(byteArrayOf(0, 16, 0, 1, 2), output.toByteArray().copyOf(5))
        assertArrayEquals(max, (Frames.read(ByteArrayInputStream(output.toByteArray())) as Frame.Data).bytes)
        for (size in listOf(0, -1, Protocol.MAX_PAYLOAD + 2)) {
            assertThrows(BadRequest::class.java) {
                Frames.read(ByteArrayInputStream(ByteBuffer.allocate(4).putInt(size).array()))
            }
        }
        assertThrows(BadRequest::class.java) { Frames.read(ByteArrayInputStream(byteArrayOf(0, 0, 0, 1, 0x7f))) }
        assertThrows(BadRequest::class.java) { Frames.write(output, Frame.Data(ByteArray(Protocol.MAX_PAYLOAD + 1))) }
        assertTrue(Frames.read(ByteArrayInputStream(byteArrayOf(0, 0, 0, 1, 0x10))) is Frame.Input)
        assertTrue(Frames.read(ByteArrayInputStream(byteArrayOf(0, 0, 0, 1, 0x20))) is Frame.Snapshot)
        assertTrue(Frames.read(ByteArrayInputStream(byteArrayOf(0, 0, 0, 1, 0x21))) is Frame.Output)
    }

    @Test
    fun diagnosticsDoNotExposePayloads() {
        val sensitive = "test private payload"
        assertFalse(NotifReply(1, sensitive, sensitive, sensitive).toString().contains(sensitive))
        assertFalse(Frame.JsonFrame(WireError("peer", sensitive)).toString().contains(sensitive))
        assertFalse(PairNonce(sensitive).toString().contains(sensitive))
        assertEquals("TermInfo", TermInfo(sensitive, sensitive, sensitive, sensitive, "ai", 0, 5, 5, true, false, false).toString())
    }

    private fun decode(json: String): Message? = Frames.decodeMessage(json.encodeToByteArray())

    private fun JsonObject.string(key: String): String = getValue(key).jsonPrimitive.content

    private fun String.fromHex(): ByteArray = chunked(2).map { it.toInt(16).toByte() }.toByteArray()
}
