package dev.linkable.app

import android.Manifest
import android.app.Notification
import android.app.NotificationManager
import android.content.ComponentName
import android.content.Intent
import android.content.pm.PackageInfo
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import androidx.test.core.app.ApplicationProvider
import dev.linkable.core.api.PairedPc
import dev.linkable.core.api.UiEvent
import dev.linkable.core.pairing.deviceId
import dev.linkable.core.protocol.TermAlert
import java.util.concurrent.CopyOnWriteArrayList
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowToast

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class AppGraphTest {
    private val context = ApplicationProvider.getApplicationContext<LinkableApplication>()
    private val manager = context.getSystemService(NotificationManager::class.java)
    private val laptop = SavedPc(PairedPc(deviceId(ByteArray(91) { 1 }), "my-laptop", 5), ByteArray(91) { 1 }, null)
    private val desktop = SavedPc(PairedPc(deviceId(ByteArray(91) { 2 }), "my-desktop", null), ByteArray(91) { 2 }, null)

    private fun graph(vararg pcs: SavedPc): AppGraph {
        assertTrue(PcStore(context).write(SavedPcs(pcs.toList(), pcs.firstOrNull()?.info?.id)))
        return context.graph.also { graph -> eventually("loaded") { graph.state.value.loaded } }
    }

    private fun AppGraph.collectEvents() = CopyOnWriteArrayList<UiEvent>().also { list ->
        CoroutineScope(Dispatchers.Main).launch { events.collect { list += it } }
    }

    // Finding: an alert must neither be forgeable nor change the PC that shared files go to

    @Test fun anAlertOpensItsTerminalThroughADoorThatOnlyLinkableCanUse() {
        val graph = graph(laptop)
        val events = graph.collectEvents()
        TerminalAlerts(context).post(laptop.info.id, TermAlert("a1", "k3f9x2", "needs_input", "Claude needs you", "v2", 0))
        val shown = manager.activeNotifications.single().notification
        val intent = shadowOf(shown.contentIntent).savedIntent
        assertEquals(ComponentName(context, OpenTerminalActivity::class.java), intent.component)
        val door = context.packageManager.getActivityInfo(requireNotNull(intent.component), 0)
        assertFalse(door.exported)
        Robolectric.buildActivity(OpenTerminalActivity::class.java, intent).create()
        eventually("opened") { events.contains(UiEvent.OpenTerminal("k3f9x2")) }
        assertEquals(MainActivity::class.java.name, shadowOf(context).nextStartedActivity.component?.className)
    }

    @Test fun anAlertOfAnotherPcDoesNotChangeTheSelection() {
        val graph = graph(laptop, desktop)
        val events = graph.collectEvents()
        graph.setAppVisible(true)
        graph.openAlert(desktop.info.id, "k3f9x2")
        eventually("explained") { events.any { it is UiEvent.Message && "my-desktop" in it.text } }
        assertFalse(events.any { it is UiEvent.OpenTerminal })
        assertEquals(laptop.info.id, graph.state.value.currentPcId)
        assertEquals(laptop.info.id, PcStore(context).read().selected)
    }

    @Test fun theMainActivityIgnoresWhatOtherAppsAskFor() {
        val graph = graph(laptop, desktop)
        val events = graph.collectEvents()
        val intent = Intent("dev.linkable.app.OPEN_TERMINAL").setClass(context, MainActivity::class.java)
            .putExtra(OpenTerminalActivity.PC, desktop.info.id).putExtra(OpenTerminalActivity.TERMINAL, "k3f9x2")
        Robolectric.buildActivity(MainActivity::class.java, intent).create()
        eventually("settled") { true }
        assertTrue(events.isEmpty())
        assertEquals(laptop.info.id, graph.state.value.currentPcId)
    }

    @Test fun onlyWhatMustBeIsOpenToOtherApps() {
        val flags = PackageManager.GET_ACTIVITIES or PackageManager.GET_SERVICES or PackageManager.GET_RECEIVERS or
            PackageManager.GET_PROVIDERS or PackageManager.GET_PERMISSIONS
        val info: PackageInfo = context.packageManager.getPackageInfo(context.packageName, flags)
        fun mine(name: String) = name.startsWith("dev.linkable.")
        val open = (info.activities.orEmpty().filter { it.exported }.map { it.name } +
            info.receivers.orEmpty().filter { it.exported }.map { it.name } +
            info.providers.orEmpty().filter { it.exported }.map { it.name }).filter(::mine)
        // The demo screens show made-up data and are only in debug builds, which these tests run on.
        val shipped = open.toSet() - "dev.linkable.app.demo.DemoActivity"
        assertEquals(setOf("dev.linkable.app.MainActivity", "dev.linkable.app.files.ShareActivity"), shipped)
        val services = info.services.orEmpty().filter { it.exported && mine(it.name) }
        assertEquals("android.permission.BIND_NOTIFICATION_LISTENER_SERVICE", services.single().permission)
        val asked = info.requestedPermissions.orEmpty().toSet()
        val forbidden = listOf("STORAGE", "MEDIA", "LOCATION", "CAMERA", "PHONE", "CONTACTS", "SMS", "AUDIO", "QUERY_ALL")
        assertEquals(emptyList<String>(), asked.filter { name -> forbidden.any { it in name } })
        assertTrue(Manifest.permission.FOREGROUND_SERVICE_CONNECTED_DEVICE in asked)
        assertTrue(Manifest.permission.CHANGE_WIFI_MULTICAST_STATE in asked)
    }

    // Alerts

    @Test fun aRepeatedAlertStaysSilentAndANewOneRings() {
        val alerts = TerminalAlerts(context)
        fun flags(): Int = manager.activeNotifications.single().notification.flags and Notification.FLAG_ONLY_ALERT_ONCE
        alerts.post("pc", TermAlert("a1", "k3f9x2", "needs_input", "Claude needs you", "", 0))
        assertEquals(0, flags())
        alerts.post("pc", TermAlert("a1", "k3f9x2", "needs_input", "Claude needs you", "", 0))
        assertTrue(flags() != 0)
        alerts.post("pc", TermAlert("a2", "k3f9x2", "something new", "Done", "", 0))
        assertEquals(0, flags())
        alerts.post("pc", TermAlert("a3", "other1", "bell", "Bell", "", 0))
        alerts.keepOnly("pc", setOf("other1"))
        assertEquals(listOf("pc/other1"), manager.activeNotifications.map { it.tag })
        alerts.post("pc", TermAlert("a4", "bad/../id", "bell", "Bell", "", 0))
        alerts.clear("pc", "other1")
        assertTrue(manager.activeNotifications.isEmpty())
    }

    // Unpairing

    @Test fun forgettingAPcThatIsAwayTellsTheUserToRemoveThePhoneThere() {
        val graph = graph(laptop, desktop)
        val events = graph.collectEvents()
        graph.setAppVisible(true)
        graph.unpair(laptop.info.id)
        eventually("told") { events.contains(UiEvent.Message("Remove this phone on my-laptop too.")) }
        assertEquals(listOf(desktop.info), graph.state.value.pcs)
        assertEquals(desktop.info.id, graph.state.value.currentPcId)
        assertEquals(listOf(desktop.info.id), PcStore(context).read().pcs.map { it.info.id })
    }

    // Service

    @Test fun theServiceRunsInTheForegroundWhileAPcIsPaired() {
        graph(laptop)
        val controller = Robolectric.buildService(LinkableService::class.java).create().startCommand(0, 1)
        val service = shadowOf(controller.get())
        assertEquals(ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE, controller.get().foregroundServiceType)
        val shown = service.lastForegroundNotification
        assertEquals("Looking for my-laptop", shown.extras.getString(Notification.EXTRA_TITLE))
        assertEquals(NotificationManager.IMPORTANCE_MIN, manager.getNotificationChannel(shown.channelId).importance)
        eventually("no Wi-Fi") {
            shadowOf(manager).getNotification(1)?.extras?.getString(Notification.EXTRA_TITLE) == "Not on Wi-Fi"
        }
        assertFalse(service.isStoppedBySelf)
        context.graph.unpair(laptop.info.id)
        eventually("stopped") { service.isStoppedBySelf }
    }

    @Test fun sharingWithoutAPcSaysWhatToDo() {
        val graph = graph()
        graph.enqueue(listOf(android.net.Uri.parse("content://photos/1")), cut = false)
        eventually("toast") { ShadowToast.getTextOfLatestToast() == "Pair a PC first" }
    }

    // Storage

    @Test fun pairedPcsSurviveAndDamagedOnesAreDropped() {
        val store = PcStore(context)
        assertTrue(store.write(SavedPcs(listOf(laptop, desktop), desktop.info.id)))
        val read = store.read()
        assertEquals(listOf(laptop.info, desktop.info), read.pcs.map { it.info })
        assertEquals(desktop.info.id, read.selected)
        assertNotNull(read.current())
        val preferences = context.getSharedPreferences("paired_devices", 0)
        for (broken in listOf("", "{", "{\"pcs\":[{}]}", "{\"pcs\":[{\"spki\":\"%\"}]}", "[]")) {
            assertTrue(preferences.edit().putString("state", broken).commit())
            assertNull(store.read().current())
        }
    }
}
