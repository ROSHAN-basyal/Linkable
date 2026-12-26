package dev.linkable.core.protocol

import java.lang.Character.CONTROL
import java.lang.Character.FORMAT

fun cleanDeviceName(name: String): String =
    buildString {
        var count = 0
        var index = 0
        while (index < name.length && count < 64) {
            val point = name.codePointAt(index)
            if (!isControl(point)) {
                appendCodePoint(point)
                count++
            }
            index += Character.charCount(point)
        }
    }.trim()

/** One safe path component of at most 200 bytes (docs/PROTOCOL.md 5.3). Shortening keeps a normal extension. */
fun safeFileName(name: String): String {
    val leaf = name.substringAfterLast('/').substringAfterLast('\\')
    val clean = buildString {
        var index = 0
        while (index < leaf.length) {
            val point = leaf.codePointAt(index)
            if (!isControl(point)) appendCodePoint(point)
            index += Character.charCount(point)
        }
    }.trimStart { it.isWhitespace() || it == '.' }.trimEnd { it.isWhitespace() || it == '.' }
    if (clean.utf8Size() <= MAX_FILE_NAME_BYTES) return clean.ifEmpty { "file" }
    val extension = clean.substring(clean.lastIndexOf('.').coerceAtLeast(0))
        .takeIf { it.length < clean.length && it.utf8Size() <= MAX_EXTENSION_BYTES }.orEmpty()
    val stem = clean.removeSuffix(extension).cutToUtf8(MAX_FILE_NAME_BYTES - extension.utf8Size())
    return (stem + extension).trimEnd { it.isWhitespace() || it == '.' }
}

/** The longest start of this text that takes at most [bytes] bytes, never splitting a character. */
fun String.cutToUtf8(bytes: Int): String {
    var used = 0
    var end = 0
    while (end < length) {
        val point = codePointAt(end)
        used += utf8Size(point)
        if (used > bytes) break
        end += Character.charCount(point)
    }
    return substring(0, end)
}

fun String.utf8Size(): Int {
    var size = 0
    var index = 0
    while (index < length) {
        val point = codePointAt(index)
        size += utf8Size(point)
        index += Character.charCount(point)
    }
    return size
}

private const val MAX_FILE_NAME_BYTES = 200
private const val MAX_EXTENSION_BYTES = 20

private fun utf8Size(point: Int): Int = when (point) {
    in 0..0x7f -> 1
    in 0x80..0x7ff -> 2
    in 0x800..0xffff -> 3
    else -> 4
}

private fun isControl(point: Int): Boolean = when (Character.getType(point)) {
    CONTROL.toInt(), FORMAT.toInt(), Character.SURROGATE.toInt() -> true
    else -> false
}
