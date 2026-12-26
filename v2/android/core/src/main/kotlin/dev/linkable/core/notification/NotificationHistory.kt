package dev.linkable.core.notification

/**
 * What one PC has been told, for use after a restart of the app. Contains salted hashes only.
 * [initialized] is false until the first connection after pairing has taken stock.
 *
 * The times in [seen] are elapsed times of the start of the phone that [boot] names. The wall clock at [savedAt] is only
 * needed after the phone was restarted, so that nobody who changes the clock makes old content new.
 */
class NotificationHistory(
    val initialized: Boolean = false,
    val seen: Map<String, LastSeen> = emptyMap(),
    val savedAt: NotificationTime = NotificationTime(0, 0),
    val boot: String = "",
) {
    /** The times as elapsed times of today. */
    internal fun seenAsOf(now: NotificationTime, boot: String): Map<String, LastSeen> {
        val shift = if (isFrom(boot)) 0 else now.elapsed - (now.wall - savedAt.wall).coerceAtLeast(0) - savedAt.elapsed
        return seen.mapValues { (_, last) -> last.copy(at = (last.at + shift).coerceAtMost(now.elapsed)) }
    }

    internal fun isFrom(boot: String): Boolean = boot.isNotEmpty() && boot == this.boot

    fun encode(): String = buildString {
        appendLine(VERSION)
        appendLine(if (initialized) "ready" else "new")
        append(savedAt.wall).append(' ').append(savedAt.elapsed).append(' ').appendLine(boot)
        for ((hash, last) in seen) append(hash).append(if (last.here) " here " else " left ").appendLine(last.at)
    }

    companion object {
        private const val VERSION = "linkable-seen-2"

        /** Anything unreadable counts as "nothing known", which sends nothing old. */
        fun decode(text: String): NotificationHistory {
            val lines = text.lines()
            if (lines.size < 3 || lines[0] != VERSION) return NotificationHistory()
            val saved = lines[2].split(' ', limit = 3)
            val wall = saved[0].toLongOrNull()
            val elapsed = saved.getOrNull(1)?.toLongOrNull()
            if (wall == null || elapsed == null) return NotificationHistory()
            val seen = LinkedHashMap<String, LastSeen>()
            for (line in lines.drop(3)) {
                val parts = line.split(' ')
                val at = parts.getOrNull(2)?.toLongOrNull() ?: continue
                if (parts.size == 3 && ContentDigests.isDigest(parts[0])) seen[parts[0]] = LastSeen(at, parts[1] == "here")
            }
            return NotificationHistory(lines[1] == "ready", seen, NotificationTime(wall, elapsed), saved.getOrNull(2).orEmpty())
        }
    }
}
