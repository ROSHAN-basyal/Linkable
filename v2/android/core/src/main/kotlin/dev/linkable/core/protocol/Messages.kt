package dev.linkable.core.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
sealed class Message {
    final override fun toString(): String = javaClass.simpleName
}

@Serializable
enum class Role {
    @SerialName("pair") Pair,
    @SerialName("control") Control,
    @SerialName("term") Term,
    @SerialName("file") File,
}

@Serializable @SerialName("hello")
data class Hello(val v: Int, val role: Role, val name: String, val app: String) : Message()

@Serializable @SerialName("welcome")
data class Welcome(val v: Int, val name: String, val app: String) : Message()

@Serializable @SerialName("error")
data class WireError(val code: String, val message: String) : Message()

@Serializable @SerialName("pair_commit")
data class PairCommit(val commit: String) : Message()

@Serializable @SerialName("pair_nonce")
data class PairNonce(val nonce: String) : Message()

@Serializable @SerialName("pair_reveal")
data class PairReveal(val nonce: String) : Message()

@Serializable @SerialName("pair_confirm")
data object PairConfirm : Message()

@Serializable @SerialName("pair_cancel")
data object PairCancel : Message()

@Serializable @SerialName("pair_done")
data object PairDone : Message()

@Serializable @SerialName("ping")
data class Ping(@Serializable(with = UnsignedLongBits::class) val n: Long) : Message()

@Serializable @SerialName("pong")
data class Pong(@Serializable(with = UnsignedLongBits::class) val n: Long) : Message()

@Serializable @SerialName("bye")
data object Bye : Message()

@Serializable @SerialName("unpair")
data object Unpair : Message()

@Serializable @SerialName("perms")
data class Perms(val notifications: Boolean, val files: Boolean, val terminals: Boolean) : Message()

@Serializable @SerialName("icons_have")
data class IconsHave(val hashes: List<String>) : Message()

@Serializable @SerialName("terms")
data class Terms(val list: List<TermInfo>) : Message()
