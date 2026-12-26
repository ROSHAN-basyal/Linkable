package dev.linkable.core.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
data class TermInfo(
    val id: String,
    val title: String,
    val cwd: String,
    val program: String,
    val kind: String,
    val created: Long,
    val cols: Int,
    val rows: Int,
    @SerialName("pc_open") val pcOpen: Boolean,
    val busy: Boolean,
    val attention: Boolean,
    val dark: Boolean? = null,
) {
    override fun toString(): String = "TermInfo"
}

@Serializable @SerialName("term_alert")
data class TermAlert(val id: String, val term: String, val kind: String, val title: String, val body: String, val time: Long) : Message()

@Serializable @SerialName("term_alert_ack")
data class TermAlertAck(val id: String) : Message()

@Serializable @SerialName("term_alert_clear")
data class TermAlertClear(val term: String) : Message()

@Serializable @SerialName("term_end")
data class TermEnd(val term: String) : Message()

@Serializable @SerialName("attach")
data class Attach(val term: String? = null, val viewer: String? = null, val cols: Int, val rows: Int) : Message()

@Serializable @SerialName("resize")
data class Resize(val cols: Int, val rows: Int) : Message()

@Serializable @SerialName("take")
data object Take : Message()

@Serializable @SerialName("release")
data object Release : Message()

@Serializable @SerialName("end")
data object End : Message()

@Serializable @SerialName("size")
data class Size(val cols: Int, val rows: Int, val owner: String) : Message()

@Serializable @SerialName("meta")
data class Meta(
    val id: String,
    val title: String,
    val cwd: String,
    val program: String,
    val kind: String,
    val created: Long,
    val cols: Int,
    val rows: Int,
    @SerialName("pc_open") val pcOpen: Boolean,
    val busy: Boolean,
    val attention: Boolean,
    @SerialName("pc_typed_ago_ms") val pcTypedAgoMs: Long? = null,
    val dark: Boolean? = null,
    @SerialName("pc_input") val pcInput: Long? = null,
) : Message()

@Serializable @SerialName("exit")
data class Exit(val code: Int) : Message()

@Serializable @SerialName("alert")
data class Alert(val kind: String, val title: String, val body: String, val time: Long) : Message()

@Serializable @SerialName("alert_clear")
data object AlertClear : Message()
