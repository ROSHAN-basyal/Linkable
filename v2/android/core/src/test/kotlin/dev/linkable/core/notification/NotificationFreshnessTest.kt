package dev.linkable.core.notification

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Each test tells a story from docs/PROTOCOL.md 3.3. A leading "!" marks a popup. */
class NotificationFreshnessTest {
    private var wall = 1_800_000_000_000L
    private var elapsed = 5_000_000L
    private val engine = engine()

    private fun engine(boot: String = "first start") =
        NotificationFreshness({ NotificationTime(wall, elapsed) }, ByteArray(32) { 7 }, "dev.linkable", boot)

    private fun pass(millis: Long) {
        wall += millis
        elapsed += millis
    }

    /** Everything the engine wants to write now. Posts are acknowledged unless told otherwise. */
    private fun NotificationFreshness.sent(acknowledge: Boolean = true): List<String> = buildList {
        while (true) {
            when (val delivery = next() ?: break) {
                is NotificationDelivery.Post -> {
                    add((if (delivery.popup) "!" else "") + "${delivery.notice.key}: ${delivery.text}")
                    if (acknowledge) acknowledge(delivery.seq)
                }
                is NotificationDelivery.Remove -> add("-${delivery.key}")
            }
        }
    }

    private fun text(
        key: String, text: String, title: String = "Title", app: String = "mail", shownAt: Long? = null,
        postedAt: Long = wall, group: String? = null, summary: Boolean = false, eligible: Boolean = true,
    ) = NotificationNotice(
        key, app, app, title, postedAt, shownAt, text, group = group, groupSummary = summary, eligible = eligible,
    )

    private fun lines(key: String, vararg lines: String, title: String = "Inbox") =
        NotificationNotice(key, "mail", "Mail", title, wall, lines = lines.toList())

    private class M(val time: Long, val text: String, val sender: String = "Mom")

    private fun chat(key: String, vararg messages: M, group: Boolean = false, postedAt: Long = wall, reply: String? = null) =
        NotificationNotice(
            key, "chat", "Chat", "Mom", postedAt, messages = messages.map { NoticeMessage(it.time, it.sender, it.text) },
            conversation = if (group) "Family" else null, groupConversation = group, replyAction = reply,
        )

    /** Paired some time ago, connected, nothing on the phone. */
    private fun NotificationFreshness.running(vararg notices: NotificationNotice): NotificationFreshness {
        snapshot(notices.toList())
        connect("pc", NotificationHistory(initialized = true), permitted = true)
        return this
    }

    private fun NotificationFreshness.reconnect() = connect("pc", NotificationHistory(), permitted = true)

    // Rule 1: baseline

