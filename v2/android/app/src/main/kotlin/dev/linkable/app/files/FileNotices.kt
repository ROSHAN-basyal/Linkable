package dev.linkable.app.files

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.net.Uri
import androidx.core.net.toUri
import dev.linkable.app.MainActivity
import dev.linkable.app.R
import dev.linkable.app.appGraph
import dev.linkable.core.api.TransferDirection
import dev.linkable.core.api.TransferInfo
import dev.linkable.core.api.TransferState

/** Android notifications about files: one while sending, with "Cancel", and one for what has arrived. */
internal class FileNotices(private val context: Context, private val uriOf: (String) -> String?) {
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val reported = LinkedHashSet<String>()
    private var shownSending: String? = null

    fun update(transfers: List<TransferInfo>, pcName: String, online: Boolean, appVisible: Boolean) {
        val (toPc, toPhone) = transfers.partition { it.direction == TransferDirection.ToPc }
        showSending(toPc.filter { it.isOpen() }, pcName, online)
        for (failed in toPc.filter { it.state == TransferState.Failed }) {
            // On the Files page the user sees it anyway.
            if (reported.add(failed.id) && !appVisible) showFailed(failed)
        }
        // Several files are one piece of news, so wait for the last one.
        if (toPhone.any { it.state == TransferState.Active || online && it.state == TransferState.Waiting }) return
        val news = toPhone.filter { it.state == TransferState.Done && reported.add(it.id) }
        if (news.isNotEmpty()) showArrived(news, pcName)
        // "Try again" makes a failure news again.
        reported.retainAll(transfers.filterNot { it.isOpen() }.map { it.id }.toSet())
    }

    private fun showSending(open: List<TransferInfo>, pcName: String, online: Boolean) {
        if (open.isEmpty()) {
            if (shownSending != null) manager.cancel(SENDING)
            shownSending = null
            return
        }
        val total = open.sumOf { it.size ?: 0 }
        val percent = if (total > 0 && open.all { it.size != null }) (open.sumOf { it.done } * 100 / total).toInt() else null
        val title = open.singleOrNull()?.let { context.getString(R.string.core_sending_one, it.name, pcName) }
            ?: context.resources.getQuantityString(R.plurals.core_sending, open.size, open.size, pcName)
        val waiting = !online && open.none { it.state == TransferState.Active }
        val text = if (waiting) context.getString(R.string.core_waiting_for, pcName) else percent?.let { "$it %" }
        if (shownSending == title + text) return
        shownSending = title + text
        val cancel = PendingIntent.getBroadcast(
            context, 0, Intent(context, FileNoticeReceiver::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        show(SENDING, builder().setContentTitle(title).setContentText(text)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setProgress(100, percent ?: 0, percent == null)
            .setContentIntent(openApp())
            .addAction(Notification.Action.Builder(null, context.getString(R.string.core_cancel), cancel).build()))
    }

    private fun showFailed(file: TransferInfo) = show(FAILED, builder()
        .setContentTitle(context.getString(R.string.core_not_sent, file.name))
        .setContentText(file.error)
        .setAutoCancel(true)
        .setContentIntent(openApp()), file.id)

    private fun showArrived(files: List<TransferInfo>, pcName: String) {
        val single = files.singleOrNull()
        // One notification per batch. A file that the user has not looked at yet must not disappear behind the next.
        val tag = files.first().id
        val title = single?.let { context.getString(R.string.core_received_one, it.name, pcName) }
            ?: context.resources.getQuantityString(R.plurals.core_received, files.size, files.size, pcName)
        val open = single?.let { uriOf(it.id) }?.let { viewIntent(context, it.toUri()) }?.let {
            PendingIntent.getActivity(context, 0, it, PendingIntent.FLAG_IMMUTABLE)
        }
        show(ARRIVED, builder().setContentTitle(title)
            .setContentText(if (single == null) files.joinToString { it.name } else null)
            .setAutoCancel(true)
            .setContentIntent(open ?: openApp()), tag)
    }

    private fun openApp(): PendingIntent = PendingIntent.getActivity(
        context, 0, Intent(context, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
    )

    private fun builder(): Notification.Builder {
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, context.getString(R.string.core_channel_files), NotificationManager.IMPORTANCE_DEFAULT),
        )
        return Notification.Builder(context, CHANNEL)
            .setSmallIcon(R.drawable.ic_stat_linkable)
            .setColor(context.getColor(R.color.petrol_seed))
            .setVisibility(Notification.VISIBILITY_PRIVATE)
    }

    private fun show(id: Int, notification: Notification.Builder, tag: String? = null) {
        // Without permission Android drops it silently.
        manager.notify(tag, id, notification.build())
    }

    private fun TransferInfo.isOpen() = state == TransferState.Active || state == TransferState.Waiting

    private companion object {
        const val CHANNEL = "files"
        const val SENDING = 3
        const val ARRIVED = 4
        const val FAILED = 5
    }
}

/** "Cancel" of the sending notification. */
class FileNoticeReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) = context.appGraph.cancelSending()
}

internal fun viewIntent(context: Context, uri: Uri): Intent = Intent(Intent.ACTION_VIEW)
    .setDataAndType(uri, context.contentResolver.getType(uri) ?: "application/octet-stream")
    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_GRANT_READ_URI_PERMISSION)
