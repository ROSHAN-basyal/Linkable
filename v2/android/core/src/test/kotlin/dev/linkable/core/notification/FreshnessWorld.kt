package dev.linkable.core.notification

private const val SECOND = 1_000L
private const val MINUTE = 60 * SECOND
private const val HOUR = 60 * MINUTE

/** Something that happens in a [FreshnessWorld]. */
internal sealed interface Step {
    data class Text(val key: String, val text: String, val shownAgo: Long = 0, val eligible: Boolean = true) : Step
    data class Chat(val key: String, val text: String, val writtenAgo: Long = 0) : Step
    data class Line(val key: String, val text: String) : Step
    data class Child(val key: String, val text: String) : Step
    data class Summary(val text: String) : Step

    /** The app posts the same again, or Android repeats its old call. */
    data class Repeat(val key: String, val oldCall: Boolean = false) : Step
    data class Remove(val key: String) : Step
    data class Pass(val seconds: Long) : Step
    data class SetClock(val seconds: Long) : Step
    data class Policy(val on: Boolean, val blocked: Set<String> = emptySet()) : Step
    data class Permit(val on: Boolean) : Step
    data object Connect : Step

    /** [heard]: what was written last still reached the PC, only its answers did not reach us. */
    data class Disconnect(val heard: Boolean = false) : Step
    data object Detach : Step
    data object Attach : Step
    data class Write(val count: Int = 1) : Step
    data object Answers : Step
    data object Save : Step
    data class Die(val reboot: Boolean = false) : Step
}

/** Something that the user would notice. */
internal class Wrong(val what: String, val detail: String) : Exception("$what: $detail")

/**
 * A phone, the rules under test, and a PC that treats repeated posts like the real one. It knows what is really there
 * and since when, also when the rules cannot see it, and judges only what comes out at the end. So it does not share the
 * reasoning of the rules. Where nobody could know the truth, for example after a crash, both outcomes are accepted.
 */
internal class FreshnessWorld {
    /** A time that never jumps and never starts again. */
    private var time = 1_000 * HOUR
    private var wallOffset = 1_800_000_000_000L
    private var startedAt = 0L
    private var starts = 1
    private val now get() = NotificationTime(time + wallOffset, time - startedAt)

    private class Id(val key: String, val kind: Char, vararg val parts: Any) {
        override fun equals(other: Any?) = other is Id && key == other.key && kind == other.kind && parts.contentEquals(other.parts)
        override fun hashCode() = key.hashCode() * 31 + parts.contentHashCode()
        override fun toString() = "$key/$kind/${parts.joinToString("/")}"
    }

    /** Content during one uninterrupted stay on the phone. */
    private val digests = ContentDigests(SALT)

    private fun Id.hash() = when (kind) {
        'm' -> digests.message(key, parts[0] as Long, "Mom", parts[1] as String)
        'l' -> digests.line(key, parts[0] as String, parts[1] as Int + 1)
        else -> digests.text(key, "Title", parts[0] as String)
    }

    private inner class Stay(val id: Id, val text: String, val notice: NotificationNotice, val before: Stay?) {
        val hash = id.hash()
        val since = time
        val callAge = now.wall - notice.postedAt
        var lastPost = time - callAge.coerceAtLeast(0)
        var until: Long? = null
        val seenComing = listening

        /** The version of it that the rules know, if any. */
        var known = notice.takeIf { listening }
        val oldCall get() = callAge != 0L

        /** Since when the PC could not hear of it, and the longest such time during this stay. */
        var gap = 0L
        var clockChanged = false
        var died = false
        val cameWhileStarting = restarting

        /** The user or a rule said no while it was here. */
        var refused = false
        var displayed = false
        var acknowledged = false

        /** Rule 4 for the versions that carried it. If they differ, both ways are right. */
        var looksOld = false
        var looksNew = false
        var looksAncient = false
        var looksRecent = false

        val pause = when (id.kind) { 't' -> 2 * MINUTE; 'l' -> 12 * HOUR; else -> Long.MAX_VALUE }
        val absent = before?.until?.let { since - it }

        /** Only the same again (rule 3): what was there before is known to the PC, or will never be told. */
        val repeats: Boolean get() = before != null && checkNotNull(absent) < pause &&
            (before.acknowledged || before.displayed || before.refused || before.looksAncient || before.repeats)

        /** The same, and the rules have no excuse. A crash is one, because it takes some of the memory. */
        val surelyRepeats: Boolean get() = !died && (seenComing || lastPost == since) && before != null && !before.died && checkNotNull(absent) < pause &&
            (before.acknowledged || before.refused || before.surelyRepeats)

        /** Whether the rules could know for how long it had been away. */
        val absenceIsKnown = before == null || before.leaveSeen && listening && !oldCall && !before.died
        var leaveSeen = false

        /** It left and came back unseen, so to the rules it has been there all the time. */
        val seemsToHaveStayed get() = before != null && !before.leaveSeen
    }

