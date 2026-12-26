package dev.linkable.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import dev.linkable.core.protocol.AgentQuestion
import dev.linkable.core.protocol.TermAlert

/** "Claude needs you" on the phone. At most one notification per terminal. */
internal class TerminalAlerts(private val context: Context) {
    private val manager = context.getSystemService(NotificationManager::class.java)

    fun post(pcId: String, alert: TermAlert) {
        if (!validTerminalId(alert.term)) return
        post(pcId, alert.term, tag(pcId, alert.term), ID, alert.id, alert.title, alert.body)
    }

    fun postAgent(pcId: String, id: String, term: String?, title: String, body: String, question: Boolean = false) {
        if (!validTerminalId(id) || (term != null && !validTerminalId(term))) return
        val tag = if (question) questionTag(pcId, id) else "$pcId/notice/$id"
        post(pcId, term, tag, AGENT_ID, id, title, body)
    }

    fun postQuestion(pcId: String, question: AgentQuestion) = postAgent(
        pcId, question.id, question.term, context.getString(R.string.agent_question), question.prompt, question = true,
    )

    private fun post(pcId: String, term: String?, tag: String, id: Int, event: String, title: String, body: String) {
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.core_channel_terminals), NotificationManager.IMPORTANCE_HIGH),
        )
        val shown = manager.activeNotifications.firstOrNull { it.tag == tag && it.id == id }
        // The PC repeats an alert that it is not sure about. That must not ring twice, but a new one must.
        val repeated = shown?.notification?.extras?.getString(ALERT) == event
        val intent = Intent(context, OpenTerminalActivity::class.java)
            // Only makes the intents of two terminals different for Android.
            .setData(Uri.fromParts("linkable-terminal", tag, null))
            .putExtra(OpenTerminalActivity.PC, pcId).putExtra(OpenTerminalActivity.TERMINAL, term)
        val notification = Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_linkable)
            .setColor(context.getColor(R.color.petrol_seed))
            .setContentTitle(title.take(160).ifBlank { context.getString(R.string.core_terminal) })
            .setContentText(body.take(240))
            .setContentIntent(PendingIntent.getActivity(context, 0, intent, PendingIntent.FLAG_IMMUTABLE))
            .setAutoCancel(true)
            .setOnlyAlertOnce(repeated)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .addExtras(Bundle().apply { putString(ALERT, event) })
            .build()
        manager.notify(tag, id, notification)
    }

    fun clear(pcId: String, term: String) = manager.cancel(tag(pcId, term), ID)
    fun clearQuestion(pcId: String, id: String) = manager.cancel(questionTag(pcId, id), AGENT_ID)

    /** Terminals that have ended need nobody any more. */
    fun keepOnly(pcId: String, terms: Set<String>) = clearWhere { it.startsWith(tag(pcId, "")) && it.removePrefix(tag(pcId, "")) !in terms }

    fun clearAll() {
        clearWhere { true }
        manager.activeNotifications.filter { it.id == AGENT_ID }.forEach { manager.cancel(it.tag, AGENT_ID) }
    }

    private fun clearWhere(matches: (String) -> Boolean) {
        for (shown in manager.activeNotifications) {
            val tag = shown.tag ?: continue
            if (shown.id == ID && matches(tag)) manager.cancel(tag, ID)
        }
    }

    private fun tag(pcId: String, term: String) = "$pcId/$term"
    private fun questionTag(pcId: String, id: String) = "$pcId/question/$id"

    private companion object {
        const val CHANNEL = "terminals"
        const val ID = 2
        const val AGENT_ID = 6
        const val ALERT = "linkable.alert"
    }
}

internal fun validTerminalId(id: String): Boolean = TERMINAL_ID.matches(id)

private val TERMINAL_ID = Regex("[A-Za-z0-9_-]{1,64}")
