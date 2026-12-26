package dev.linkable.app.ui

import androidx.activity.ComponentActivity
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import dev.linkable.app.demo.Demo
import dev.linkable.app.demo.DemoLinkable
import dev.linkable.core.api.PairingError
import dev.linkable.core.api.PairingState
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class PairingUseTest {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    @Test fun leavingFinishedPairingClearsItsState() {
        RuntimeEnvironment.setQualifiers("w411dp-h891dp-420dpi")
        val linkable = DemoLinkable(Demo.connected.copy(pcs = emptyList(), pairing = PairingState.Failed(PairingError.Unreachable)))
        Stage(rule).open(linkable)
        rule.onNodeWithText("Try again").performClick()
        assertEquals(PairingState.Searching(Demo.found), linkable.state.value.pairing)
        rule.runOnUiThread { linkable.confirmPairing() }
        rule.onNodeWithText("Continue").performClick()
        assertEquals(PairingState.Idle, linkable.state.value.pairing)
    }
}
