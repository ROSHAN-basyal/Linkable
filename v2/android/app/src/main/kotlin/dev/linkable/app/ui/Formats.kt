package dev.linkable.app.ui

import java.util.Locale

/** Sizes the way Android itself writes them: decimal units, one digit only where it helps. */
object Formats {
    private val units = listOf("B", "kB", "MB", "GB", "TB")

    fun size(bytes: Long, locale: Locale): String {
        val unit = unitFor(bytes)
        return "${amount(bytes, unit, locale)} ${units[unit]}"
    }

    /** "12 of 48 MB": both numbers in the unit of the whole. [join] is the translated "%1$s of %2$s". */
    fun progress(done: Long, total: Long, locale: Locale, join: (String, String) -> String): String {
        val unit = unitFor(total)
        return join(amount(done.coerceIn(0, total), unit, locale), size(total, locale))
    }

    fun percent(done: Long, total: Long?): Float? =
        if (total == null || total <= 0) null else (done.toFloat() / total).coerceIn(0f, 1f)

    /** Whole seconds left, or null while the speed says nothing useful. */
    fun secondsLeft(done: Long, total: Long?, bytesPerSecond: Long?): Long? {
        if (total == null || bytesPerSecond == null || bytesPerSecond <= 0) return null
        val left = (total - done).coerceAtLeast(0)
        return (left + bytesPerSecond - 1) / bytesPerSecond
    }

    private fun unitFor(bytes: Long): Int {
        var unit = 0
        var rest = bytes.coerceAtLeast(0).toDouble()
        while (rest >= 999.5 && unit < units.lastIndex) {
            rest /= 1000
            unit++
        }
        return unit
    }

    private fun amount(bytes: Long, unit: Int, locale: Locale): String {
        var value = bytes.coerceAtLeast(0).toDouble()
        repeat(unit) { value /= 1000 }
        val digits = if (unit >= 2 && value > 0 && value < 9.95) 1 else 0
        return String.format(locale, "%.${digits}f", value)
    }
}
