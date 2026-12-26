package dev.linkable.app.ui

import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithContentDescription
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.onRoot
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import com.github.takahirom.roborazzi.ExperimentalRoborazziApi
import com.github.takahirom.roborazzi.RoborazziOptions
import com.github.takahirom.roborazzi.captureRoboImage
import com.github.takahirom.roborazzi.captureScreenRoboImage
import dev.linkable.app.demo.Demo
import dev.linkable.app.demo.DemoLink
import dev.linkable.app.demo.DemoLinkable
import dev.linkable.app.demo.DemoScreens
import dev.linkable.core.api.Allowed
import dev.linkable.core.api.Connection
import dev.linkable.core.api.LinkableState
import dev.linkable.core.api.OfflineReason
import dev.linkable.core.api.PairedPc
import dev.linkable.core.api.PairingError
import dev.linkable.core.api.PairingState
import dev.linkable.core.api.PhoneStatus
import dev.linkable.core.api.TerminalStatus.Phase
import java.util.Locale
import java.util.TimeZone
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TestName
import org.junit.runner.RunWith
import org.robolectric.ParameterizedRobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode

/** Every screen and state, light and dark. Record with `./gradlew :app:recordRoborazziDebug`, then look at the pictures. */
@RunWith(ParameterizedRobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class ScreenshotTest(private val look: Look) {
    enum class Look(val qualifiers: String, val dark: Boolean, val fontScale: Float) {
        Light("w411dp-h891dp-420dpi", false, 1f),
        Dark("w411dp-h891dp-night-420dpi", true, 1f),
        LargeFont("w360dp-h740dp-420dpi", false, 2f),
        Landscape("w891dp-h411dp-land-night-420dpi", true, 1f),
        Tablet("w900dp-h1100dp-240dpi", false, 1f),
    }

    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()
    @get:Rule val name = TestName()
    private val stage by lazy { Stage(rule) }

    /** Large text, a phone on its side and a tablet only where they can go wrong in their own way. */
    private fun worthLookingAt(test: String) = when (look) {
        Look.Light, Look.Dark -> true
        Look.LargeFont, Look.Landscape -> test !in sameAsOthers
        Look.Tablet -> test in onTablet
    }

    @Before fun sameEverywhere() {
        assumeTrue(worthLookingAt(name.methodName.substringBefore('[')))
        Locale.setDefault(Locale.US)
        TimeZone.setDefault(TimeZone.getTimeZone("UTC"))
        RuntimeEnvironment.setQualifiers(look.qualifiers)
        RuntimeEnvironment.setFontScale(look.fontScale)
    }

    @OptIn(ExperimentalRoborazziApi::class)
    private fun shoot(name: String, window: Boolean = false) {
        val file = "src/test/screenshots/$name-${look.name.lowercase()}.png"
        val options = RoborazziOptions(recordOptions = RoborazziOptions.RecordOptions(resizeScale = .5))
        if (window) captureScreenRoboImage(file, options) else rule.onRoot().captureRoboImage(file, options)
    }

    private fun open(state: LinkableState = Demo.connected, prepare: ((dev.linkable.core.api.TerminalInfo) -> DemoLink)? = null) =
        stage.open(DemoLinkable(state).apply { prepare?.let { this.prepare = it } }, look.dark)

    private val connected = Demo.connected
    private fun offline(reason: OfflineReason) = connected.copy(connection = Connection.Offline(reason, null))

    @Test fun terminal() { open(); shoot("terminal") }

    @Test fun terminalTyping() {
        open(connected.copy(terminals = listOf(Demo.claude.copy(attention = false), Demo.cargo, Demo.shell)))
        stage.keyboard(if (look == Look.Landscape) 200 else 290)
        shoot("terminal-typing")
    }

    @Test fun terminalShell() {
        open(connected.copy(terminals = listOf(Demo.shell)))
        stage.keyboard(if (look == Look.Landscape) 200 else 290)
        shoot("terminal-shell")
    }

    @Test fun terminalSizedForPc() {
        open(connected.copy(terminals = listOf(Demo.cargo.copy(title = "~ · htop", program = "htop"), Demo.shell))) { info ->
            if (info.id == Demo.cargo.id) DemoLink(info, content = DemoScreens::wide, pcSize = 150 to 42) else DemoLink(info)
        }
        stage.settle()
        shoot("terminal-pc-size")
    }

    @Test fun terminalLightPc() {
        open(connected.copy(terminals = listOf(Demo.cargo.copy(dark = false), Demo.shell)))
        shoot("terminal-light-pc")
    }

    @Test fun terminalReconnecting() { open(); stage.linkable.state.value = connected.copy(connection = Connection.Connecting); stage.settle(); shoot("terminal-reconnecting") }

    @Test fun terminalPcGone() { open(); stage.linkable.state.value = offline(OfflineReason.PcNotFound); stage.settle(); shoot("terminal-pc-gone") }

    @Test fun terminalEnded() {
        open(connected.copy(terminals = listOf(Demo.cargo, Demo.shell))) { DemoLink(it, exitCode = 1) }
        rule.runOnUiThread { stage.linkable.links.values.forEach { it.status.value = it.status.value.copy(phase = Phase.Ended) } }
        stage.settle()
        shoot("terminal-ended")
    }

    @Test fun terminalMenu() { open(); rule.onNodeWithContentDescription("Terminal menu").performClick(); stage.settle(); shoot("terminal-menu", window = true) }

    @Test fun terminalEnd() {
        open()
        rule.onNodeWithContentDescription("Terminal menu").performClick()
        rule.onNodeWithText("End terminal").performClick()
        stage.settle()
        shoot("terminal-end", window = true)
    }

    @Test fun terminalPasteLines() {
        open(connected.copy(terminals = listOf(Demo.shell))) { DemoLink(it, bracketedPaste = false) }
        rule.runOnUiThread { stage.input().paste("cd api\ngit pull\ncargo test\n") }
        stage.settle()
        shoot("terminal-paste-lines", window = true)
    }

    @Test fun terminalOpening() { open(connected.copy(terminals = listOf(Demo.shell))) { DemoLink(it, phase = Phase.Connecting) }; shoot("terminal-opening") }

    @Test fun noTerminals() { open(connected.copy(terminals = emptyList())); shoot("no-terminals") }

    @Test fun terminalsNotAllowed() {
        open(connected.copy(connection = Connection.Connected(0, Allowed(true, true, false))))
        shoot("terminals-not-allowed")
    }

    @Test fun offlineNoWifi() { open(offline(OfflineReason.NoWifi).copy(terminals = emptyList())); shoot("offline-no-wifi") }

    @Test fun offlineNotTrusted() { open(offline(OfflineReason.NotTrusted).copy(terminals = emptyList())); shoot("offline-not-trusted") }

    private fun go(place: String) { rule.onNodeWithText(place).performClick(); stage.settle() }

    @Test fun files() { open(); go("Files"); shoot("files") }

    @Test fun filesEmpty() { open(connected.copy(transfers = emptyList())); go("Files"); shoot("files-empty") }

    @Test fun filesOffline() { open(offline(OfflineReason.PcNotFound)); go("Files"); shoot("files-offline") }

    @Test fun notifications() { open(); go("Notifications"); shoot("notifications") }

    @Test fun notificationsNoAccess() {
        open(connected.copy(phone = PhoneStatus(false, false)))
        go("Notifications")
        shoot("notifications-no-access")
    }

    @Test fun notificationsOff() {
        open(connected.copy(notifications = connected.notifications.copy(on = false, apps = connected.notifications.apps.take(3))))
        go("Notifications")
        shoot("notifications-off")
    }

    @Test fun pc() {
        open(connected.copy(pcs = connected.pcs + PairedPc("other", "office-desktop", null), phone = PhoneStatus(true, false)))
        go("Files")
        rule.onNodeWithText("my-laptop").performClick()
        stage.settle()
        shoot("pc")
    }

    private fun unpaired(pairing: PairingState) = connected.copy(
        pcs = emptyList(), currentPcId = null, connection = Connection.NoPc, terminals = emptyList(), pairing = pairing,
        phone = PhoneStatus(false, false),
    )

    @Test fun pairSearch() { open(unpaired(PairingState.Searching(Demo.found))); shoot("pair-search") }

    @Test fun pairNothingFound() {
        open(unpaired(PairingState.Searching(emptyList())))
        rule.mainClock.advanceTimeBy(11_000)
        shoot("pair-nothing-found")
    }

    @Test fun pairStart() { open(unpaired(PairingState.Searching(Demo.found.filter { !it.ready }))); shoot("pair-start") }

    @Test fun pairAddress() {
        open(unpaired(PairingState.Searching(emptyList())))
        rule.onNodeWithText("Enter an address").performScrollTo().performClick()
        stage.settle()
        shoot("pair-address")
    }

    @Test fun pairCompare() { open(unpaired(PairingState.Compare("my-laptop", "047291", false))); shoot("pair-compare") }

    @Test fun pairConfirmed() { open(unpaired(PairingState.Compare("my-laptop", "047291", true))); shoot("pair-confirmed") }

    @Test fun pairDone() { open(unpaired(PairingState.Done("my-laptop"))); shoot("pair-done") }

    @Test fun pairAllowed() {
        open(unpaired(PairingState.Done("my-laptop")))
        stage.linkable.state.value = unpaired(PairingState.Done("my-laptop")).copy(phone = PhoneStatus(true, true))
        stage.settle()
        shoot("pair-allowed")
    }

    @Test fun pairFailed() { open(unpaired(PairingState.Failed(PairingError.NotOpenOnPc))); shoot("pair-failed") }

    companion object {
        val sameAsOthers = setOf(
            "terminalLightPc", "terminalReconnecting", "terminalEnded", "terminalOpening",
            "offlineNotTrusted", "filesEmpty", "filesOffline", "notificationsOff",
            "pairNothingFound", "pairConfirmed", "pairAllowed", "pairFailed",
        )
        val onTablet = setOf("terminal", "noTerminals", "files", "notifications", "pc", "pairDone")

        @JvmStatic
        @ParameterizedRobolectricTestRunner.Parameters(name = "{0}")
        fun looks() = Look.entries.map { arrayOf(it) }
    }
}
