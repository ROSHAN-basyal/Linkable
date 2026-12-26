package dev.linkable.core.notification

/** Both values are from the phone. A wall-clock change cannot change the elapsed time of an observed event. */
data class NotificationTime(val wall: Long, val elapsed: Long)

fun interface NotificationClock {
    fun now(): NotificationTime
}

class NoticeMessage(val time: Long, val sender: String, val text: String)

/** One Android notification as it looks right now. Its content is in [messages], else in [lines], else in [text]. */
class NotificationNotice(
    val key: String,
    val packageName: String,
    val app: String,
    val title: String,
    /** When Android received this version of it. */
    val postedAt: Long,
    /** The time the notification itself shows, if it shows one. */
    val shownAt: Long? = null,
    val text: String = "",
    val lines: List<String>? = null,
    val messages: List<NoticeMessage>? = null,
    val conversation: String? = null,
    val groupConversation: Boolean = false,
    val group: String? = null,
    val groupSummary: Boolean = false,
    /** False for everything that rule 5 excludes by its kind. */
    val eligible: Boolean = true,
    val replyAction: String? = null,
)

sealed interface NotificationDelivery {
    class Post(
        val seq: Long, val notice: NotificationNotice, val text: String, val popup: Boolean, internal val hashes: List<String>,
    ) : NotificationDelivery

    class Remove(val key: String) : NotificationDelivery
}
