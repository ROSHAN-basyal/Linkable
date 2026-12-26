package dev.linkable.core.protocol

import dev.linkable.core.Protocol
import kotlinx.serialization.SerializationException
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.DataInputStream
import java.io.DataOutputStream
import java.io.IOException
import java.io.InputStream
import java.io.OutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException

sealed class Frame {
    final override fun toString(): String = javaClass.simpleName

    data class JsonFrame(val message: Message) : Frame()
    data class Data(val bytes: ByteArray) : Frame()
    data class Input(val bytes: ByteArray) : Frame()
    data class Snapshot(val bytes: ByteArray) : Frame()
    data class Output(val bytes: ByteArray) : Frame()
    data object Unknown : Frame()
}

class BadRequest : IOException("Invalid Linkable frame")

object Frames {
    private const val JSON = 0x01
    private const val DATA = 0x02
    private const val INPUT = 0x10
    private const val SNAPSHOT = 0x20
    private const val OUTPUT = 0x21

    private val frameKinds = setOf(JSON, DATA, INPUT, SNAPSHOT, OUTPUT)
    private val jsonNumber = Regex("-?(?:0|[1-9][0-9]*)(?:\\.[0-9]+)?(?:[eE][+-]?[0-9]+)?")
    private val json = Json {
        classDiscriminator = "t"
        ignoreUnknownKeys = true
    }

    // Keeping the discriminator check separate lets future message types pass without weakening validation
    // of any known message. The serializable sealed descriptor contains all wire discriminator names.
    @OptIn(kotlinx.serialization.ExperimentalSerializationApi::class)
    private val knownTypes = Message.serializer().descriptor.getElementDescriptor(1).let { descriptor ->
        (0 until descriptor.elementsCount).map(descriptor::getElementName).toSet()
    }

    fun encodeMessage(message: Message): ByteArray =
        json.encodeToString(Message.serializer(), message).encodeToByteArray()

    fun decodeMessage(bytes: ByteArray): Message? {
        try {
            val value = json.parseToJsonElement(Charsets.UTF_8.newDecoder().decode(ByteBuffer.wrap(bytes)).toString())
            validateLiterals(value)
            val type = (value as? JsonObject)?.get("t") as? JsonPrimitive
            if (type?.isString != true) throw BadRequest()
            if (type.content !in knownTypes) return null
            return json.decodeFromJsonElement(Message.serializer(), value).also {
                if (it is Attach && (it.term == null) == (it.viewer == null)) throw BadRequest()
            }
        } catch (_: SerializationException) {
            throw BadRequest()
        } catch (_: CharacterCodingException) {
            throw BadRequest()
        } catch (_: StackOverflowError) {
            // Deeply nested attacker-supplied JSON can exhaust the parser recursion limit.
            throw BadRequest()
        }
    }

    private fun validateLiterals(value: JsonElement) {
        when (value) {
            is JsonObject -> value.values.forEach(::validateLiterals)
            is JsonArray -> value.forEach(::validateLiterals)
            is JsonPrimitive -> {
                val token = value.content
                // The JSON tree API also represents arbitrary unquoted literals. They are invalid on the wire.
                if (!value.isString && token != "true" && token != "false" && token != "null" && !jsonNumber.matches(token)) {
                    throw BadRequest()
                }
            }
        }
    }

    fun read(input: InputStream): Frame {
        val stream = DataInputStream(input)
        val length = stream.readInt()
        if (length !in 1..Protocol.MAX_PAYLOAD + 1) throw BadRequest()
        val kind = stream.readUnsignedByte()
        if (kind !in frameKinds) throw BadRequest()
        val bytes = ByteArray(length - 1)
        stream.readFully(bytes)
        return when (kind) {
            JSON -> decodeMessage(bytes)?.let(Frame::JsonFrame) ?: Frame.Unknown
            DATA -> Frame.Data(bytes)
            INPUT -> Frame.Input(bytes)
            SNAPSHOT -> Frame.Snapshot(bytes)
            else -> Frame.Output(bytes)
        }
    }

    fun write(output: OutputStream, frame: Frame) {
        val (kind, bytes) = when (frame) {
            is Frame.JsonFrame -> JSON to encodeMessage(frame.message)
            is Frame.Data -> DATA to frame.bytes
            is Frame.Input -> INPUT to frame.bytes
            is Frame.Snapshot -> SNAPSHOT to frame.bytes
            is Frame.Output -> OUTPUT to frame.bytes
            Frame.Unknown -> throw BadRequest()
        }
        if (bytes.size > Protocol.MAX_PAYLOAD) throw BadRequest()
        // One write per frame: a separate header would become its own TLS record and its own packet.
        output.write(ByteBuffer.allocate(5 + bytes.size).putInt(bytes.size + 1).put(kind.toByte()).put(bytes).array())
        output.flush()
    }
}
