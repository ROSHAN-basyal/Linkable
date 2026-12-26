package dev.linkable.core.notification

import kotlin.math.abs

/** A piece of content on the phone. It stays the same object for as long as the content stays there. */
internal class Item(
    val hash: String,
    val text: String,
    /** When a chat message was written. */
    val time: Long?,
    val arrival: Arrival,
    /** What became of the same content the last time, if we saw it leave. */
    before: Gone?,
) {
    val leftBefore: Long? = before?.at

    /** The user or rule 5 kept it from every PC while it was here. That does not change when it is allowed later. */
    var unwanted: Boolean = before != null && before.unwanted && !wasAway()

    /** We saw it leave and come back, with enough time in between to be news again (rule 3). */
    fun wasAway(): Boolean {
        val pause = ContentDigests.newAgainAfter(hash) ?: return false
        return (arrival.appeared ?: return false) - (leftBefore ?: return false) >= pause
    }
}

internal class Gone(val at: Long, val unwanted: Boolean)

/** How content came onto the phone. Elapsed times. */
internal class Arrival(
    /** For its age: seen by us as it happened, or worked out from the phone's clock. */
    val elapsed: Long,
    /** It came when Android said so, or while we were not listening. The others are old ones that Android shows again. */
    val justCame: Boolean,
    /** Null when the clock was changed, so that nobody can tell. */
    val appeared: Long?,
    /** It was there when this app started to look, and maybe long before. */
    val atFirstLook: Boolean = false,
    /** The listener saw it arrive, rather than finding it in a snapshot. */
    val observed: Boolean = false,
)

internal class Entry(val notice: NotificationNotice, val items: List<Item>)

/**
 * What is on the phone now, taken apart into content, and when content left it. This does not depend on any PC.
 * [onLeft] is called for each piece of content that is not there any more.
 */
