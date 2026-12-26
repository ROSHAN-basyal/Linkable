package dev.linkable.core.terminal

import dev.linkable.core.protocol.Frame
import dev.linkable.core.protocol.Release
import dev.linkable.core.protocol.Take
import kotlinx.coroutines.channels.Channel

/**
 * What the viewer still has to send, in order. One coroutine empties it, so typed bytes can never overtake each other.
 * Not thread-safe: the owner holds its lock around every call except [wake].
 */
internal class ViewerQueue {
    private val frames = ArrayDeque<Frame>()
    private var inputBytes = 0
    val wake = Channel<Unit>(Channel.CONFLATED)

    /** All or nothing: leaving out the middle of a paste would run a different command than the user meant. */
    fun input(bytes: ByteArray): Boolean {
        if (inputBytes + bytes.size > MAX_INPUT) return false
        inputBytes += bytes.size
        var start = 0
        val last = frames.lastOrNull() as? Frame.Input
        if (last != null && last.bytes.size < MERGE_LIMIT) {
            // Fast typing on a slow link: one bigger frame instead of a queue of tiny ones.
            start = minOf(bytes.size, CHUNK - last.bytes.size)
            frames[frames.lastIndex] = Frame.Input(last.bytes + bytes.copyOfRange(0, start))
        }
        while (start < bytes.size) {
            val end = minOf(bytes.size, start + CHUNK)
            frames.addLast(Frame.Input(bytes.copyOfRange(start, end)))
            start = end
        }
        signal()
        return true
    }

    fun view(active: Boolean) {
        frames.removeAll { it is Frame.JsonFrame && (it.message == Take || it.message == Release) }
        frames.addLast(Frame.JsonFrame(if (active) Take else Release))
        signal()
    }

    fun next(): Frame? {
        val frame = frames.removeFirstOrNull()
        if (frame is Frame.Input) inputBytes -= frame.bytes.size
        return frame
    }

    private fun signal() {
        wake.trySend(Unit)
    }

    private companion object {
        const val CHUNK = 64 * 1024
        const val MERGE_LIMIT = 4 * 1024
        const val MAX_INPUT = 4 * 1024 * 1024
    }
}
