package dev.linkable.app.notifications

import android.app.Notification
import android.os.Process
import android.service.notification.StatusBarNotification

@Suppress("DEPRECATION") // The only public way to make one.
internal fun posted(
    notification: Notification, packageName: String = "com.example.chat", id: Int = 1, tag: String? = null,
    time: Long = System.currentTimeMillis(),
) = StatusBarNotification(packageName, packageName, id, tag, 10_001, 1, 0, notification, Process.myUserHandle(), time)