internal class PhoneContents(
    private val digests: ContentDigests,
    private val memoryLimit: Int,
    private val onLeft: (hash: String) -> Unit,
) {
    /** In the order of posting. Android limits how many there can be. */
    private val active = LinkedHashMap<String, Entry>()
    private val here = HashSet<String>()
    private val left = LinkedHashMap<String, Gone>()
    private val groups = LinkedHashMap<String, Group>()

    /** When this app first saw the complete list. */
    var firstLook: Long? = null
        private set
    var listening = false
        private set
    private var lastLook: NotificationTime? = null

    val entries: Collection<Entry> get() = active.values
    operator fun get(key: String): Entry? = active[key]
    fun isHere(hash: String): Boolean = hash in here
    fun leftAt(hash: String): Long? = left[hash]?.at

    /** The complete list. Returns what is gone since the last one. */
    fun snapshot(notices: List<NotificationNotice>, now: NotificationTime): List<Entry> {
        val present = notices.mapTo(HashSet()) { it.key }
        val gone = active.values.filterNot { it.notice.key in present }
        gone.forEach { take(it, now) }
        for (notice in notices) {
            // The order of the list is the order of posting.
            put(notice, now, foundLater(notice, now))
        }
        if (firstLook == null) firstLook = now.elapsed
        listening = true
        lastLook = null
        return gone
    }

    fun lost(now: NotificationTime) {
        listening = false
        lastLook = now
    }

    fun posted(notice: NotificationNotice, now: NotificationTime): Entry = put(notice, now, seenComing(notice, now))

    fun removed(key: String, now: NotificationTime): Entry? = active[key]?.also { take(it, now) }

    private fun put(notice: NotificationNotice, now: NotificationTime, arrival: Arrival): Entry {
        val old = active.remove(notice.key)
        val earlier = old?.items.orEmpty().associateBy(Item::hash)
        val contents = contents(notice)
        val hashes = contents.mapTo(HashSet(), Content::hash)
        earlier.values.filterNot { it.hash in hashes }.forEach { leave(it, now) }
        val entry = Entry(notice, contents.map { earlier[it.hash] ?: Item(it.hash, it.text, it.time, arrival, left.remove(it.hash)) })
        here += hashes
        active[notice.key] = entry
        val groupBefore = old?.notice?.childGroup()
        val group = notice.childGroup()
        if (groupBefore != null && groupBefore != group) childLeft(groupBefore, notice.key, now)
        if (group != null) groups.getOrPut(group, ::Group).children += notice.key
        return entry
    }

    private fun take(entry: Entry, now: NotificationTime) {
        active.remove(entry.notice.key)
        entry.items.forEach { leave(it, now) }
        entry.notice.childGroup()?.let { childLeft(it, entry.notice.key, now) }
    }

    private fun leave(item: Item, now: NotificationTime) {
        here.remove(item.hash)
        left.remove(item.hash)
        left[item.hash] = Gone(now.elapsed, item.unwanted)
        if (left.size > memoryLimit) left.remove(left.keys.first())
        onLeft(item.hash)
    }

    // When something came

    private fun seenComing(notice: NotificationNotice, now: NotificationTime): Arrival {
        val age = now.wall - notice.postedAt
        // Android also repeats old ones, for example when a paused app is switched on again.
        if (listening && age in -CLOCK_SLOP until OLD) {
            return Arrival(now.elapsed, justCame = true, appeared = now.elapsed, observed = true)
        }
        val posted = now.elapsed - age.coerceAtLeast(0)
        return Arrival(posted, justCame = false, appeared = posted.takeIf { age >= -CLOCK_SLOP })
    }

    private fun foundLater(notice: NotificationNotice, now: NotificationTime): Arrival {
        val age = now.wall - notice.postedAt
        val posted = now.elapsed - age.coerceAtLeast(0)
        val since = lastLook
        val steadyClock = age >= -CLOCK_SLOP && (since == null || since.isSteadyUntil(now))
        val sinceLastLook = since != null && steadyClock && notice.postedAt >= since.wall
        return Arrival(posted, sinceLastLook, posted.takeIf { steadyClock }, atFirstLook = firstLook == null)
    }

    // Groups

    private class Group {
        val children = HashSet<String>()
        var emptySince = 0L
    }

    /**
     * While a group has children, its summary only repeats what they say. Many apps post it again when the last child
     * goes, and by then it is old, so the group counts for a while longer.
     */
    fun hasChildren(notice: NotificationNotice, now: NotificationTime): Boolean {
        val group = groups[notice.groupName() ?: return false] ?: return false
        return group.children.isNotEmpty() || now.elapsed - group.emptySince < OLD
    }

    private fun childLeft(name: String, key: String, now: NotificationTime) {
        val group = groups[name] ?: return
        if (group.children.remove(key) && group.children.isEmpty()) group.emptySince = now.elapsed
        groups.values.removeAll { it.children.isEmpty() && now.elapsed - it.emptySince >= OLD }
    }

    fun summariesAbove(child: NotificationNotice): List<Entry> {
        val group = child.childGroup() ?: return emptyList()
        return active.values.filter { it.notice.groupSummary && it.notice.groupName() == group }
    }

    private fun NotificationNotice.groupName(): String? = group?.let { "$packageName\n$it" }
    private fun NotificationNotice.childGroup(): String? = groupName().takeUnless { groupSummary }

    // Taking apart

    private class Content(val hash: String, val text: String, val time: Long?)

    /** Splits a notification into the pieces that can be new or old on their own. */
    private fun contents(notice: NotificationNotice): List<Content> {
        val key = notice.key
        val messages = notice.messages
        val lines = notice.lines
        val contents = when {
            messages != null -> messages.filterNot { it.text.isBlank() }.map {
                val text = if (notice.groupConversation && it.sender.isNotBlank()) "${it.sender}: ${it.text}" else it.text
                Content(digests.message(key, it.time, it.sender, it.text), text, it.time.takeIf { time -> time > 0 })
            }
            // Mail and chat apps list one line per message and count them in the title. Only the added line is new. Two
            // equal lines are two messages, so they are told apart by counting.
            lines != null -> {
                val counts = HashMap<String, Int>()
                lines.filterNot(String::isBlank).map { Content(digests.line(key, it, counts.merge(it, 1, Int::plus) ?: 1), it, null) }
            }
            notice.text.isBlank() -> emptyList()
            else -> listOf(Content(digests.text(key, notice.title, notice.text), notice.text, null))
        }
        return contents.distinctBy(Content::hash)
    }

    internal companion object {
        const val OLD = 120_000L
        private const val CLOCK_SLOP = 2_000L

        /** Whether the wall clock ran evenly in between, so that times of the phone can be compared. */
        fun NotificationTime.isSteadyUntil(now: NotificationTime): Boolean =
            abs((now.wall - wall) - (now.elapsed - elapsed)) <= CLOCK_SLOP
    }
}
