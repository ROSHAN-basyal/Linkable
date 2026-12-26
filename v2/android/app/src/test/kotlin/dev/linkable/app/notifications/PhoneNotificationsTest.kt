package dev.linkable.app.notifications

import android.app.Notification
import android.app.NotificationManager
import android.service.notification.StatusBarNotification
import androidx.test.core.app.ApplicationProvider
import dev.linkable.app.LinkableApplication
import dev.linkable.app.eventually
import dev.linkable.core.protocol.IconsHave
import dev.linkable.core.protocol.Message
import dev.linkable.core.protocol.NotifAck
import dev.linkable.core.protocol.NotifPost
import dev.linkable.core.protocol.NotifRemove
import dev.linkable.core.protocol.NotifReply
import dev.linkable.core.protocol.NotifReplyResult
import dev.linkable.core.protocol.Perms
import dev.linkable.core.session.Sending
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** From Android's listener to the messages on the wire. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class PhoneNotificationsTest {
    private val context = ApplicationProvider.getApplicationContext<LinkableApplication>()
    private val preferences = NotificationPreferences(context)
    private val bridge = PhoneNotifications(context, preferences)
    private val listener = Robolectric.buildService(LinkableNotificationListener::class.java).get()
    private val sent = CopyOnWriteArrayList<Message>()
    private val posts get() = sent.filterIsInstance<NotifPost>()

    /** How many messages the connection takes; unlimited unless a test makes it slow. */
    private var connection = Channel<Unit>(Channel.UNLIMITED)
    private var slow = false
    private var acknowledge = true

    @Before fun start() = runBlocking {
        bridge.listenerAttached(listener)
        connect()
        // The first connection after pairing takes stock. From here on everything counts as known.
        bridge.received(IconsHave(emptyList()))
    }

    private suspend fun connect() {
        bridge.connected("pc") { next ->
            // Like the real one: first wait for the turn, then ask for the message.
            val waited = slow
            if (waited) connection.receive()
            val message = next()
            if (message == null) {
                if (waited) connection.trySend(Unit)
                return@connected Sending.NothingToSend
            }
            sent += message
            if (acknowledge && message is NotifPost) bridge.received(NotifAck(message.seq))
            Sending.Sent
        }
        bridge.received(Perms(notifications = true, files = true, terminals = true))
    }

    private fun notification(id: Int, text: String, packageName: String = "com.example.chat"): StatusBarNotification =
        posted(Notification.Builder(context, "c").setSmallIcon(1).setContentTitle("T").setContentText(text).build(), packageName, id)

    private fun post(id: Int, text: String, packageName: String = "com.example.chat") =
        bridge.notificationPosted(listener, RankedPost(notification(id, text, packageName), NotificationManager.IMPORTANCE_DEFAULT))

    @Test fun aNewNotificationGoesOutWithItsIconOnce() {
        post(1, "one")
        eventually("first post") { posts.size == 1 }
        post(2, "two")
        eventually("second post") { posts.size == 2 }
        assertTrue(posts[0].popup)
        assertEquals("one", posts[0].text)
        assertNotNull(posts[0].iconPng)
        assertEquals(posts[0].icon, posts[1].icon)
        assertNull(posts[1].iconPng)
        assertEquals(listOf("com.example.chat"), preferences.settings.value.apps.map { it.packageName })
    }

    @Test fun aBurstOnASlowConnectionArrivesCompletely() {
        slow = true
        // More than the queue of events can hold, so the bridge has to look at what is on the phone as well.
        repeat(300) { if (it != 7) shadowOf(listener).addActiveNotification(notification(it, "text $it")) }
        repeat(300) { post(it, "text $it") }
        bridge.notificationRemoved(listener, notification(7, "").key)
        repeat(20) { connection.trySend(Unit) }
        eventually("the first ones") { sent.size == 20 }
        slow = false
        connection.trySend(Unit)
        eventually("the rest") { posts.map { it.text }.toSet().size >= 299 }
        val texts = posts.map { it.text }
        assertEquals("nothing twice", texts.size, texts.toSet().size)
        assertTrue((0 until 300).filter { it != 7 }.all { "text $it" in texts })
    }

    @Test fun blockingAnAppStopsWhatIsStillWaiting() {
        slow = true
        repeat(5) { post(it, "secret $it") }
        post(9, "public", "com.example.mail")
        eventually("all seen") { preferences.settings.value.apps.size == 2 }
        preferences.setAllowed("com.example.chat", false)
        bridge.policyChanged()
        runBlocking { bridge.received(NotifAck(999)) }
        slow = false
        connection.trySend(Unit)
        eventually("the allowed one") { posts.any { it.text == "public" } }
        // The connection was busy all the time. Nothing was chosen before the user said no.
        assertEquals(listOf("public"), posts.map { it.text })
    }

    @Test fun switchingOffStopsWhatIsStillWaiting() {
        slow = true
        repeat(5) { post(it, "secret $it") }
        eventually("seen") { preferences.settings.value.apps.isNotEmpty() }
        preferences.setOn(false)
        bridge.policyChanged()
        runBlocking { bridge.received(NotifAck(999)) }
        slow = false
        connection.trySend(Unit)
        post(6, "still off")
        Thread.sleep(100)
        assertEquals(emptyList<String>(), posts.map { it.text })
    }

    @Test fun aLostConnectionRepeatsWhatWasNotAcknowledged() {
        acknowledge = false
        post(1, "lost")
        eventually("sent") { posts.size == 1 }
        acknowledge = true
        runBlocking {
            bridge.disconnected()
            connect()
            bridge.received(IconsHave(emptyList()))
        }
        eventually("sent again") { posts.size == 2 }
        assertTrue(posts[1].popup)
        assertEquals("lost", posts[1].text)
    }

    @Test fun whatArrivesWhileTheListenerIsDetachedIsNotLost() {
        bridge.listenerDetached(listener)
        shadowOf(listener).addActiveNotification(notification(3, "in between"))
        bridge.listenerAttached(listener)
        eventually("sent") { posts.any { it.text == "in between" } }
    }

    @Test fun removalsAreSentAndUnknownRepliesRefused() {
        post(1, "one")
        eventually("sent") { posts.size == 1 }
        bridge.notificationRemoved(listener, posts[0].key)
        eventually("removed") { sent.contains(NotifRemove(posts[0].key)) }
        runBlocking { bridge.received(NotifReply(5, posts[0].key, "whatever", "hello")) }
        eventually("answered") { sent.contains(NotifReplyResult(5, false, "unavailable")) }
    }

    @Test fun aRestartOfTheAppRepeatsNothing() {
        post(1, "known")
        eventually("sent") { posts.size == 1 }
        runBlocking { bridge.disconnected() }
        val restarted = PhoneNotifications(context, NotificationPreferences(context))
        shadowOf(listener).addActiveNotification(notification(1, "known"))
        shadowOf(listener).addActiveNotification(notification(2, "missed"))
        restarted.listenerAttached(listener)
        val later = CopyOnWriteArrayList<Message>()
        runBlocking {
            restarted.connected("pc") { next -> next()?.let { later += it; Sending.Sent } ?: Sending.NothingToSend }
            restarted.received(Perms(notifications = true, files = true, terminals = true))
            restarted.received(IconsHave(emptyList()))
        }
        eventually("the missed one") { later.isNotEmpty() }
        val post = later.single() as NotifPost
        assertEquals("missed", post.text)
        assertFalse(post.popup)
    }
}
