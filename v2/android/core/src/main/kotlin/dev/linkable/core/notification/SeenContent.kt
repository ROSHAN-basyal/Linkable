package dev.linkable.core.notification

/**
 * What a PC already knows, and when each piece was last on the phone. Times are elapsed times.
 *
 * The oldest entries make room for new ones, but never what is on the phone now: it would look new at its next update.
 */
internal class SeenContent(restored: Map<String, LastSeen>, private val limit: Int) {
    /** Null means that it is on the phone right now, and has been judged to be nothing new. */
    private val entries = LinkedHashMap<String, LastSeen?>(restored)

    /** Grows whenever there is something new to save. */
    var version = 0L
        private set

    operator fun contains(hash: String): Boolean = hash in entries

    fun isHere(hash: String): Boolean = hash in entries && entries[hash] == null

    fun lastSeen(hash: String): LastSeen? = entries[hash]

    /** The PC knows it from now on. [leftAt] is null if it is still on the phone. */
    fun add(hash: String, leftAt: Long?) = put(hash, leftAt?.let { LastSeen(it, here = false) })

    /** It is on the phone and still nothing new. */
    fun keep(hash: String) {
        if (hash in entries) put(hash, null)
    }

    fun left(hash: String, at: Long) {
        if (hash in entries) put(hash, LastSeen(at, here = false))
    }

    fun forget(hash: String) {
        if (hash !in entries) return
        entries.remove(hash)
        version++
    }

    /** What was there when the app was stopped and is not there now has left at some time in between, at the latest at [firstLook]. */
    fun settleAbsent(firstLook: Long, isHere: (String) -> Boolean) {
        val gone = entries.filter { (hash, last) -> last?.here == true && !isHere(hash) }
        for ((hash, last) in gone) put(hash, LastSeen(maxOf(firstLook, last?.at ?: firstLook), here = false))
    }

    fun toMap(now: Long): Map<String, LastSeen> = entries.mapValues { it.value ?: LastSeen(now, here = true) }

    private fun put(hash: String, last: LastSeen?) {
        if (hash !in entries || entries[hash] != last) version++
        entries.remove(hash)
        entries[hash] = last
        if (entries.size > limit) {
            val oldest = entries.entries.firstOrNull { it.value != null } ?: return
            entries.remove(oldest.key)
        }
    }
}

/** Content was on the phone at this time, or had just left it. */
data class LastSeen(val at: Long, val here: Boolean)