    @Test fun firstConnectionAfterPairingSendsNothingThatWasThere() {
        engine.snapshot(listOf(text("a", "old"), chat("b", M(wall, "hi"))))
        engine.connect("pc", NotificationHistory(), permitted = true)
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("a", "new"))
        assertEquals(listOf("!a: new"), engine.sent())
    }

    @Test fun afterALongAbsenceMissedOnesComeQuietly() {
        engine.running()
        engine.disconnect()
        pass(61_000)
        engine.posted(text("a", "missed"))
        engine.reconnect()
        assertEquals(listOf("a: missed"), engine.sent())
    }

    @Test fun whatIsOlderThanTwelveHoursIsNeverSent() {
        engine.running()
        engine.disconnect()
        engine.posted(text("a", "missed"))
        pass(12 * 3_600_000L)
        engine.posted(text("b", "later"))
        engine.reconnect()
        assertEquals(listOf("b: later"), engine.sent())
    }

    @Test fun aRestartedAppSendsOnlyWhatThePcDoesNotKnowAndQuietly() {
        engine.running()
        engine.posted(text("a", "known"))
        assertEquals(listOf("!a: known"), engine.sent())
        val saved = NotificationHistory.decode(engine.history()?.encode().orEmpty())
        val restarted = engine()
        restarted.connect("pc", saved, permitted = true)
        restarted.snapshot(listOf(text("a", "known"), text("b", "unknown")))
        assertEquals(listOf("b: unknown"), restarted.sent())
    }

    @Test fun aDamagedHistoryCountsAsAFirstConnection() {
        for (broken in listOf("", "x", "linkable-seen-1\nready", "linkable-seen-2\nready", "linkable-seen-2\nready?\n1 2 a\nabc def")) {
            assertFalse(NotificationHistory.decode(broken).initialized)
        }
    }

    // Rule 2: short gap

    @Test fun onFirstConnectionOnlyRecentArrivalsSeenByTheListenerPopUp() {
        val old = text("old", "already here")
        engine.snapshot(listOf(old))
        val edge = text("edge", "exactly a minute ago")
        engine.posted(edge)
        pass(1)
        val fresh = text("fresh", "saw it arrive")
        engine.posted(fresh)
        engine.listenerLost()
        pass(59_999)
        engine.snapshot(listOf(old, edge, fresh, text("found", "found in snapshot")))
        engine.connect("pc", NotificationHistory(initialized = true), permitted = true)
        assertEquals(
            listOf("!fresh: saw it arrive", "old: already here", "edge: exactly a minute ago", "found: found in snapshot"),
            engine.sent(),
        )
    }

    @Test fun arrivedDuringAShortGapIsAPopup() {
        engine.running(text("old", "was there"))
        assertEquals(listOf("old: was there"), engine.sent())
        engine.disconnect()
        pass(20_000)
        engine.posted(text("a", "in the gap"))
        pass(39_000)
        engine.reconnect()
        assertEquals(listOf("!a: in the gap"), engine.sent())
    }

    @Test fun gapLengthIgnoresTheWallClock() {
        engine.running()
        engine.disconnect()
        engine.posted(text("a", "one"))
        elapsed += 30_000
        wall += 7_200_000
        engine.reconnect()
        assertEquals(listOf("!a: one"), engine.sent())
        engine.disconnect()
        engine.posted(text("a", "two"))
        elapsed += 90_000
        wall -= 7_200_000
        engine.reconnect()
        assertEquals(listOf("a: two"), engine.sent())
    }

    // Rule 3: only new content

    @Test fun aGrowingChatSendsOnlyTheNewMessage() {
        engine.running()
        val one = M(wall, "one")
        engine.posted(chat("c", one))
        assertEquals(listOf("!c: one"), engine.sent())
        pass(5_000)
        val two = M(wall, "two")
        engine.posted(chat("c", one, two))
        engine.posted(chat("c", one, two))
        assertEquals(listOf("!c: two"), engine.sent())
        engine.posted(chat("c", two))
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun severalNewMessagesComeTogetherWithTheirSenders() {
        engine.running()
        engine.posted(chat("c", M(wall, "dinner?", "Ann"), M(wall, "yes", "Bob"), group = true))
        assertEquals(listOf("!c: Ann: dinner?\nBob: yes"), engine.sent())
    }

    @Test fun equalMessagesInTwoChatsAreBothSent() {
        engine.running()
        engine.posted(chat("c1", M(wall, "Yes", "Alex")))
        engine.posted(chat("c2", M(wall, "Yes", "Alex")))
        engine.posted(text("t1", "Done"))
        engine.posted(text("t2", "Done"))
        assertEquals(listOf("!c1: Yes", "!c2: Yes", "!t1: Done", "!t2: Done"), engine.sent())
    }

    @Test fun anInboxSendsTheAddedLineAlthoughTheTitleCounts() {
        engine.running()
        engine.posted(lines("i", "Ann: hi", title = "1 new"))
        engine.posted(lines("i", "Ann: hi", "Ann: hi", title = "2 new"))
        engine.posted(lines("i", "Ann: hi", "Ann: hi", "Bob: yo", title = "3 new"))
        assertEquals(listOf("!i: Ann: hi\nAnn: hi\nBob: yo"), engine.sent())
        engine.posted(lines("i", "Ann: hi", "Ann: hi", "Bob: yo", "Cy: ok", title = "4 new"))
        assertEquals(listOf("!i: Cy: ok"), engine.sent())
    }

    @Test fun aSecondMissedCallIsNews() {
        engine.running()
        engine.posted(text("call", "Missed call"))
        assertEquals(listOf("!call: Missed call"), engine.sent())
        // Shown again and again, but it never left.
        pass(11 * 3_600_000L)
        engine.posted(text("call", "Missed call"))
        assertEquals(emptyList<String>(), engine.sent())
        engine.removed("call")
        pass(119_000)
        engine.posted(text("call", "Missed call"))
        assertEquals(listOf("-call"), engine.sent())
        engine.removed("call")
        pass(120_000)
        engine.posted(text("call", "Missed call"))
        assertEquals(listOf("-call", "!call: Missed call"), engine.sent())
    }

    @Test fun aLineOfAListIsNewsAgainAfterHalfADayAndAMessageNever() {
        engine.running()
        val message = M(wall, "hi")
        engine.posted(lines("i", "one", "two"))
        engine.posted(chat("c", message))
        assertEquals(listOf("!i: one\ntwo", "!c: hi"), engine.sent())
        engine.posted(lines("i", "two"))
        engine.removed("c")
        pass(12 * 3_600_000L - 1)
        engine.posted(lines("i", "one", "two"))
        engine.posted(chat("c", message))
        assertEquals(listOf("-c"), engine.sent())
        engine.posted(lines("i", "two"))
        pass(12 * 3_600_000L)
        engine.posted(lines("i", "one", "two"))
        engine.posted(chat("c", message))
        assertEquals(listOf("!i: one"), engine.sent())
    }

    @Test fun changingTheClockMakesNothingNew() {
        engine.running()
        engine.posted(text("a", "known"))
        engine.posted(text("gone", "known too"))
        engine.sent()
        engine.removed("gone")
        engine.sent()
        for (jump in listOf(86_400_000L, -2 * 86_400_000L)) {
            wall += jump
            engine.posted(text("gone", "known too"))
            engine.posted(text("a", "known"))
            engine.removed("gone")
            engine.listenerLost()
            engine.snapshot(listOf(text("a", "known"), text("gone", "known too", postedAt = wall - 200_000)))
            engine.disconnect()
            engine.reconnect()
            engine.removed("gone")
            assertEquals(emptyList<String>(), engine.sent().filterNot { it == "-gone" })
        }
        // The same after a restart of the app, because the phone was not restarted.
        val saved = checkNotNull(engine.history())
        wall += 86_400_000
        val restarted = engine()
        restarted.snapshot(listOf(text("a", "known"), text("gone", "known too")))
        restarted.connect("pc", NotificationHistory.decode(saved.encode()), permitted = true)
        assertEquals(emptyList<String>(), restarted.sent())
    }

    @Test fun afterARestartOfThePhoneTheClockTellsHowLongItWasGone() {
        engine.running()
        engine.posted(text("a", "short"))
        engine.posted(text("b", "long"))
        engine.sent()
        engine.removed("b")
        pass(200_000)
        engine.removed("a")
        val saved = NotificationHistory.decode(checkNotNull(engine.history()).encode())
        wall += 60_000
        elapsed = 20_000
        val restarted = engine("second start")
        restarted.snapshot(listOf(text("a", "short"), text("b", "long")))
        restarted.connect("pc", saved, permitted = true)
        assertEquals(listOf("-b", "b: long"), restarted.sent())
    }

    @Test fun theSameWordsTwiceAreTwoMessages() {
        engine.running()
        engine.posted(chat("c", M(wall, "ok")))
        assertEquals(listOf("!c: ok"), engine.sent())
        pass(5_000)
        // The PC ignores a post that says the same as the last one, so it has to forget that first.
        engine.posted(chat("c", M(wall - 5_000, "ok"), M(wall, "ok")))
        assertEquals(listOf("-c", "!c: ok"), engine.sent(acknowledge = false))
        // Nobody knows what the PC has heard of this.
        engine.disconnect()
        engine.reconnect()
        assertEquals(listOf("-c", "!c: ok"), engine.sent())
        engine.disconnect()
        engine.reconnect()
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun theSameWordsTwiceAreTwoMessagesAcrossARestart() {
        engine.running()
        engine.posted(chat("c", M(wall, "ok")))
        engine.posted(chat("d", M(wall, "yes")))
        engine.sent()
        val saved = checkNotNull(engine.history())
        pass(5_000)
        val restarted = engine()
        restarted.snapshot(listOf(chat("c", M(wall - 5_000, "ok"), M(wall, "ok"))))
        restarted.connect("pc", saved, permitted = true)
        assertEquals(listOf("-c", "c: ok"), restarted.sent())
        restarted.posted(chat("d", M(wall, "yes")))
        restarted.posted(chat("e", M(wall, "yes")))
        assertEquals(listOf("-d", "!d: yes", "!e: yes"), restarted.sent())
    }

    @Test fun aRepeatedPostIsLeftToThePcToIgnore() {
        engine.running()
        engine.posted(text("a", "one"))
        assertEquals(listOf("!a: one"), engine.sent(acknowledge = false))
        engine.disconnect()
        engine.reconnect()
        assertEquals(listOf("!a: one"), engine.sent())
    }

    @Test fun whatWasReplacedBeforeItCouldBeSentIsStillNewLater() {
        engine.running()
        engine.posted(text("a", "one"))
        engine.posted(text("a", "two"))
        engine.removed("a")
        engine.posted(text("a", "one"))
        assertEquals(listOf("!a: one"), engine.sent())
    }

    @Test fun aListenerGapDuringASendDoesNotSendItTwice() {
        engine.running()
        engine.posted(text("a", "one"))
        val post = engine.next() as NotificationDelivery.Post
        engine.listenerLost()
        pass(5_000)
        engine.snapshot(listOf(text("a", "one", postedAt = wall - 5_000)))
        assertEquals(emptyList<String>(), engine.sent())
        engine.acknowledge(post.seq)
        engine.disconnect()
        engine.reconnect()
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun whatIsShownAgainDuringALostSendIsNotForgotten() {
        engine.running()
        engine.posted(text("a", "one"))
        engine.sent(acknowledge = false)
        engine.removed("a")
        engine.posted(text("a", "one"))
        engine.disconnect()
        engine.reconnect()
        assertEquals(listOf("-a", "!a: one"), engine.sent())
    }

    @Test fun aSummaryCountsAgainTwoMinutesAfterItsLastChild() {
        engine.running()
        engine.posted(text("c1", "hello", group = "g"))
        assertEquals(listOf("!c1: hello"), engine.sent())
        engine.posted(text("s", "1 message", group = "g", summary = true))
        engine.removed("c1")
        engine.posted(text("s", "read", group = "g", summary = true))
        pass(119_999)
        engine.posted(text("s", "still just the group", group = "g", summary = true))
        assertEquals(listOf("-c1"), engine.sent())
        pass(1)
        // What was there before stays old. New words are for the user.
        engine.posted(text("s", "still just the group", group = "g", summary = true))
        engine.posted(text("s", "3 new mails", group = "g", summary = true))
        assertEquals(emptyList<String>(), engine.sent())
        pass(1_500)
        assertEquals(listOf("!s: 3 new mails"), engine.sent())
    }

    @Test fun nothingIsCheckedWhileTheListenerIsOut() {
        engine.running()
        engine.posted(text("s", "lonely", group = "g", summary = true))
        engine.listenerLost()
        assertEquals(null, engine.nextCheck())
        pass(10_000)
        assertEquals(null, engine.nextCheck())
        engine.snapshot(listOf(text("s", "lonely", postedAt = wall - 10_000, group = "g", summary = true)))
        assertEquals(listOf("!s: lonely"), engine.sent())
    }

    @Test fun aLateAcknowledgementDoesNotKeepThePhoneAwake() {
        engine.running()
        repeat(9) { engine.posted(text("a$it", "x$it")) }
        assertEquals(8, engine.sent(acknowledge = false).size)
        assertEquals(elapsed + 20_000, engine.nextCheck())
        pass(20_000)
        assertEquals(1, engine.sent(acknowledge = false).size)
        assertEquals(null, engine.nextCheck())
    }

    // Rule 4: old content in a new post

    @Test fun oldTimesAreNotPopups() {
        engine.running()
        engine.posted(text("a", "synced late", shownAt = wall - 121_000))
        engine.posted(text("b", "just now", shownAt = wall - 119_000))
        assertEquals(listOf("!b: just now", "a: synced late"), engine.sent())
    }

    @Test fun oldAndNewMessagesOfOneChatAreSeparatedQuietFirst() {
        engine.running()
        engine.posted(chat("c", M(wall - 13 * 3_600_000L, "yesterday"), M(wall - 600_000, "earlier"), M(wall, "now")))
        assertEquals(listOf("c: earlier", "!c: now"), engine.sent())
    }

    @Test fun androidRepeatingAnOldPostIsNotAPopup() {
        engine.running()
        engine.posted(text("a", "from the paused app", postedAt = wall - 600_000))
        assertEquals(listOf("a: from the paused app"), engine.sent())
    }

    @Test fun aPopupThatWaitedTooLongForTheLinkBecomesQuiet() {
        engine.running()
        engine.posted(text("a", "stuck"))
        pass(120_000)
        assertEquals(listOf("a: stuck"), engine.sent())
    }

    // Rule 5 and policy

    @Test fun excludedKindsAndOwnNotificationsAreNeverSent() {
        engine.running()
        engine.posted(text("a", "playing", eligible = false))
        engine.posted(text("b", "connected", app = "dev.linkable"))
        engine.posted(text("c", " "))
        engine.removed("a")
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun aSummaryWithChildrenIsSilentInEitherOrder() {
        engine.running()
        engine.posted(text("s", "2 new messages", group = "g", summary = true))
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("c1", "hello", group = "g"))
        pass(2_000)
        assertEquals(listOf("!c1: hello"), engine.sent())
        engine.removed("c1")
        engine.posted(text("s", "3 new messages", group = "g", summary = true))
        pass(2_000)
        assertEquals(listOf("-c1"), engine.sent())
    }

    @Test fun aSummaryWithoutChildrenIsSentAfterAMoment() {
        engine.running()
        engine.posted(text("s", "lonely", group = "g", summary = true))
        assertEquals(elapsed + 1_500, engine.nextCheck())
        pass(1_500)
        assertEquals(listOf("!s: lonely"), engine.sent())
        assertEquals(null, engine.nextCheck())
    }

    @Test fun blockingAnAppAfterQueueingStopsTheQueuedPost() {
        engine.running()
        engine.posted(text("a", "secret"))
        engine.setPolicy(enabled = true, blocked = setOf("mail"))
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("a", "still secret"))
        engine.setPolicy(enabled = true, blocked = emptySet())
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("a", "public"))
        assertEquals(listOf("!a: public"), engine.sent())
    }

    @Test fun switchingOffWithdrawsAndSwitchingOnStartsFresh() {
        engine.running()
        engine.posted(text("a", "one"))
        assertEquals(listOf("!a: one"), engine.sent())
        engine.posted(text("b", "queued"))
        engine.setPolicy(enabled = false, blocked = emptySet())
        assertEquals(listOf("-a"), engine.sent())
        engine.posted(text("c", "while off"))
        engine.setPolicy(enabled = true, blocked = emptySet())
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun whatCameWhileThePcRefusedStaysAway() {
        engine.running()
        engine.posted(text("a", "queued"))
        engine.setPermitted(false)
        engine.posted(text("b", "refused"))
        assertEquals(emptyList<String>(), engine.sent())
        engine.setPermitted(true)
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("c", "allowed"))
        assertEquals(listOf("!c: allowed"), engine.sent())
    }

    // Rule 7: unacknowledged

    @Test fun aLostPopupIsRepeatedAfterAShortGapAndQuietAfterALongOne() {
        for ((gap, expected) in listOf(5_000L to "!a: lost", 61_000L to "a: lost")) {
            val engine = engine().running()
            engine.posted(text("a", "lost"))
            assertEquals(listOf("!a: lost"), engine.sent(acknowledge = false))
            assertEquals(emptyList<String>(), engine.sent())
            engine.disconnect()
            pass(gap)
            engine.reconnect()
            assertEquals(listOf(expected), engine.sent())
            engine.disconnect()
            engine.reconnect()
            assertEquals(emptyList<String>(), engine.sent())
        }
    }

    @Test fun aLateAcknowledgementFromTheConnectionBeforeIsIgnored() {
        engine.running()
        engine.posted(text("a", "lost"))
        val seq = (engine.next() as NotificationDelivery.Post).seq
        engine.disconnect()
        engine.acknowledge(seq)
        engine.reconnect()
        engine.acknowledge(seq)
        assertEquals(listOf("!a: lost"), engine.sent())
    }

    @Test fun aFloodIsSentCompletelyAsAcknowledgementsArrive() {
        engine.running()
        repeat(100) { engine.posted(text("k$it", "text $it")) }
        val first = engine.sent(acknowledge = false)
        assertEquals(8, first.size)
        assertEquals(elapsed + 20_000, engine.nextCheck())
        engine.removed("k0")
        assertEquals(listOf("-k0"), engine.sent())
        (1L..8L).forEach(engine::acknowledge)
        val all = first + engine.sent()
        assertEquals((0 until 100).map { "!k$it: text $it" }, all)
    }

    @Test fun missingAcknowledgementsOnlySlowThingsDown() {
        engine.running()
        repeat(10) { engine.posted(text("k$it", "text $it")) }
        assertEquals(8, engine.sent(acknowledge = false).size)
        pass(20_000)
        assertEquals(listOf("!k8: text 8", "!k9: text 9"), engine.sent())
        engine.disconnect()
        engine.reconnect()
        assertEquals(8, engine.sent().size)
    }

    @Test fun aRefusedWriteLosesNothing() {
        engine.running()
        engine.posted(text("a", "one"))
        // Taken for writing, but the socket was already gone.
        engine.next()
        engine.posted(text("b", "two"))
        engine.disconnect()
        pass(1_000)
        engine.reconnect()
        assertEquals(setOf("!a: one", "!b: two"), engine.sent().toSet())
    }

    // Rule 9: listener gaps

    @Test fun whatCameWhileTheListenerWasAwayIsSent() {
        engine.running(text("old", "x"))
        engine.sent()
        engine.listenerLost()
        pass(10_000)
        val short = text("a", "short gap")
        pass(10_000)
        engine.snapshot(listOf(text("old", "x"), short))
        assertEquals(listOf("!a: short gap"), engine.sent())
        engine.listenerLost()
        pass(10_000)
        val long = text("b", "long gap")
        pass(60_000)
        engine.snapshot(listOf(short, long))
        assertEquals(listOf("-old", "b: long gap"), engine.sent())
    }

    @Test fun aSnapshotAfterAClockChangeIsNotTrustedForPopups() {
        engine.running()
        engine.listenerLost()
        elapsed += 10_000
        wall += 3_600_000
        engine.snapshot(listOf(text("a", "when?")))
        assertEquals(listOf("a: when?"), engine.sent())
    }

    @Test fun aSecondSnapshotRepeatsNothing() {
        engine.running()
        val a = text("a", "one")
        engine.posted(a)
        assertEquals(listOf("!a: one"), engine.sent())
        engine.listenerLost()
        engine.snapshot(listOf(a))
        assertEquals(emptyList<String>(), engine.sent())
    }

    // Removal and replies

    @Test fun dismissedBeforeSendingIsNotSent() {
        engine.running()
        engine.posted(text("a", "gone"))
        engine.removed("a")
        assertEquals(emptyList<String>(), engine.sent())
        engine.disconnect()
        engine.posted(text("b", "gone too"))
        engine.removed("b")
        engine.reconnect()
        assertEquals(emptyList<String>(), engine.sent())
    }

    @Test fun dismissedWhileThePcWasAwayIsWithdrawnLater() {
        engine.running()
        engine.posted(text("a", "one"))
        engine.sent()
        engine.disconnect()
        engine.removed("a")
        pass(300_000)
        engine.reconnect()
        assertEquals(listOf("-a"), engine.sent())
    }

    @Test fun aRemovalGoesBeforeTheNextPost() {
        engine.running()
        engine.posted(text("a", "one"))
        engine.sent()
        engine.removed("a")
        engine.posted(text("a", "two"))
        assertEquals(listOf("-a", "!a: two"), engine.sent())
    }

    @Test fun repliesNeedTheCurrentNotificationActionAndPermission() {
        engine.running()
        engine.posted(chat("c", M(wall, "hi"), reply = "r1"))
        assertTrue(engine.canReply("c", "r1"))
        assertFalse(engine.canReply("c", "r2"))
        assertFalse(engine.canReply("x", "r1"))
        engine.setPolicy(enabled = true, blocked = setOf("chat"))
        assertFalse(engine.canReply("c", "r1"))
        engine.setPolicy(enabled = true, blocked = emptySet())
        engine.setPermitted(false)
        assertFalse(engine.canReply("c", "r1"))
        engine.setPermitted(true)
        engine.removed("c")
        assertFalse(engine.canReply("c", "r1"))
    }

    // Two PCs

    @Test fun anotherPcStartsWithItsOwnMemory() {
        engine.running()
        engine.posted(text("a", "one"))
        engine.sent()
        engine.connect("other", NotificationHistory(), permitted = true)
        assertEquals(emptyList<String>(), engine.sent())
        engine.posted(text("a", "two"))
        assertEquals(listOf("!a: two"), engine.sent())
    }

    @Test fun longTextKeepsTheNewestLines() {
        engine.running()
        engine.posted(chat("c", *Array(30) { M(wall + it, "$it " + "ä".repeat(100)) }))
        val text = engine.sent().single()
        assertTrue(text.toByteArray().size <= 2_010)
        assertTrue(text.contains("\n29 "))
        assertFalse(text.contains(": 0 "))
    }
}
