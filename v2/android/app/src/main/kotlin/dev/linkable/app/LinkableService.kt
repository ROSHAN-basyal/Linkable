package dev.linkable.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.net.Uri
import android.os.IBinder
import dev.linkable.app.files.clipOf
import dev.linkable.app.files.clipUris
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.OfflineReason
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Keeps the process alive while a PC is paired. It does no work itself; while Android refuses to start it, the
 * notification listener and the open app keep the connection going.
 */
class LinkableService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var foreground = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel(CHANNEL, getString(R.string.core_channel_connection), NotificationManager.IMPORTANCE_MIN)
                .apply { setShowBadge(false) },
        )
        try {
            startForeground(ID, notification(text(appGraph.state.value)), ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE)
        } catch (_: RuntimeException) {
            // Android 12 and later refuse it at some moments in the background. The next opening of the app tries again.
            stopSelf()
            return
        }
        foreground = true
        appGraph.setServiceRunning(true)
        scope.launch {
            appGraph.state.map(::text).distinctUntilChanged().collect { manager.notify(ID, notification(it)) }
        }
        scope.launch {
            appGraph.state.first { it.loaded && it.pcs.isEmpty() }
            stopSelf()
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == SEND_FILES) appGraph.enqueue(clipUris(intent.clipData), intent.getBooleanExtra(CUT, false))
        return if (foreground) START_STICKY else START_NOT_STICKY
    }

    override fun onDestroy() {
        scope.cancel()
        if (foreground) appGraph.setServiceRunning(false)
        super.onDestroy()
    }

    private fun text(state: LinkableState): String {
        val name = state.pcs.firstOrNull { it.id == state.currentPcId }?.name ?: getString(R.string.core_your_pc)
        val connection = state.connection
        return when {
            connection is Connection.Connected -> getString(R.string.core_connected, name)
            connection is Connection.Offline && connection.reason == OfflineReason.NoWifi -> getString(R.string.core_no_wifi)
            connection is Connection.Offline && connection.reason == OfflineReason.NotTrusted -> getString(R.string.core_not_trusted, name)
            connection is Connection.Offline && connection.reason == OfflineReason.WrongVersion -> getString(R.string.core_wrong_version, name)
            else -> getString(R.string.core_looking, name)
        }
    }

    private fun notification(text: String): Notification = Notification.Builder(this, CHANNEL)
        .setSmallIcon(R.drawable.ic_stat_linkable)
        .setColor(getColor(R.color.petrol_seed))
        .setContentTitle(text)
        .setContentIntent(PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE))
        .setOngoing(true)
        .setOnlyAlertOnce(true)
        .setShowWhen(false)
        .build()

    internal companion object {
        private const val CHANNEL = "connection"
        private const val ID = 1
        private const val SEND_FILES = "dev.linkable.app.SEND_FILES"
        private const val CUT = "cut"

        /** Returns false if Android does not allow it now. */
        fun start(context: Context, files: List<Uri> = emptyList(), cut: Boolean = false): Boolean {
            val intent = Intent(context, LinkableService::class.java)
            if (files.isNotEmpty()) {
                intent.setAction(SEND_FILES).putExtra(CUT, cut).addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
                intent.clipData = clipOf(files)
            }
            return try {
                context.startForegroundService(intent) != null
            } catch (_: RuntimeException) {
                // Not allowed from the background, or one of the files may not be passed on.
                false
            }
        }
    }
}

/** After a restart of the phone or an update of the app. */
class RestartReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        if (PcStore(context).hasPairedPc()) LinkableService.start(context)
    }
}
