package dev.linkable.app.demo

import dev.linkable.app.terminal.input.DeleteUnit

/**
 * A very small stand-in for bash's or an AI tool's prompt: it edits one line from the bytes a terminal sends.
 * Tests use it to see what really ends up on the line, and the demo echoes from it.
 */
class LineEditor(private val unit: DeleteUnit) {
    val line = StringBuilder()
    var cursor = 0
        private set
    val entered = mutableListOf<String>()
    val keys = mutableListOf<String>()
    private var pasting = false

    fun feed(bytes: ByteArray) {
        val text = bytes.decodeToString()
        var index = 0
        while (index < text.length) {
            val sequence = SEQUENCE.matchAt(text, index)?.value
            if (sequence != null) {
                escape(sequence)
                index += sequence.length
                continue
            }
            val codePoint = text.codePointAt(index)
            index += Character.charCount(codePoint)
            when {
                codePoint == '\r'.code && pasting -> insert("\n")
                codePoint == '\r'.code -> enter()
                codePoint == 0x7F -> backspace()
                codePoint == 0x03 -> { keys += "^C"; clear() }
                codePoint < 0x20 -> keys += "^" + (codePoint + 0x40).toChar()
                else -> insert(String(Character.toChars(codePoint)))
            }
        }
    }

    private fun escape(sequence: String) {
        when (sequence) {
            "\u001b[200~" -> pasting = true
            "\u001b[201~" -> pasting = false
            "\u001b[D", "\u001bOD" -> if (cursor > 0) cursor = unit.starts(line.substring(0, cursor)).last()
            "\u001b[C", "\u001bOC" -> if (cursor < line.length) {
                val rest = line.substring(cursor)
                cursor += unit.starts(rest).getOrNull(1) ?: rest.length
            }
            else -> keys += sequence.drop(1)
        }
    }

    private fun insert(text: String) {
        line.insert(cursor, text)
        cursor += text.length
    }

    private fun backspace() {
        if (cursor == 0) {
            keys += "BS"
            return
        }
        val start = unit.starts(line.substring(0, cursor)).last()
        line.delete(start, cursor)
        cursor = start
    }

    private fun enter() {
        entered += line.toString()
        clear()
    }

    private fun clear() {
        line.clear()
        cursor = 0
    }

    private companion object {
        val SEQUENCE = Regex("\u001b(\\[[0-9;<>?]*[@-~]|O[A-Z]|[^\\[O])?")
    }
}
