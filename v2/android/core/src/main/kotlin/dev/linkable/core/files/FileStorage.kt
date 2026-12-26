package dev.linkable.core.files

import java.io.IOException
import java.io.InputStream
import java.io.OutputStream

interface UploadSource {
    val name: String
    val size: Long?
    val mime: String
    val mtime: Long

    /** Each call opens the beginning of the same content, and fails if the content is no longer the same. */
    fun open(): InputStream

    /** The transfer will not read this source again. */
    fun release() {}
}

data class IncomingOffer(val id: String, val name: String, val size: Long, val mime: String, val mtime: Long)

data class PublishedDownload(val name: String, val uri: String, val sha256: String)

/** Where received files go. All calls may block and are made off the main thread. */
interface DownloadStorage {
    /** The unfinished file of this offer, a new one if there is none. */
    fun open(pcId: String, offer: IncomingOffer): DownloadPartial

    /** Deletes the unfinished file, if there is one. */
    fun discard(pcId: String, id: String)

    /** Deletes all unfinished files of a PC that was unpaired. */
    fun discardAll(pcId: String)

    /** Space on the volume that takes the files. */
    fun freeBytes(): Long

    /** A finished file, for an offer that is repeated because the PC never heard that it had arrived. */
    fun published(pcId: String, id: String): PublishedDownload? = null
}

/** Closing keeps the unfinished file, so that it can be resumed. */
interface DownloadPartial : AutoCloseable {
    fun length(): Long
    fun input(): InputStream

    /** Continues at the end. */
    fun append(): OutputStream

    /** Throws away what has been received, to start again from 0. */
    fun clear()

    /** Moves the file into place. Called after all streams have been closed and the content has been checked. */
    fun publish(sha256: String): PublishedDownload
}

/** Why a transfer cannot go on by itself. The app turns this into words. */
enum class TransferProblem {
    /** What arrived was not what had been sent. */
    Damaged,

    /** The size is not the announced one, so the file changed on the way. */
    SizeChanged,
    PhoneFull,
    PhoneDisk,
    PcDisk,

    /** The file on this phone is gone, has changed or may not be read any more. */
    SourceUnreadable,

    /** The PC does not take files from this phone or refuses this one. */
    Refused,

    /** The PC does not offer this file any more. */
    NoLongerOffered,

    /** The PC answered with something that makes no sense. */
    BadAnswer,
}

internal class LocalProblem(val problem: TransferProblem) : IOException()
