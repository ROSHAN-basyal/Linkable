package dev.linkable.app.notifications

import android.app.Notification
import android.app.PendingIntent
import android.app.RemoteInput
import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import dev.linkable.core.pairing.hex
import dev.linkable.core.pairing.sha256

/** The "Reply" of a notification. */
internal class ReplyTarget(val id: String, private val pending: PendingIntent, private val input: RemoteInput) {
    fun send(context: Context, text: String): Boolean = try {
        val fill = Intent()
        RemoteInput.addResultsToIntent(arrayOf(input), fill, Bundle().apply { putCharSequence(input.resultKey, text) })
        RemoteInput.setResultsSource(fill, RemoteInput.SOURCE_FREE_FORM_INPUT)
        pending.send(context, 0, fill)
        true
    } catch (_: PendingIntent.CanceledException) {
        false
    } catch (_: RuntimeException) {
        // The intent belongs to another app and can fail in its own ways.
        false
    }

    companion object {
        /**
         * The id is made from what the action is: this notification, this conversation, this button. So it stays the
         * same when Android starts the listener again, and a reply can never reach a different conversation that has
         * taken over the notification in the meantime.
         */
        fun find(notification: Notification, packageName: String, key: String, conversation: String): ReplyTarget? {
            notification.actions.orEmpty().forEachIndexed { index, action ->
                val pending = action.actionIntent ?: return@forEachIndexed
                if (pending.creatorPackage != packageName) return@forEachIndexed
                if (Build.VERSION.SDK_INT >= 31 && (pending.isImmutable || action.isAuthenticationRequired)) return@forEachIndexed
                if (action.semanticAction !in REPLIES) return@forEachIndexed
                val input = action.remoteInputs?.firstOrNull { it.allowFreeFormInput } ?: return@forEachIndexed
                val fields = listOf(key, conversation, input.resultKey, index.toString())
                val id = sha256(*fields.map { sha256(it.encodeToByteArray()) }.toTypedArray()).copyOf(16).hex()
                return ReplyTarget(id, pending, input)
            }
            return null
        }

        private val REPLIES = setOf(Notification.Action.SEMANTIC_ACTION_NONE, Notification.Action.SEMANTIC_ACTION_REPLY)
    }
}