    private class Wire(val message: NotificationDelivery, val stays: List<Stay>) {
        var heard = false
    }

    private val phone = LinkedHashMap<String, NotificationNotice>()
    private val stays = LinkedHashMap<Id, Stay>()
    private val past = HashMap<Id, Stay>()

    /** As far as the rules can know. */
    private val children = HashSet<String>()
    private var childSeenAt = Long.MIN_VALUE / 2

    private var rules = newRules()
    private var stored = NotificationHistory()
    private var listening = true
    private var connected = false
    private var baselineSaved = false
    private var baseline = true
    private var blindSince: Long? = 0
    private var on = true
    private var blocked = emptySet<String>()
    private var permitted = true

    private val wire = ArrayDeque<Wire>()
    private val handled = HashMap<String, Pair<String, String>>()
    private val shown = HashSet<String>()
    private var forgotShown = false

    /** Nobody can tell when something came that is found later. */
    private var clockChangedUnseen = false

    /** The app has not been connected since it was started. */
    private var restarting = false
    private var startupConnectedAt: Long? = null

    init {
        rules.snapshot(emptyList())
    }

    private fun newRules() = NotificationFreshness({ now }, SALT, "own", "start $starts")

    fun run(step: Step) {
        when (step) {
            is Step.Text -> post(notice(step.key, step.text, shownAt = (now.wall - step.shownAgo * SECOND).takeIf { step.shownAgo > 0 }, eligible = step.eligible))
            is Step.Chat -> post(notice(step.key, "", messages = phone[step.key]?.messages.orEmpty().takeLast(3) +
                NoticeMessage(now.wall - step.writtenAgo * SECOND, "Mom", step.text)))
            is Step.Line -> post(notice(step.key, "", lines = (phone[step.key]?.lines.orEmpty() + step.text).takeLast(3)))
            is Step.Child -> post(notice(step.key, step.text, group = "g"))
            is Step.Summary -> post(notice("summary", step.text, group = "g", summary = true))
            is Step.Repeat -> repeat(step)
            is Step.Remove -> remove(step.key)
            is Step.Pass -> time += step.seconds * SECOND
            is Step.SetClock -> {
                wallOffset += step.seconds * SECOND
                (stays.values + past.values).forEach { it.clockChanged = true }
                clockChangedUnseen = !listening
            }
            is Step.Policy -> {
                on = step.on
                blocked = step.blocked
                rules.setPolicy(on, blocked)
                noteRefusals()
            }
            is Step.Permit -> {
                permitted = step.on
                if (connected) rules.setPermitted(permitted)
                // The PC takes its popups away by itself.
                if (!permitted) {
                    wire.forEach(::hear)
                    shown.clear()
                }
                noteRefusals()
            }
            Step.Connect -> connect()
            is Step.Disconnect -> disconnect(step.heard)
            Step.Detach -> if (listening) {
                listening = false
                if (blindSince == null) blindSince = time
                rules.listenerLost()
            }
            Step.Attach -> attach()
            is Step.Write -> repeat(step.count) { write() }
            Step.Answers -> answers()
            Step.Save -> save()
            is Step.Die -> die(step.reboot)
        }
    }

    // The phone

    private fun notice(
        key: String, text: String, shownAt: Long? = null, messages: List<NoticeMessage>? = null, lines: List<String>? = null,
        group: String? = null, summary: Boolean = false, eligible: Boolean = true,
    ) = NotificationNotice(
        key, packageOf(key), "App", "Title", now.wall, shownAt, text, lines, messages,
        group = group, groupSummary = summary, eligible = eligible,
    )

    private fun packageOf(key: String) = when (key) { "own" -> "own"; "b" -> "other"; else -> "mail" }

    private val lastCalls = HashMap<String, NotificationNotice>()

    private fun repeat(step: Step.Repeat) {
        val last = lastCalls[step.key] ?: return
        post(if (step.oldCall) last else with(last) {
            NotificationNotice(key, packageName, app, title, now.wall, shownAt, text, lines, messages, group = group, groupSummary = groupSummary, eligible = eligible)
        })
    }

