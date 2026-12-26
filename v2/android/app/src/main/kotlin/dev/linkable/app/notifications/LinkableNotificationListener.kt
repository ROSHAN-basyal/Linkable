package dev.linkable.app.notifications

import android.app.NotificationManager
import android.content.ComponentName
import android.service.notification.NotificationListenerService
import android.service.notification.StatusBarNotification
import dev.linkable.app.appGraph

/** Android binds this once the user has given notification access. While it is bound, the app stays alive. */
class LinkableNotificationListener : NotificationListenerService() {
    private val bridge get() = appGraph.notifications

    override fun onListenerConnected() {
        bridge.listenerAttached(this)
        appGraph.setListenerAttached(true)
    }

    override fun onListenerDisconnected() {
        detach()
        // Android sometimes drops listeners, for example after an update. It ignores this if access was taken away.
        requestRebind(ComponentName(this, LinkableNotificationListener::class.java))
    }

    override fun onDestroy() {
        detach()
        super.onDestroy()
    }

    private fun detach() {
        bridge.listenerDetached(this)
        appGraph.setListenerAttached(false)
    }

    override fun onNotificationPosted(sbn: StatusBarNotification, rankingMap: RankingMap?) =
        bridge.notificationPosted(this, RankedPost(sbn, importance(sbn.key, rankingMap)))

    override fun onNotificationRemoved(sbn: StatusBarNotification, rankingMap: RankingMap?, reason: Int) =
        bridge.notificationRemoved(this, sbn.key)

    /** Everything that is on the phone now, oldest first, or null if Android does not answer. */
    internal fun snapshot(): List<RankedPost>? {
        val active = try { activeNotifications } catch (_: RuntimeException) { null } ?: return null
        val rankings = try { currentRanking } catch (_: RuntimeException) { null }
        return active.filterNotNull().sortedBy { it.postTime }.map { RankedPost(it, importance(it.key, rankings)) }
    }

    private fun importance(key: String, rankings: RankingMap?): Int {
        val ranking = Ranking()
        // Without a ranking nothing says that it is unimportant, and losing a message is worse than one too many.
        return if (rankings?.getRanking(key, ranking) == true) ranking.importance else NotificationManager.IMPORTANCE_DEFAULT
    }
}

internal class RankedPost(val post: StatusBarNotification, val importance: Int)
