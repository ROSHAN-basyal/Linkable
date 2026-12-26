package dev.linkable.app.notifications

import android.content.Context
import android.os.SystemClock
import android.provider.Settings
import android.util.Base64
import dev.linkable.core.notification.NotificationDelivery
import dev.linkable.core.notification.NotificationFreshness
import dev.linkable.core.notification.NotificationTime
import dev.linkable.core.protocol.IconsHave
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.NotifAck
import dev.linkable.core.protocol.NotifPost
import dev.linkable.core.protocol.NotifRemove
import dev.linkable.core.protocol.NotifReply
import dev.linkable.core.protocol.NotifReplyResult
import dev.linkable.core.protocol.Perms
import dev.linkable.core.protocol.Terms
import dev.linkable.core.session.ControlSender
import dev.linkable.core.session.Sending
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

/**
 * Between Android's notification listener, the freshness rules and the PC.
 *
 * All state belongs to one [lane]. Nothing is queued as a finished message: whoever writes to the PC asks the rules for
 * the next message in that moment. So a blocked app is silent at once, and what was not written counts as not sent.
 */
internal class PhoneNotifications(
    private val context: Context,
    private val preferences: NotificationPreferences,
    io: CoroutineDispatcher = Dispatchers.IO,
    private val clock: () -> NotificationTime = { NotificationTime(System.currentTimeMillis(), SystemClock.elapsedRealtime()) },
) {
    private val lane = io.limitedParallelism(1)
    private val scope = CoroutineScope(SupervisorJob() + lane)
    private val store = NotificationHistoryStore(context)
    private val extractor = NotificationExtractor(context)
    private val icons = NotificationIcons(context)
    private val rules by lazy {
        NotificationFreshness({ clock() }, store.salt, context.packageName, startOfPhone()).also(::applyPolicy)
    }

    private val events = Channel<Event>(EVENT_QUEUE)
    private val source = AtomicReference<LinkableNotificationListener?>()
    private val missedEvents = AtomicBoolean()

    /** What the rules do not need but a message or a reply does, by notification key. */
    private val extras = LinkedHashMap<String, ExtractedNotice>()
    private var session: Session? = null
    private var checkJob: Job? = null
    private var saveJob: Job? = null
    private var savedVersion: Long? = null

    init {
        scope.launch {
            for (event in events) {
                if (missedEvents.getAndSet(false)) startOver() else handle(event)
                changed()
            }
        }
    }

    // From Android's listener, on the main thread

    fun listenerAttached(listener: LinkableNotificationListener) {
        source.set(listener)
        submit(Event.Attached(listener))
    }

    fun listenerDetached(listener: LinkableNotificationListener) {
        if (source.compareAndSet(listener, null)) submit(Event.Detached)
    }

    fun notificationPosted(listener: LinkableNotificationListener, post: RankedPost) {
        if (source.get() === listener) submit(Event.Posted(post))
    }

    fun notificationRemoved(listener: LinkableNotificationListener, key: String) {
        if (source.get() === listener) submit(Event.Removed(key))
    }

    private fun submit(event: Event) {
        // The queue is full, so the lane has something to do and will see this. It then looks at the whole list again.
        if (events.trySend(event).isFailure) missedEvents.set(true)
    }

    private fun startOver() {
        while (events.tryReceive().isSuccess) {
            // The list that Android gives us now contains the outcome of all these.
        }
        rules.listenerLost()
        source.get()?.let(::takeStock)
    }

    private fun handle(event: Event) {
        when (event) {
            is Event.Attached -> if (source.get() === event.listener) takeStock(event.listener)
            Event.Detached -> rules.listenerLost()
            is Event.Posted -> {
                val extracted = extractor.extract(event.post)
                if (extracted == null) {
                    // It took the place of what we knew under this key.
                    removed(event.post.post.key)
                } else {
                    remember(extracted)
                    rules.posted(extracted.notice)
                }
            }
            is Event.Removed -> removed(event.key)
        }
    }

    private fun takeStock(listener: LinkableNotificationListener) {
        val posts = listener.snapshot()
        if (posts == null) {
            rules.listenerLost()
            return
        }
        icons.clear()
        extras.clear()
        val extracted = posts.mapNotNull(extractor::extract)
        extracted.forEach(::remember)
        rules.snapshot(extracted.map { it.notice })
    }

    private fun remember(extracted: ExtractedNotice) {
        val notice = extracted.notice
        extras.remove(notice.key)
        extras[notice.key] = extracted
        if (extras.size > MAX_EXTRAS) extras.remove(extras.keys.first())
        val hasContent = notice.text.isNotBlank() || !notice.lines.isNullOrEmpty() || !notice.messages.isNullOrEmpty()
        if (notice.eligible && !notice.groupSummary && hasContent) preferences.remember(notice.packageName, notice.app)
    }

    private fun removed(key: String) {
        extras.remove(key)
        rules.removed(key)
    }

    // From the user

    fun policyChanged() {
        scope.launch {
            applyPolicy(rules)
            changed()
        }
    }

    private fun applyPolicy(rules: NotificationFreshness) = rules.setPolicy(preferences.settings.value.on, preferences.blocked())

    // From the control connection

    suspend fun connected(pcId: String, sender: ControlSender) = withContext(lane) {
        endSession()
        session = Session(pcId, sender)
    }

    suspend fun disconnected() = withContext(lane) { endSession() }

    /** The PC was unpaired or paired again. */
    suspend fun forget(pcId: String) = withContext(lane) {
        rules.forget(pcId)
        store.forget(pcId)
    }

    suspend fun received(message: Message) = withContext(lane) {
        val session = session ?: return@withContext
        when (message) {
            is Perms -> {
                session.permitted = message.notifications
                if (session.started) rules.setPermitted(message.notifications)
            }
            is IconsHave -> {
                session.knownIcons += message.hashes.asSequence().filter { it.length == 64 }.take(MAX_ICON_HASHES)
                start(session)
            }
            // The PC sends it after its icons, so if there were none until now there will not be any.
            is Terms -> start(session)
            is NotifAck -> rules.acknowledge(message.seq)
            is NotifReply -> if (session.results.size < MAX_RESULTS) session.results += reply(session, message)
            else -> return@withContext
        }
        changed()
    }

    private fun start(session: Session) {
        val permitted = session.permitted
        if (session.started || permitted == null) return
        session.started = true
        if (rules.pcId != session.pcId) {
            save()
            savedVersion = null
        }
        rules.connect(session.pcId, store.load(session.pcId), permitted)
    }

    private fun endSession() {
        val ended = session ?: return
        session = null
        ended.writer.cancel()
        if (!ended.started) return
        rules.disconnect()
        saveJob?.cancel()
        save()
    }

    private fun reply(session: Session, message: NotifReply): NotifReplyResult {
        val target = extras[message.key]?.reply?.takeIf { it.id == message.action }
        val valid = session.started && session.permitted == true && source.get() != null &&
            message.text.isNotBlank() && message.text.length <= MAX_REPLY && rules.canReply(message.key, message.action)
        val sent = valid && target?.send(context, message.text) == true
        return NotifReplyResult(message.req, sent, if (sent) null else "unavailable")
    }

    // To the PC

    private inner class Session(val pcId: String, private val sender: ControlSender) {
        val knownIcons = LinkedHashSet<String>()
        val results = ArrayDeque<NotifReplyResult>()
        val wake = Channel<Unit>(Channel.CONFLATED)
        var permitted: Boolean? = null
        var started = false

        /** One message at a time, and each is chosen when it is its turn to be written. */
        val writer = scope.launch {
            for (signal in wake) {
                do {
                    val sending = sender.sendNext { next(this@Session) }
                    if (sending == Sending.ConnectionLost) return@launch
                } while (sending == Sending.Sent)
            }
        }
    }

    private fun next(session: Session): Message? {
        if (session !== this.session || session.permitted != true) return null
        session.results.removeFirstOrNull()?.let { return it }
        if (!session.started) return null
        return when (val delivery = rules.next()) {
            null -> {
                scheduleCheck()
                null
            }
            is NotificationDelivery.Remove -> NotifRemove(delivery.key)
            is NotificationDelivery.Post -> post(session, delivery)
        }
    }

    private fun post(session: Session, delivery: NotificationDelivery.Post): NotifPost {
        val notice = delivery.notice
        val icon = icons.get(notice.packageName, extras[notice.key]?.info)
        val isNew = icon != null && session.knownIcons.size < MAX_ICON_HASHES * 2 && session.knownIcons.add(icon.hash)
        return NotifPost(
            seq = delivery.seq,
            key = notice.key,
            app = notice.app,
            packageName = notice.packageName,
            title = notice.title,
            conversation = notice.conversation,
            text = delivery.text,
            time = notice.postedAt.coerceAtLeast(0),
            popup = delivery.popup,
            reply = notice.replyAction,
            icon = icon?.hash,
            iconPng = icon?.takeIf { isNew }?.let { Base64.encodeToString(it.png, Base64.NO_WRAP) },
        )
    }

    /** After everything that may have given the PC something to hear, or us something to save. */
    private fun changed() {
        session?.wake?.trySend(Unit)
        // While the PC is away too: what leaves the phone now decides what is new when it is back.
        if (rules.pcId == null || savedVersion == rules.historyVersion || saveJob?.isActive == true) return
        saveJob = scope.launch {
            delay(SAVE_DELAY)
            save()
        }
    }

    private fun save() {
        val version = rules.historyVersion
        if (version == savedVersion) return
        store.save(rules.pcId ?: return, rules.history() ?: return)
        savedVersion = version
    }

    /** Android counts the starts of the phone. Without the number the wall clock has to do. */
    private fun startOfPhone(): String = Settings.Global.getInt(context.contentResolver, Settings.Global.BOOT_COUNT, 0)
        .takeIf { it > 0 }?.toString().orEmpty()

    private fun scheduleCheck() {
        checkJob?.cancel()
        val at = rules.nextCheck() ?: return
        checkJob = scope.launch {
            delay((at - clock().elapsed).coerceAtLeast(1))
            session?.wake?.trySend(Unit)
        }
    }

    private sealed interface Event {
        class Attached(val listener: LinkableNotificationListener) : Event
        data object Detached : Event
        class Posted(val post: RankedPost) : Event
        class Removed(val key: String) : Event
    }

    private companion object {
        const val EVENT_QUEUE = 128
        const val MAX_EXTRAS = 512
        const val MAX_ICON_HASHES = 1024
        const val MAX_RESULTS = 16
        const val MAX_REPLY = 4096
        const val SAVE_DELAY = 5_000L
    }
}
