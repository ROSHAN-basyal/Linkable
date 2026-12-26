package dev.linkable.app.ui

import android.Manifest
import android.annotation.SuppressLint
import android.app.Activity
import android.content.ComponentName
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.os.Build
import android.service.notification.NotificationListenerService
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalContext
import dev.linkable.core.api.Linkable

/** The notification permissions Android lets only the user allow. */
class Asks(val notificationAccess: () -> Unit, val postNotifications: () -> Unit)

@Composable
fun rememberAsks(linkable: Linkable): Asks {
    val context = LocalContext.current
    var asked by remember { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        // After two refusals Android stops asking and answers no at once; only its settings page helps then.
        if (!granted && asked && context.activity()?.shouldShowRequestPermissionRationale(POST) == false) {
            context.openAppNotificationSettings()
        }
        asked = true
        linkable.refreshPhoneStatus()
    }
    return remember(context, linkable) {
        Asks(
            notificationAccess = { context.openNotificationAccess(context.notificationListener().orEmpty()) },
            postNotifications = {
                if (Build.VERSION.SDK_INT >= 33) permission.launch(POST) else context.openAppNotificationSettings()
            },
        )
    }
}

@SuppressLint("InlinedApi") // Only used from Android 13 on.
private const val POST = Manifest.permission.POST_NOTIFICATIONS

private tailrec fun Context.activity(): Activity? = when (this) {
    is Activity -> this
    is ContextWrapper -> baseContext.activity()
    else -> null
}

/** Our own listener, looked up so that the screens do not depend on the class. One's own package is always visible. */
@SuppressLint("QueryPermissionsNeeded")
private fun Context.notificationListener(): String? = packageManager
    .queryIntentServices(Intent(NotificationListenerService.SERVICE_INTERFACE).setPackage(packageName), 0)
    .firstOrNull()?.serviceInfo?.let { ComponentName(it.packageName, it.name).flattenToString() }
