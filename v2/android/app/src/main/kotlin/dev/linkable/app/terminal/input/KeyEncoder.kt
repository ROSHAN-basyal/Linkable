package dev.linkable.app.terminal.input

enum class Key {
    Enter, Tab, Escape, Backspace, Delete, Insert, Up, Down, Left, Right, Home, End, PageUp, PageDown,
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,
}

data class Modifiers(val shift: Boolean = false, val alt: Boolean = false, val ctrl: Boolean = false) {
    /** xterm's number for the combination; 1 means none. */
    val code: Int get() = 1 + (if (shift) 1 else 0) + (if (alt) 2 else 0) + (if (ctrl) 4 else 0)
    val any: Boolean get() = shift || alt || ctrl

    companion object {
        val None = Modifiers()
        val Ctrl = Modifiers(ctrl = true)
        val Shift = Modifiers(shift = true)
    }
}

/** What an xterm would send. */
object KeyEncoder {
    private const val ESC = "\u001b"

    fun key(key: Key, modifiers: Modifiers = Modifiers.None, applicationCursor: Boolean = false): ByteArray =
        when (key) {
            Key.Enter -> alt(modifiers, "\r")
            Key.Tab -> if (modifiers.shift) "$ESC[Z" else alt(modifiers, "\t")
            Key.Escape -> alt(modifiers, ESC)
            Key.Backspace -> alt(modifiers, if (modifiers.ctrl) "\b" else "\u007f")
            Key.Up -> cursor('A', modifiers, applicationCursor)
            Key.Down -> cursor('B', modifiers, applicationCursor)
            Key.Right -> cursor('C', modifiers, applicationCursor)
            Key.Left -> cursor('D', modifiers, applicationCursor)
            Key.End -> cursor('F', modifiers, applicationCursor)
            Key.Home -> cursor('H', modifiers, applicationCursor)
            Key.Insert -> tilde(2, modifiers)
            Key.Delete -> tilde(3, modifiers)
            Key.PageUp -> tilde(5, modifiers)
            Key.PageDown -> tilde(6, modifiers)
            Key.F1 -> function('P', modifiers)
            Key.F2 -> function('Q', modifiers)
            Key.F3 -> function('R', modifiers)
            Key.F4 -> function('S', modifiers)
            Key.F5 -> tilde(15, modifiers)
            Key.F6 -> tilde(17, modifiers)
            Key.F7 -> tilde(18, modifiers)
            Key.F8 -> tilde(19, modifiers)
            Key.F9 -> tilde(20, modifiers)
            Key.F10 -> tilde(21, modifiers)
            Key.F11 -> tilde(23, modifiers)
            Key.F12 -> tilde(24, modifiers)
        }.toByteArray()

    /** The control character for Ctrl and [codePoint], or null when there is none. */
    fun control(codePoint: Int): Byte? = when (codePoint.toChar().takeIf { codePoint < 0x80 } ?: return null) {
        in 'a'..'z' -> codePoint - 'a'.code + 1
        in '@'..'_' -> codePoint - '@'.code
        ' ', '2', '`' -> 0
        '3' -> 0x1B
        '4' -> 0x1C
        '5' -> 0x1D
        '6', '~' -> 0x1E
        '7', '/', '-' -> 0x1F
        '8', '?' -> 0x7F
        else -> null
    }?.toByte()

    fun character(codePoint: Int, modifiers: Modifiers): ByteArray {
        val text = String(Character.toChars(codePoint))
        val plain = if (modifiers.ctrl) control(codePoint)?.let { byteArrayOf(it) } ?: text.toByteArray() else text.toByteArray()
        return if (modifiers.alt) ESC.toByteArray() + plain else plain
    }

    /** Pasted text. Control characters are dropped, so text cannot end the paste early and run something. */
    fun paste(text: String, bracketed: Boolean): ByteArray {
        val clean = text.replace("\r\n", "\r").replace('\n', '\r')
            .filter { it == '\r' || it == '\t' || !it.isISOControl() }
        return (if (bracketed) "$ESC[200~$clean$ESC[201~" else clean).toByteArray()
    }

    /** One turn of a mouse wheel at a cell counted from 1. */
    fun wheel(up: Boolean, column: Int, row: Int, sgr: Boolean): ByteArray {
        val button = if (up) 64 else 65
        if (sgr) return "$ESC[<$button;$column;${row}M".toByteArray()
        val x = (32 + column).coerceIn(33, 255).toByte()
        val y = (32 + row).coerceIn(33, 255).toByte()
        return "$ESC[M".toByteArray() + byteArrayOf((32 + button).toByte(), x, y)
    }

    private fun alt(modifiers: Modifiers, sequence: String) = if (modifiers.alt) ESC + sequence else sequence

    private fun cursor(final: Char, modifiers: Modifiers, application: Boolean) = when {
        modifiers.any -> "$ESC[1;${modifiers.code}$final"
        application -> "${ESC}O$final"
        else -> "$ESC[$final"
    }

    private fun function(final: Char, modifiers: Modifiers) =
        if (modifiers.any) "$ESC[1;${modifiers.code}$final" else "${ESC}O$final"

    private fun tilde(number: Int, modifiers: Modifiers) =
        if (modifiers.any) "$ESC[$number;${modifiers.code}~" else "$ESC[$number~"
}
