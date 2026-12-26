package dev.linkable.core.terminal

import dev.linkable.core.api.ScreenEvent
import dev.linkable.core.protocol.BadRequest
import dev.linkable.core.protocol.Size
import java.io.ByteArrayOutputStream

/** Puts snapshot fragments together (docs/PROTOCOL.md 4.2) and bounds what a PC can make the phone keep in memory. */
internal class ScreenDecoder {
    private var announced: Size? = null
    private var fragments: ByteArrayOutputStream? = null
    private var initialised = false

    fun announce(size: Size) {
        if (!valid(size.cols, size.rows) || size.owner !in OWNERS) throw BadRequest()
        // The host drops the rest of an unfinished snapshot when a slow viewer drains, and starts over with this.
        announced = size
        fragments = null
    }

    /** Returns the picture once its last fragment is here. */
    fun snapshot(payload: ByteArray): Picture? {
        val size = announced ?: throw BadRequest()
        if (payload.size < HEADER) throw BadRequest()
        val columns = ((payload[0].toInt() and 255) shl 8) or (payload[1].toInt() and 255)
        val rows = ((payload[2].toInt() and 255) shl 8) or (payload[3].toInt() and 255)
        if ((columns and COLUMN_MASK) != size.cols || rows != size.rows) throw BadRequest()
        val more = columns and MORE_FOLLOWS != 0
        val length = payload.size - HEADER
        val earlier = fragments
        // An empty fragment that announces another one could go on for ever.
        if ((earlier?.size() ?: 0) + length > MAX_SNAPSHOT || (more && length == 0)) throw BadRequest()
        if (more) {
            val buffer = earlier ?: ByteArrayOutputStream(length).also { fragments = it }
            buffer.write(payload, HEADER, length)
            return null
        }
        val bytes = if (earlier == null) payload.copyOfRange(HEADER, payload.size) else {
            earlier.write(payload, HEADER, length)
            earlier.toByteArray()
        }
        announced = null
        fragments = null
        initialised = true
        return Picture(size, ScreenEvent.Snapshot(size.cols, size.rows, bytes))
    }

    fun output(bytes: ByteArray): ScreenEvent.Output {
        // Output between a size and its snapshot belongs to neither picture.
        if (!initialised || fragments != null) throw BadRequest()
        return ScreenEvent.Output(bytes)
    }

    class Picture(val size: Size, val event: ScreenEvent.Snapshot)

    companion object {
        const val MAX_COLUMNS = 500
        const val MAX_ROWS = 300
        private const val HEADER = 4
        private const val COLUMN_MASK = 0x7fff
        private const val MORE_FOLLOWS = 0x8000
        private const val MAX_SNAPSHOT = 8 * 1024 * 1024
        private val OWNERS = setOf("you", "pc", "phone", "none")

        fun valid(columns: Int, rows: Int): Boolean =
            columns in 1..MAX_COLUMNS && rows in 1..MAX_ROWS
    }
}
