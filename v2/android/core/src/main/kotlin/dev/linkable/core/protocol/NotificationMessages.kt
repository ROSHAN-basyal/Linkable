package dev.linkable.core.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable @SerialName("notif_post")
data class NotifPost(
    @Serializable(with = UnsignedLongBits::class) val seq: Long,
    val key: String,
    val app: String,
    @SerialName("package") val packageName: String,
    val title: String,
    val conversation: String? = null,
    val text: String,
    val time: Long,
    val popup: Boolean,
    val reply: String? = null,
    val icon: String? = null,
    @SerialName("icon_png") val iconPng: String? = null,
) : Message()

@Serializable @SerialName("notif_ack")
data class NotifAck(@Serializable(with = UnsignedLongBits::class) val seq: Long) : Message()

@Serializable @SerialName("notif_remove")
data class NotifRemove(val key: String) : Message()

@Serializable @SerialName("notif_reply")
data class NotifReply(@Serializable(with = UnsignedLongBits::class) val req: Long, val key: String, val action: String, val text: String) : Message()

@Serializable @SerialName("notif_reply_result")
data class NotifReplyResult(@Serializable(with = UnsignedLongBits::class) val req: Long, val ok: Boolean, val error: String? = null) : Message()
