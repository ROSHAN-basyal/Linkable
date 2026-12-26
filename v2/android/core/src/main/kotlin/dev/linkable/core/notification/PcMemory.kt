package dev.linkable.core.notification

/** Content on its way to the PC. */
internal class Offer(
    val item: Item,
    val popup: Boolean,
    /** Elapsed time. Group summaries wait a moment, see [NotificationFreshness]. */
    val notBefore: Long,
) {
    /** Set while it is written but not acknowledged. */
    var seq: Long? = null
}

/** The last post for a notification key. The PC ignores the next one if it says the same (docs/PROTOCOL.md 3.3, repeated posts). */
internal class LastPost(val digest: String, val hashes: Set<String>)

internal class Sent(val hashes: List<String>, val digest: String, val at: Long)

/** What we know about one PC. Kept while it is away. */
internal class PcMemory(val pcId: String, history: NotificationHistory, now: NotificationTime, boot: String, limit: Int) {
    val seen = SeenContent(history.seenAsOf(now, boot), limit)
    var initialized = history.initialized
    var connected = false
    var permitted = false

    /** Whether times of the phone's clock mean something since the app last ran. After a restart of the phone they have to. */
    val clockIsReliable = !history.isFrom(boot) || with(PhoneContents) { history.savedAt.isSteadyUntil(now) }

    /** Since when new notifications could not go straight to this PC. Null: right now they can, or never could. */
    var blindSince: NotificationTime? = null
    var firstAppConnectionAt: Long? = null

    /** By content. */
    val offers = LinkedHashMap<String, Offer>()
    val inFlight = LinkedHashMap<Long, Sent>()

    /** Notification keys with content that is not written yet. */
    val waiting = LinkedHashSet<String>()

    /** Keys the PC may be showing, and keys it should stop showing. */
    val onPc = LinkedHashSet<String>()
    val gone = LinkedHashSet<String>()

    /** What was withdrawn after which post. Until a later post is acknowledged nobody knows whether the PC has heard it. */
    val withdrawn = LinkedHashMap<String, Long>()

    /** By key, since the app was started. Null: the PC has forgotten it. */
    val lastPosts = LinkedHashMap<String, LastPost?>()

    /** An acknowledgement that is late no longer holds up the rest; without it the post is repeated after a reconnect. */
    fun pending(now: NotificationTime): List<Sent> = inFlight.values.filter { now.elapsed - it.at < ACK_LIMIT }

    fun isFull(now: NotificationTime): Boolean = pending(now).size >= MAX_IN_FLIGHT

    internal companion object {
        /** The PC gives up on a connection with more than 16 answers waiting to be written. */
        const val MAX_IN_FLIGHT = 8
        const val ACK_LIMIT = 20_000L
    }
}
