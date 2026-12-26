package dev.linkable.app.terminal.input

/**
 * Follows the few terminal modes that change what keys must send. The display library keeps these to itself,
 * and asking it to encode keys would mix them with replies that must never leave the phone.
 *
 * Feed it every byte the terminal gets, in order. Sequences may be cut anywhere.
 */
class TerminalModes {
    @Volatile var applicationCursor = false; private set
    @Volatile var bracketedPaste = false; private set
    @Volatile var alternateScreen = false; private set
    @Volatile var mouse = false; private set
    @Volatile var sgrMouse = false; private set

    /** True between sequences and between characters: the only places where something can be slipped in. */
    @Volatile var atRest = true; private set

    private enum class State { Text, Escape, EscapeIntermediate, Csi, String, StringEscape }

    private var state = State.Text
    /** The one of `?`, `>`, `!`, `$` … that came with the numbers; 0 for none, and the last one wins. */
    private var marker = 0
    private val parameters = IntArray(MAX_PARAMETERS)
    private var parameterCount = 0
    private var continuationBytes = 0

    fun reset() {
        softReset()
        alternateScreen = false
        mouse = false
        sgrMouse = false
        state = State.Text
        continuationBytes = 0
        atRest = true
    }

    fun feed(bytes: ByteArray) {
        for (byte in bytes) feed(byte.toInt() and 0xFF)
        atRest = state == State.Text && continuationBytes == 0
    }

    private fun feed(byte: Int) {
        when {
            byte == CAN || byte == SUB -> state = State.Text
            state == State.String -> when (byte) {
                BEL -> state = State.Text
                ESC -> state = State.StringEscape
            }
            byte == ESC -> state = State.Escape
            state == State.StringEscape -> if (byte == '\\'.code) state = State.Text else escape(byte)
            state == State.Escape -> escape(byte)
            state == State.EscapeIntermediate -> if (byte in 0x30..0x7E) state = State.Text
            state == State.Csi -> csi(byte)
            else -> text(byte)
        }
    }

    private fun text(byte: Int) {
        continuationBytes = when {
            byte in 0x80..0xBF -> (continuationBytes - 1).coerceAtLeast(0)
            byte in 0xC2..0xDF -> 1
            byte in 0xE0..0xEF -> 2
            byte in 0xF0..0xF4 -> 3
            else -> 0
        }
    }

    private fun escape(byte: Int) {
        continuationBytes = 0
        state = when (byte) {
            '['.code -> {
                marker = 0
                parameterCount = 0
                parameters.fill(0)
                State.Csi
            }
            ']'.code, 'P'.code, 'X'.code, '^'.code, '_'.code -> State.String
            'c'.code -> {
                reset()
                State.Text
            }
            in 0x20..0x2F -> State.EscapeIntermediate
            else -> State.Text
        }
    }

    private fun csi(byte: Int) {
        when (byte) {
            in '0'.code..'9'.code -> if (parameterCount < MAX_PARAMETERS) {
                parameters[parameterCount] = (parameters[parameterCount] * 10 + (byte - '0'.code)).coerceAtMost(99_999)
            }
            ';'.code, ':'.code -> parameterCount = (parameterCount + 1).coerceAtMost(MAX_PARAMETERS)
            in 0x20..0x3F -> marker = byte
            in 0x40..0x7E -> {
                finish(byte)
                state = State.Text
            }
        }
    }

    private fun finish(final: Int) {
        val on = final == 'h'.code
        if (marker == '?'.code && (on || final == 'l'.code)) {
            for (index in 0..minOf(parameterCount, MAX_PARAMETERS - 1)) set(parameters[index], on)
        }
        if (marker == '!'.code && final == 'p'.code) softReset()
    }

    private fun set(mode: Int, on: Boolean) {
        when (mode) {
            1 -> applicationCursor = on
            2004 -> bracketedPaste = on
            47, 1047, 1049 -> alternateScreen = on
            1000, 1002, 1003 -> mouse = on
            1006 -> sgrMouse = on
        }
    }

    private fun softReset() {
        applicationCursor = false
        bracketedPaste = false
    }

    private companion object {
        const val MAX_PARAMETERS = 16
        const val BEL = 0x07
        const val CAN = 0x18
        const val SUB = 0x1A
        const val ESC = 0x1B
    }
}