    private fun contents(notice: NotificationNotice): List<Pair<Id, String>> {
        val messages = notice.messages
        val lines = notice.lines
        return when {
            messages != null -> messages.filter { it.text.isNotBlank() }.map { Id(notice.key, 'm', it.time, it.text) to it.text }
            lines != null -> lines.filter(String::isNotBlank).let { all ->
                all.mapIndexed { index, line -> Id(notice.key, 'l', line, all.take(index).count { it == line }) to line }
            }
            notice.text.isBlank() -> emptyList()
            else -> listOf(Id(notice.key, 't', notice.text) to notice.text)
        }.distinctBy { it.first }
    }

    private fun post(notice: NotificationNotice) {
        lastCalls[notice.key] = notice
        phone.remove(notice.key)
        phone[notice.key] = notice
        val contents = contents(notice)
        stays.keys.filter { id -> id.key == notice.key && contents.none { it.first == id } }.forEach(::leave)
        for ((id, text) in contents) {
            val stay = stays.getOrPut(id) { Stay(id, text, notice, past.remove(id)) }
            if (stay.known == null) stay.lastPost = time - (now.wall - notice.postedAt).coerceAtLeast(0)
            if (listening) stay.known = notice
            val written = notice.messages?.firstOrNull { Id(notice.key, 'm', it.time, it.text) == id }?.time
            if (listOfNotNull(notice.shownAt, written).any { notice.postedAt - it > 2 * MINUTE }) stay.looksOld = true else stay.looksNew = true
            if (written != null && notice.postedAt - written >= 12 * HOUR) stay.looksAncient = true else stay.looksRecent = true
        }
        if (listening && notice.isChild()) children += notice.key
        noteRefusals()
        if (listening) rules.posted(notice)
    }

    private fun remove(key: String) {
        val notice = phone.remove(key) ?: return
        if (listening && children.remove(key)) childSeenAt = time
        stays.keys.filter { it.key == key }.forEach(::leave)
        if (listening) rules.removed(key)
    }

    private fun leave(id: Id) {
        val stay = stays.remove(id) ?: return
        stay.until = time
        stay.leaveSeen = listening
        past[id] = stay
    }

    private fun NotificationNotice.isChild() = group != null && !groupSummary

    private fun childrenAround() = children.isNotEmpty() || time - childSeenAt < 2 * MINUTE

    private fun allowed(notice: NotificationNotice) = on && notice.eligible && notice.packageName !in blocked && notice.packageName != "own" &&
        !(notice.groupSummary && childrenAround())

    /** What the rules have seen while it was not wanted stays away for good. */
    private fun noteRefusals() {
        for (stay in stays.values) {
            val notice = stay.known ?: continue
            if (!allowed(notice) || connected && !permitted) stay.refused = true
        }
    }

    private fun attach() {
        rules.snapshot(phone.values.toList())
        listening = true
        stays.values.forEach { it.known = phone.getValue(it.id.key) }
        if (children.retainAll(phone.keys)) childSeenAt = time
        children += phone.values.filter { it.isChild() }.map { it.key }
        noteRefusals()
        restored()
    }

    // The connection

    private fun connect() {
        if (connected) return
        if (restarting && startupConnectedAt == null) startupConnectedAt = time
        rules.connect("pc", stored, permitted)
        connected = true
        restored()
    }

    private fun restored() {
        if (!listening || !connected) return
        val gap = blindSince?.let { time - it } ?: 0
        blindSince = null
        for (stay in stays.values) {
            val recentAtStartup = restarting && !stay.died && stay.seenComing && !stay.oldCall &&
                startupConnectedAt?.let { it - stay.since in 0 until MINUTE } == true
            // What is on its way was sent before the listener was away.
            if (stay !in onTheWire() && !recentAtStartup) stay.gap = maxOf(stay.gap, gap)
            if (clockChangedUnseen && !stay.seenComing) stay.clockChanged = true
            // Of what it did not see coming, the phone only tells when it was posted last.
            val age = time - if (stay.seenComing) stay.since else stay.lastPost
            val ageIsKnown = stay.seenComing || !stay.clockChanged && !stay.seemsToHaveStayed && stay.callAge >= 0
            if (baseline || age >= 12 * HOUR && ageIsKnown) stay.refused = true
        }
        clockChangedUnseen = false
        restarting = false
        baseline = false
        noteRefusals()
    }

    private fun disconnect(heard: Boolean) {
        if (!connected) return
        connected = false
        if (blindSince == null) blindSince = time
        if (heard) while (wire.isNotEmpty()) hear(wire.removeFirst())
        wire.clear()
        rules.disconnect()
    }

    private fun save() {
        stored = NotificationHistory.decode((rules.history() ?: return).encode())
        baselineSaved = !baseline
    }

