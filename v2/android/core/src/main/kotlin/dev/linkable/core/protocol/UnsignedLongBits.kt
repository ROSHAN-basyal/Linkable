package dev.linkable.core.protocol

import kotlinx.serialization.KSerializer
import kotlinx.serialization.builtins.serializer
import kotlinx.serialization.encoding.Decoder
import kotlinx.serialization.encoding.Encoder

/** Preserve opaque u64 wire counters when echoing them, including values with bit 63 set. */
internal object UnsignedLongBits : KSerializer<Long> {
    private val unsigned = ULong.serializer()

    override val descriptor = unsigned.descriptor

    override fun deserialize(decoder: Decoder): Long = decoder.decodeSerializableValue(unsigned).toLong()

    override fun serialize(encoder: Encoder, value: Long) = encoder.encodeSerializableValue(unsigned, value.toULong())
}
