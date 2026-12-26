package dev.linkable.core.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable @SerialName("file_offer")
data class FileOffer(val id: String, val name: String, val size: Long, val mime: String, val mtime: Long) : Message()

@Serializable @SerialName("file_push")
data class FilePush(val id: String, val name: String, val size: Long? = null, val mime: String, val mtime: Long) : Message()

@Serializable @SerialName("file_go")
data class FileGo(val offset: Long) : Message()

@Serializable @SerialName("file_pull")
data class FilePull(val id: String, val offset: Long) : Message()

@Serializable @SerialName("file_info")
data class FileInfo(val id: String, val name: String, val size: Long, val mime: String, val mtime: Long, val offset: Long) : Message()

@Serializable @SerialName("file_end")
data class FileEnd(val sha256: String) : Message()

@Serializable @SerialName("file_done")
data class FileDone(val name: String? = null) : Message()

@Serializable @SerialName("file_bad")
data class FileBad(val reason: String) : Message()

@Serializable @SerialName("file_cancel")
data class FileCancel(val id: String) : Message()