    private fun die(reboot: Boolean) {
        disconnect(heard = false)
        if (reboot) {
            startedAt = time - 5 * SECOND
            starts++
        }
        listening = false
        children.clear()
        childSeenAt = Long.MIN_VALUE / 2
        rules = newRules()
        rules.setPolicy(on, blocked)
        baseline = !baselineSaved
        forgotShown = true
        (stays.values + past.values).forEach { it.died = true }
        restarting = true
        startupConnectedAt = null
    }

    private fun write() {
        val message = rules.next()
        if (message == null) {
            val check = rules.nextCheck()
            if (check != null && check <= now.elapsed) throw Wrong("busy loop", "next check at $check, now ${now.elapsed}")
            return
        }
        if (message !is NotificationDelivery.Post) {
            wire += Wire(message, emptyList())
            return
        }
        val texts = message.text.split('\n')
        val sent = message.hashes.mapNotNull { hash -> stays.values.firstOrNull { it.hash == hash } }
        if (sent.map { it.text } != texts) throw Wrong("wrong content", "$texts instead of ${sent.map { it.text }}")
        for (stay in sent) {
            val why = when {
                stay.acknowledged && !stay.died -> "was acknowledged"
                stay in onTheWire() -> "is on its way"
                stay.refused && !stay.died -> "was refused"
                !stay.looksRecent -> "is history"
                else -> continue
            }
            throw Wrong("sent although it should not be", "${stay.id} $why")
        }
        if (!allowed(message.notice) || !permitted) throw Wrong("sent although it is not allowed", message.notice.key)
        for (stay in sent) check(stay, message.popup)
        wire += Wire(message, sent)
    }

    private fun onTheWire() = wire.flatMap { it.stays }

    private fun check(stay: Stay, popup: Boolean) {
        val age = time - stay.since
        if (stay.surelyRepeats) {
            throw Wrong("sent again", "${stay.id} was away for ${stay.absent} ms only")
        }
        if (stay.seemsToHaveStayed || stay.repeats) return
        if (popup) {
            val why = when {
                stay.gap >= MINUTE -> "came or waited during a gap of ${stay.gap} ms"
                age >= 2 * MINUTE -> "is $age ms old"
                !stay.looksNew -> "shows an old time"
                stay.callAge >= 2 * MINUTE && !stay.clockChanged -> "is an old call"
                else -> return
            }
            throw Wrong("old popup", "${stay.id} $why")
        }
        val certain = !stay.died && !stay.cameWhileStarting && !stay.clockChanged && !stay.looksOld && !stay.oldCall && stay.gap < MINUTE && age < 2 * MINUTE - SECOND
        if (certain) throw Wrong("quiet although new", "${stay.id} after $age ms, gap ${stay.gap}")
    }

    // The PC

    private fun hear(wire: Wire) {
        if (wire.heard) return
        wire.heard = true
        when (val message = wire.message) {
            is NotificationDelivery.Remove -> {
                handled.remove(message.key)
                shown.remove(message.key)
            }
            is NotificationDelivery.Post -> {
                val content = message.notice.title to message.text
                // The real PC ignores what it has just shown.
                val ignored = handled.put(message.notice.key, content) == content
                if (!ignored) wire.stays.forEach { it.displayed = true }
                if (!ignored) shown += message.notice.key
            }
        }
    }

    private fun answers() {
        while (wire.isNotEmpty()) {
            val next = wire.removeFirst()
            hear(next)
            next.stays.forEach { it.acknowledged = true }
            (next.message as? NotificationDelivery.Post)?.let { rules.acknowledge(it.seq) }
        }
    }

    /** Everything works again and nobody forbids anything. What is on the phone now must be on the PC, or have a reason. */
    fun settleDown() {
        for (step in listOf(Step.Policy(true), Step.Permit(true), Step.Attach, Step.Connect)) run(step)
        repeat(3) {
            repeat(60) {
                run(Step.Write())
                run(Step.Answers)
            }
            run(Step.Pass(2))
        }
        for (stay in stays.values) {
            if (stay.displayed || stay.refused || stay.looksAncient || stay.repeats || !stay.absenceIsKnown) continue
            // Nobody knows when it came if the clock was changed, or what had been known if the app has crashed.
            if (stay.died && (stay.before != null || stay.clockChanged) || stay.clockChanged && !stay.seenComing || stay.oldCall) continue
            throw Wrong("lost", "${stay.id} came ${time - stay.since} ms ago, absent before: ${stay.absent}")
        }
        val stuck = shown.filterNot(phone::containsKey)
        if (stuck.isNotEmpty() && !forgotShown) throw Wrong("still shown", "$stuck")
    }

    private companion object {
        val SALT = ByteArray(32)
    }
}
