package dev.linkable.app.notifications

import android.app.Application
import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.app.RemoteInput
import android.content.Intent
import androidx.test.core.app.ApplicationProvider
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], application = Application::class)
class NotificationExtractorTest {
    private val context = ApplicationProvider.getApplicationContext<Application>()
    private val extractor = NotificationExtractor(context)
    private val me = Person.Builder().setName("Me").build()
    private val mom = Person.Builder().setName("Mom").build()

    private fun read(builder: Notification.Builder, importance: Int = NotificationManager.IMPORTANCE_DEFAULT, tag: String? = null) =
        extractor.extract(RankedPost(posted(builder.build(), tag = tag), importance))

    private fun builder() = Notification.Builder(context, "c").setSmallIcon(1)

    @Test fun aChatHasItsMessagesButNotTheUsersOwn() {
        val style = Notification.MessagingStyle(me).addMessage("Home?", 1_000, mom).addMessage("Yes", 2_000, null as Person?)
            .addMessage("Also me", 2_500, me).addMessage("Good", 3_000, mom)
        val notice = requireNotNull(read(builder().setStyle(style).setContentTitle("Mom"))).notice
        assertEquals(listOf("Home?", "Good"), notice.messages?.map { it.text })
        assertEquals(listOf(1_000L, 3_000L), notice.messages?.map { it.time })
        assertEquals("Mom", notice.messages?.first()?.sender)
        assertFalse(notice.groupConversation)
        assertTrue(notice.eligible)
    }

    @Test fun aGroupChatIsNamedAfterTheGroup() {
        val style = Notification.MessagingStyle(me).setConversationTitle("Family").setGroupConversation(true)
            .addMessage("Dinner", 1_000, mom)
        val notice = requireNotNull(read(builder().setStyle(style).setContentTitle("Family: Mom"))).notice
        assertEquals("Family", notice.title)
        assertEquals("Family", notice.conversation)
        assertTrue(notice.groupConversation)
    }

    @Test fun messagesWithoutAnySenderFallBackToTheText() {
        val style = Notification.MessagingStyle(me).addMessage("Alarm in the garage", 1_000, null as Person?)
        val notice = requireNotNull(read(builder().setStyle(style).setContentText("Alarm in the garage"))).notice
        assertNull(notice.messages)
        assertEquals("Alarm in the garage", notice.text)
    }

    @Test fun linesAndLongTextAreRead() {
        val inbox = Notification.InboxStyle().addLine("Ann: hi").addLine(" ").addLine("Bob: yo")
        assertEquals(listOf("Ann: hi", "Bob: yo"), read(builder().setStyle(inbox))?.notice?.lines)
        val long = read(builder().setContentText("short").setStyle(Notification.BigTextStyle().bigText("the whole text")))
        assertEquals("the whole text", long?.notice?.text)
    }

    @Test fun whatNobodyWantsOnThePcIsNotEligible() {
        val excluded = listOf(
            builder().setOngoing(true), builder().setProgress(10, 5, false), builder().setProgress(0, 0, true),
            builder().setCategory(Notification.CATEGORY_SERVICE), builder().setCategory(Notification.CATEGORY_TRANSPORT),
            builder().setCategory(Notification.CATEGORY_SYSTEM), builder().setFlag(Notification.FLAG_FOREGROUND_SERVICE, true),
        )
        for (one in excluded) assertEquals(false, read(one.setContentText("x"))?.notice?.eligible)
        assertEquals(false, read(builder().setContentText("x"), NotificationManager.IMPORTANCE_LOW)?.notice?.eligible)
        assertEquals(true, read(builder().setContentText("x"))?.notice?.eligible)
    }

    @Test fun itsOwnNotificationsAndHugeKeysAreIgnored() {
        assertNull(extractor.extract(RankedPost(posted(builder().build(), packageName = context.packageName), 3)))
        assertNull(read(builder(), tag = "x".repeat(2_000)))
    }

    @Test fun theShownTimeCountsOnlyIfItIsShown() {
        assertEquals(5_000L, read(builder().setWhen(5_000).setShowWhen(true))?.notice?.shownAt)
        assertNull(read(builder().setWhen(5_000).setShowWhen(false))?.notice?.shownAt)
    }

    @Test fun theReplyIdSurvivesARestartAndBelongsToOneConversation() {
        fun chat(title: String, action: Boolean = true, mutable: Boolean = true): ExtractedNotice? {
            val flags = if (mutable) PendingIntent.FLAG_MUTABLE else PendingIntent.FLAG_IMMUTABLE
            val pending = PendingIntent.getBroadcast(context, title.hashCode(), Intent("reply").setPackage(context.packageName), flags)
            val reply = Notification.Action.Builder(null, "Reply", pending)
                .addRemoteInput(RemoteInput.Builder("text").build()).build()
            val notification = builder().setContentTitle(title).setContentText("x").apply { if (action) addAction(reply) }.build()
            // A pending intent of the test belongs to the test, so the notification has to come from it as well.
            return NotificationExtractor(OtherPackage(context)).extract(RankedPost(posted(notification, packageName = context.packageName), 3))
        }
        val first = chat("Mom")?.notice?.replyAction
        assertNotNull(first)
        assertEquals(first, chat("Mom")?.notice?.replyAction)
        assertNotEquals(first, chat("Dad")?.notice?.replyAction)
        assertNull(chat("Mom", action = false)?.reply)
        assertNull(chat("Mom", mutable = false)?.reply)
    }

    /** Makes the extractor believe that Linkable is a different app than the one that posts. */
    private class OtherPackage(base: Application) : android.content.ContextWrapper(base) {
        override fun getPackageName() = "somebody.else"
    }
}
