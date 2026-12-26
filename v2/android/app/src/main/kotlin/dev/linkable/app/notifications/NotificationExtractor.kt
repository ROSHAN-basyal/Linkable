package dev.linkable.app.notifications

import android.app.Notification
import android.app.NotificationManager
import android.app.Person
import android.content.Context
import android.content.pm.ApplicationInfo
import android.os.Bundle
import android.os.Parcelable
import android.service.notification.StatusBarNotification
import dev.linkable.core.notification.NoticeMessage
import dev.linkable.core.notification.NotificationNotice

/** Reads the parts of a notification that matter for the PC. Everything in it was written by some other app. */
internal class NotificationExtractor(private val context: Context) {
    fun extract(ranked: RankedPost): ExtractedNotice? {
        val post = ranked.post
        // The PC refuses longer keys, and closes the connection.
        if (post.packageName == context.packageName || post.key.length > MAX_KEY) return null
        return try {
            read(post, ranked.importance)
        } catch (_: RuntimeException) {
            // Extras can contain classes that only the other app has.
            null
        }
    }

    private fun read(post: StatusBarNotification, importance: Int): ExtractedNotice {
        val notification = post.notification
        val extras = notification.extras
        val conversation = extras.text(Notification.EXTRA_CONVERSATION_TITLE, MAX_LABEL)
        val title = conversation ?: extras.text(Notification.EXTRA_TITLE_BIG, MAX_LABEL)
            ?: extras.text(Notification.EXTRA_TITLE, MAX_LABEL).orEmpty()
        val messages = messages(extras)
        val eligible = importance >= NotificationManager.IMPORTANCE_DEFAULT && !post.isOngoing &&
            notification.flags and Notification.FLAG_FOREGROUND_SERVICE == 0 &&
            notification.category !in EXCLUDED_CATEGORIES && !showsProgress(extras) &&
            !extras.containsKey(Notification.EXTRA_MEDIA_SESSION)
        val thread = notification.shortcutId ?: title
        val reply = if (eligible) ReplyTarget.find(notification, post.packageName, post.key, thread) else null
        val info = applicationInfo(extras)
        val notice = NotificationNotice(
            key = post.key,
            packageName = post.packageName,
            app = label(post.packageName, info),
            title = title,
            postedAt = post.postTime,
            shownAt = notification.`when`.takeIf { it > 0 && extras.getBoolean(Notification.EXTRA_SHOW_WHEN) },
            text = extras.text(Notification.EXTRA_BIG_TEXT, MAX_BODY) ?: extras.text(Notification.EXTRA_TEXT, MAX_BODY).orEmpty(),
            lines = lines(extras),
            messages = messages,
            conversation = conversation,
            groupConversation = extras.getBoolean(Notification.EXTRA_IS_GROUP_CONVERSATION, conversation != null),
            group = post.groupKey.takeIf { post.isGroup },
            groupSummary = notification.flags and Notification.FLAG_GROUP_SUMMARY != 0,
            eligible = eligible,
            replyAction = reply?.id,
        )
        return ExtractedNotice(notice, reply, info)
    }

    /** What others wrote. Null when the notification is not a conversation. */
    private fun messages(extras: Bundle): List<NoticeMessage>? {
        val bundles = extras.parcelables(Notification.EXTRA_MESSAGES) ?: return null
        val user = extras.parcelable(Notification.EXTRA_MESSAGING_PERSON) as? Person
        val all = bundles.filterIsInstance<Bundle>().map(::message).takeLast(MAX_MESSAGES)
        // After a reply the user's own words appear in the list. They are no news to the user.
        val received = all.filterNot { it.isFrom(user) }
        // Some apps never name a sender. Then the plain text has to do.
        if (all.isNotEmpty() && received.isEmpty() && all.none { it.sender != null }) return null
        return received.mapNotNull { message ->
            val text = message.text?.cut(MAX_BODY)?.takeUnless(String::isBlank) ?: return@mapNotNull null
            NoticeMessage(message.time, message.sender?.name?.cut(MAX_LABEL).orEmpty(), text)
        }
    }

    private class Message(val text: CharSequence?, val time: Long, val sender: Person?)

    /** Android can read these itself only since version 11. */
    private fun message(bundle: Bundle) = Message(
        bundle.getCharSequence("text"), bundle.getLong("time"),
        bundle.parcelable("sender_person") as? Person ?: bundle.getCharSequence("sender")?.let { Person.Builder().setName(it).build() },
    )

    private fun Message.isFrom(user: Person?): Boolean {
        // MessagingStyle leaves out the sender for the user's own messages.
        val sender = sender ?: return true
        if (user == null) return false
        if (sender.key != null || user.key != null) return sender.key == user.key
        return sender.uri == user.uri && sender.name?.toString() == user.name?.toString()
    }

    private fun lines(extras: Bundle): List<String>? = extras.getCharSequenceArray(Notification.EXTRA_TEXT_LINES)
        ?.takeLast(MAX_MESSAGES)?.mapNotNull { it?.cut(MAX_BODY)?.takeUnless(String::isBlank) }?.ifEmpty { null }

    private fun showsProgress(extras: Bundle): Boolean = extras.getInt(Notification.EXTRA_PROGRESS_MAX) > 0 ||
        extras.getBoolean(Notification.EXTRA_PROGRESS_INDETERMINATE)

    private fun label(packageName: String, info: ApplicationInfo?): String {
        val packages = context.packageManager
        val label = try {
            packages.getApplicationLabel(packages.getApplicationInfo(packageName, 0))
        } catch (_: Exception) {
            // Android may hide the app from us, but the notification brings its description along.
            info?.let { runCatching { packages.getApplicationLabel(it) }.getOrNull() } ?: packageName
        }
        return label.cut(MAX_LABEL)
    }

    private fun applicationInfo(extras: Bundle): ApplicationInfo? =
        extras.parcelable("android.appInfo") as? ApplicationInfo

    private fun Bundle.text(key: String, limit: Int): String? = getCharSequence(key)?.cut(limit)?.takeUnless(String::isBlank)

    @Suppress("DEPRECATION") // The typed variants of Android 13 crash on some devices when the type does not match.
    private fun Bundle.parcelable(key: String): Parcelable? = getParcelable(key)

    @Suppress("DEPRECATION")
    private fun Bundle.parcelables(key: String): Array<Parcelable>? = getParcelableArray(key)

    private fun CharSequence.cut(limit: Int): String {
        var end = minOf(length, limit)
        if (end in 1..<length && Character.isHighSurrogate(this[end - 1])) end--
        return subSequence(0, end).toString()
    }

    private companion object {
        const val MAX_KEY = 1024
        const val MAX_LABEL = 256
        const val MAX_BODY = 4096
        const val MAX_MESSAGES = 32
        val EXCLUDED_CATEGORIES = setOf(
            Notification.CATEGORY_PROGRESS, Notification.CATEGORY_TRANSPORT, Notification.CATEGORY_SERVICE,
            Notification.CATEGORY_SYSTEM,
        )
    }
}

internal class ExtractedNotice(val notice: NotificationNotice, val reply: ReplyTarget?, val info: ApplicationInfo?)
