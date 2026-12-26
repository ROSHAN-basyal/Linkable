package dev.linkable.core.notification

import dev.linkable.core.notification.PhoneContents.Companion.OLD
import dev.linkable.core.protocol.cutToUtf8
import dev.linkable.core.protocol.utf8Size

/**
 * Decides what the PC hears about notifications (docs/PROTOCOL.md 3.3). Pure and single-threaded: the caller reports
 * what happens on the phone and on the connection, and takes one message at a time out of [next] when it is about to
 * write it. Nothing counts as sent before that, and policy and age are looked at in that very moment.
 *
 * Every piece of content (a chat message, a line, a text) is in one of these states for the PC:
 * unknown, offered (wants to be sent, or was sent and is not acknowledged), or seen.
 */
class NotificationFreshness(
    private val clock: NotificationClock,
    salt: ByteArray,
    private val ownPackage: String,
    /** Names this start of the phone; times of the monotonic clock mean nothing after the next one. */
    private val boot: String = "",
    private val seenLimit: Int = 2048,
    private val keyLimit: Int = 512,
) {
    private val digests = ContentDigests(salt)
    private val phone = PhoneContents(digests, seenLimit, ::contentLeft)

    private var enabled = true
    private var blocked = emptySet<String>()
    private var link: PcMemory? = null
    private var sequence = 0L
    private var hasConnected = false

    init {
        require(seenLimit > 0 && keyLimit > 0)
    }

    /** The PC whose [history] this is. */
    val pcId: String? get() = link?.pcId

    /** Changes when [history] is worth saving again. */
    val historyVersion: Long get() = link?.let { it.seen.version + if (it.initialized) 1 else 0 } ?: 0

    // The connection

    /** [history] is only used when this PC is not the one from before. */
    fun connect(pcId: String, history: NotificationHistory, permitted: Boolean) {
        val now = clock.now()
        val current = link?.takeIf { it.pcId == pcId } ?: PcMemory(pcId, history, now, boot, seenLimit).also { link = it }
        if (current.connected) lose(current, now)
        if (!hasConnected) current.firstAppConnectionAt = now.elapsed
        hasConnected = true
        current.connected = true
        setPermitted(permitted)
        if (phone.listening) reconcile(current, now)
    }

    fun disconnect() {
        link?.takeIf { it.connected }?.let { lose(it, clock.now()) }
    }

    private fun lose(link: PcMemory, now: NotificationTime) {
        link.connected = false
        link.firstAppConnectionAt = null
        if (phone.listening) link.blindSince = now
        link.inFlight.clear()
        // Rule 7: sent but not acknowledged is the same as not sent.
        link.offers.values.removeAll { !phone.isHere(it.item.hash) }
        link.offers.values.forEach { it.seq = null }
        link.gone += link.withdrawn.keys
        link.withdrawn.clear()
    }

    /** The PC was unpaired or paired again. */
    fun forget(pcId: String) {
        if (link?.pcId == pcId) link = null
    }

    fun history(): NotificationHistory? = link?.let {
        val now = clock.now()
        NotificationHistory(it.initialized, it.seen.toMap(now.elapsed), now, boot)
    }

    fun acknowledge(seq: Long) {
        val current = link?.takeIf { it.connected } ?: return
        val now = clock.now()
        val sent = current.inFlight.remove(seq) ?: return
        current.withdrawn.values.removeAll { it < seq }
        // For the time after a restart of the app, see wouldBeIgnored.
        current.seen.add(sent.digest, leftAt = now.elapsed)
        sent.hashes.filter { current.offers[it]?.seq == seq }.forEach { settle(current, it, now) }
    }

    // What the user and the PC allow

    fun setPolicy(enabled: Boolean, blocked: Set<String>) {
        this.enabled = enabled
        this.blocked = blocked.toSet()
        val now = clock.now()
        for (entry in phone.entries.filterNot { allowed(it.notice) }) {
            refuse(entry, now)
            link?.takeIf { it.onPc.remove(entry.notice.key) }?.gone?.put(entry.notice.key)
        }
    }

    /** For good. Later on it is old, so switching on again starts with what comes then. */
    private fun refuse(entry: Entry, now: NotificationTime) = entry.items.forEach { item ->
        item.unwanted = true
        link?.let { settle(it, item.hash, now) }
    }

    fun setPermitted(permitted: Boolean) {
        val current = link?.takeIf { it.connected } ?: return
        current.permitted = permitted
        if (permitted) return
        val now = clock.now()
        phone.entries.forEach { entry -> entry.items.forEach { settle(current, it.hash, now) } }
        current.gone.clear()
    }

    // What happens on the phone

    /** The complete list, once listening starts or starts again. */
    fun snapshot(notices: Iterable<NotificationNotice>) {
        listenerLost()
        val now = clock.now()
        // Before anything changes: what the PC shows is decided by what was there.
        val shown = phone.entries.filter { mayBeOnPc(it, now) }.mapTo(HashSet()) { it.notice.key }
        phone.snapshot(notices.filter(::concernsUs), now).forEach { dismissed(it, it.notice.key in shown) }
        phone.entries.filterNot { wanted(it.notice, now) }.forEach { refuse(it, now) }
        link?.takeIf { it.connected }?.let { reconcile(it, now) }
    }

    fun listenerLost() {
        if (!phone.listening) return
        val now = clock.now()
        phone.lost(now)
        link?.takeIf { it.connected }?.let { it.blindSince = now }
    }

    fun posted(notice: NotificationNotice) {
        if (!concernsUs(notice)) return
        val now = clock.now()
        val entry = phone.posted(notice, now)
        phone.summariesAbove(notice).forEach { refuse(it, now) }
        // Also what is still waiting: it was not wanted at this moment, whether or not we got around to sending it.
        if (!wanted(notice, now)) refuse(entry, now)
        link?.takeIf { it.connected && phone.listening }?.let { judge(it, entry, now) }
    }

    fun removed(key: String) {
        val now = clock.now()
        val entry = phone[key] ?: return
        val shown = mayBeOnPc(entry, now)
        if (phone.removed(key, now) != null) dismissed(entry, shown)
    }

    private fun concernsUs(notice: NotificationNotice) = notice.packageName != ownPackage && notice.key.isNotEmpty()

    /** After a restart of the app only the memory tells that the PC may still show it. */
    private fun mayBeOnPc(entry: Entry, now: NotificationTime): Boolean {
        val current = link ?: return false
        return entry.notice.key in current.onPc || sendable(current, entry.notice, now) && entry.items.any { it.hash in current.seen }
    }

    private fun dismissed(entry: Entry, shown: Boolean) {
        val key = entry.notice.key
        val current = link ?: return
        current.waiting.remove(key)
        current.onPc.remove(key)
        if (shown) current.gone.put(key)
    }

    /** Called by [phone]. What was not even written is as good as never offered; what was written waits for its answer. */
    private fun contentLeft(hash: String) {
        val current = link ?: return
        phone.leftAt(hash)?.let { current.seen.left(hash, it) }
        if (current.offers[hash]?.seq == null) current.offers.remove(hash)
    }

    fun canReply(key: String, action: String): Boolean {
        val current = link?.takeIf { it.connected && it.permitted } ?: return false
        val notice = phone[key]?.notice ?: return false
        return phone.listening && notice.replyAction == action && sendable(current, notice, clock.now())
    }

    // Decisions

    /** Rule 3. What the PC knows is new again only after it had left the phone for long enough. */
    private fun isNews(link: PcMemory, item: Item): Boolean {
        val offer = link.offers[item.hash] ?: return item.hash !in link.seen || isBack(link, item)
        return offer.item !== item && item.wasAway()
    }

    private fun isBack(link: PcMemory, item: Item): Boolean {
        if (link.seen.isHere(item.hash)) return false
        val last = link.seen.lastSeen(item.hash) ?: return false
        val pause = ContentDigests.newAgainAfter(item.hash) ?: return false
        val arrival = item.arrival
        val appeared = arrival.appeared ?: return false
        if (arrival.atFirstLook && (last.here || !link.clockIsReliable)) return false
        // It was there when the memory was saved. Unless it came after that, it has been there all the time.
        if (last.here && appeared <= last.at) return false
        val left = maxOf(last.at, item.leftBefore ?: Long.MIN_VALUE, phone.firstLook.takeIf { last.here } ?: Long.MIN_VALUE)
        return appeared - left >= pause
    }

    /** Something came in while everything was connected. */
    private fun judge(link: PcMemory, entry: Entry, now: NotificationTime) {
        val notice = entry.notice
        for (item in entry.items) when {
            !isNews(link, item) -> link.seen.keep(item.hash)
            item.unwanted || !link.permitted || isHistory(notice, item) -> settle(link, item.hash, now)
            else -> offer(link, entry, item, popup = isPopup(notice, item))
        }
    }

    /** Listening and connected again: decide about everything that happened in between. */
    private fun reconcile(link: PcMemory, now: NotificationTime) {
        val since = link.blindSince
        val shortGap = since != null && now.elapsed - since.elapsed in 0 until SHORT_GAP
        phone.firstLook?.let { link.seen.settleAbsent(it, phone::isHere) }
        for (entry in phone.entries) {
            val notice = entry.notice
            for (item in entry.items) {
                val offer = link.offers[item.hash]
                // If it left and came back at once it is still the same. That it was sent before does not mean that it arrived.
                val earlier = offer?.takeIf { it.item === item || !item.wasAway() }
                // Written on this very connection: the answer is still to come, and a second copy would be one too many.
                if (earlier?.seq != null) continue
                if (offer == null && !isNews(link, item)) {
                    link.seen.keep(item.hash)
                    continue
                }
                val expired = now.elapsed - item.arrival.elapsed >= MAX_AGE || isHistory(notice, item)
                if (!link.initialized || expired || item.unwanted || !link.permitted) {
                    settle(link, item.hash, now)
                    continue
                }
                val startupPopup = item.arrival.observed && link.firstAppConnectionAt?.let {
                    it - item.arrival.elapsed in 0 until SHORT_GAP && isPopup(notice, item)
                } == true
                offer(link, entry, item, popup = startupPopup || shortGap && (earlier?.popup ?: isPopup(notice, item)))
            }
        }
        link.initialized = true
        link.blindSince = null
        link.firstAppConnectionAt = null
    }

    private fun offer(link: PcMemory, entry: Entry, item: Item, popup: Boolean) {
        link.seen.forget(item.hash)
        link.offers.remove(item.hash)
        // Many apps post the summary just before its first child. Wait a moment for that child.
        val mayGetChildren = entry.notice.groupSummary && entry.notice.group != null
        link.offers[item.hash] = Offer(item, popup, notBefore = if (mayGetChildren) item.arrival.elapsed + CHILD_WAIT else 0)
        link.waiting.add(entry.notice.key)
    }

    private fun settle(link: PcMemory, hash: String, now: NotificationTime) {
        link.offers.remove(hash)
        link.seen.add(hash, leftAt = if (phone.isHere(hash)) null else phone.leftAt(hash) ?: now.elapsed)
    }

    /** Rule 4, for the notification as a whole and for each message in it. */
    private fun isPopup(notice: NotificationNotice, item: Item): Boolean =
        item.arrival.justCame && listOfNotNull(notice.shownAt, item.time).none { notice.postedAt - it > OLD }

    /** A chat that lists yesterday's messages below the new one does not make them missed messages. */
    private fun isHistory(notice: NotificationNotice, item: Item): Boolean =
        item.time != null && notice.postedAt - item.time >= MAX_AGE

    private fun allowed(notice: NotificationNotice): Boolean = enabled && notice.packageName !in blocked

    /** Rule 5 and everything the user or the PC has switched off. */
    private fun sendable(link: PcMemory, notice: NotificationNotice, now: NotificationTime): Boolean =
        link.permitted && wanted(notice, now)

    private fun wanted(notice: NotificationNotice, now: NotificationTime): Boolean =
        allowed(notice) && notice.eligible && !(notice.groupSummary && phone.hasChildren(notice, now))

    // Sending

    private fun writable(): PcMemory? = link?.takeIf { it.connected && it.initialized && it.permitted && phone.listening }

    /**
     * The elapsed time at which [next] may have something that it does not have now, or null. While the listener is out or
     * the PC is away nothing can become ready by waiting.
     */
    fun nextCheck(): Long? {
        val current = writable() ?: return null
        val now = clock.now()
        if (current.isFull(now)) return current.pending(now).minOf { it.at } + PcMemory.ACK_LIMIT
        return current.waiting.flatMap { unsent(current, it) }.map { it.notBefore }.filter { it > now.elapsed }.minOrNull()
    }

    /** The next message for the PC, to be written now. The caller comes back until this returns null. */
    fun next(): NotificationDelivery? {
        val now = clock.now()
        val current = writable() ?: return null
        current.gone.firstOrNull()?.let { return withdraw(current, it) }
        if (current.isFull(now)) return null
        current.waiting.removeAll { unsent(current, it).isEmpty() }
        while (true) {
            val ready = current.waiting.associateWith { key -> unsent(current, key).filter { it.notBefore <= now.elapsed } }
                .filterValues { it.isNotEmpty() }
            // What just happened goes before what was missed.
            val key = ready.keys.firstOrNull { key -> ready.getValue(key).any { isStillPopup(key, it, now) } } ?: ready.keys.firstOrNull() ?: return null
            val offers = ready.getValue(key)
            val entry = phone[key] ?: return null
            if (!wanted(entry.notice, now)) {
                refuse(entry, now)
                continue
            }
            // Quiet content first: on the PC a later quiet post would take the popup away again.
            val (popups, quiet) = offers.partition { isStillPopup(key, it, now) }
            val batch = quiet.ifEmpty { popups }
            val text = joined(batch.map { it.item.text })
            val digest = digests.post(key, entry.notice.title, text)
            if (wouldBeIgnored(current, key, digest, batch)) return withdraw(current, key)
            val seq = ++sequence
            batch.forEach { it.seq = seq }
            val hashes = batch.map { it.item.hash }
            current.inFlight[seq] = Sent(hashes, digest, now.elapsed)
            if (current.inFlight.size > seenLimit) current.inFlight.remove(current.inFlight.keys.first())
            current.onPc.put(key)
            current.lastPosts.put(key, LastPost(digest, hashes.toSet()))
            return NotificationDelivery.Post(seq, entry.notice, text, popup = quiet.isEmpty(), hashes)
        }
    }

    /**
     * The PC ignores a post that says the same as the one before, because it may be the same one again (rule 7). When
     * somebody really writes "ok" twice, it has to be told to forget the first.
     */
    private fun wouldBeIgnored(link: PcMemory, key: String, digest: String, batch: List<Offer>): Boolean {
        // Not known: from before the app was started. What is offered now was not acknowledged then, but these words were.
        if (key !in link.lastPosts) return digest in link.seen
        val last = link.lastPosts[key] ?: return false
        return last.digest == digest && batch.none { it.item.hash in last.hashes && !it.item.wasAway() }
    }

    private fun withdraw(link: PcMemory, key: String): NotificationDelivery.Remove {
        link.gone.remove(key)
        link.onPc.remove(key)
        link.withdrawn.put(key, sequence)
        link.lastPosts.put(key, null)
        return NotificationDelivery.Remove(key)
    }

    private fun unsent(link: PcMemory, key: String): List<Offer> =
        phone[key]?.items.orEmpty().mapNotNull { item -> link.offers[item.hash]?.takeIf { it.seq == null } }

    /** After two minutes of waiting for the connection it is no longer worth interrupting anybody. */
    private fun isStillPopup(key: String, offer: Offer, now: NotificationTime): Boolean =
        offer.popup && now.elapsed - offer.item.arrival.elapsed < OLD && phone[key]?.let { isPopup(it.notice, offer.item) } == true

    /** The PC shows the first [MAX_TEXT] bytes. When there is more, the newest lines matter most. */
    private fun joined(texts: List<String>): String {
        val kept = ArrayDeque<String>()
        var size = 0
        for (text in texts.asReversed()) {
            size += text.utf8Size() + 1
            if (size > MAX_TEXT && kept.isNotEmpty()) break
            kept.addFirst(text)
        }
        return kept.joinToString("\n").cutToUtf8(MAX_TEXT)
    }

    private fun LinkedHashSet<String>.put(value: String) {
        remove(value)
        add(value)
        if (size > keyLimit) remove(first())
    }

    private fun <V> LinkedHashMap<String, V>.put(key: String, value: V) {
        remove(key)
        this[key] = value
        if (size > keyLimit) remove(keys.first())
    }

    private companion object {
        const val SHORT_GAP = 60_000L
        const val MAX_AGE = 12 * 60 * 60_000L
        const val CHILD_WAIT = 1_500L
        const val MAX_TEXT = 2_000
    }
}
