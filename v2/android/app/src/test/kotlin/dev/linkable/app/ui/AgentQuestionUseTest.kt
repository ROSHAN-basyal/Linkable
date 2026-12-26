package dev.linkable.app.ui

import androidx.activity.ComponentActivity
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.hasSetTextAction
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.text.AnnotatedString
import dev.linkable.app.demo.Demo
import dev.linkable.app.demo.DemoLinkable
import dev.linkable.app.ui.theme.LinkableTheme
import dev.linkable.core.api.AgentPrompt
import dev.linkable.core.protocol.AgentAnswer
import dev.linkable.core.protocol.AgentChoice
import dev.linkable.core.protocol.AgentQuestion
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.RuntimeEnvironment
import org.robolectric.annotation.GraphicsMode

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
class AgentQuestionUseTest {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    @Test fun buttonSendsTheChoiceId() {
        val linkable = open(
            AgentQuestion(
                "first", prompt = "Proceed?", choices = listOf(AgentChoice("yes", "Yes"), AgentChoice("no", "No")),
                allowText = false,
            ),
        )
        rule.onNodeWithText("No").performClick()
        checkAnswer(linkable, AgentAnswer("first", choice = "no"))
    }

    @Test fun fieldSendsTheWrittenAnswer() {
        val linkable = open(
            AgentQuestion(
                "second", prompt = "What next?", choices = listOf(AgentChoice("retry", "Retry"), AgentChoice("stop", "Stop")),
                allowText = true,
            ),
            // Robolectric never idles with this text field in a separate Android window.
            modal = false,
        )
        // Exercise the field's edit action without opening Robolectric's soft keyboard.
        rule.onNode(hasSetTextAction()).performSemanticsAction(SemanticsActions.SetText) {
            check(it(AnnotatedString("Try again tomorrow")))
        }
        rule.onNodeWithText("Send answer").performClick()
        checkAnswer(linkable, AgentAnswer("second", text = "Try again tomorrow"))
    }

    private fun open(question: AgentQuestion, modal: Boolean = true): DemoLinkable {
        RuntimeEnvironment.setQualifiers("w411dp-h891dp-420dpi")
        val linkable = DemoLinkable(Demo.connected.copy(agentPrompt = AgentPrompt("pc", question)))
        rule.setContent {
            val state by linkable.state.collectAsState()
            LinkableTheme(false) {
                state.agentPrompt?.let { prompt ->
                    val respond = { choice: String?, text: String? -> linkable.answerAgent(prompt, choice, text) }
                    if (modal) AgentQuestionDialog(prompt, respond) else AgentQuestionContent(prompt, respond)
                }
            }
        }
        return linkable
    }

    private fun checkAnswer(linkable: DemoLinkable, answer: AgentAnswer) {
        rule.runOnIdle {
            assertEquals(listOf(answer), linkable.agentAnswers)
            assertEquals(null, linkable.state.value.agentPrompt)
            assertEquals(emptyList<ByteArray>(), linkable.links.values.flatMap { it.sent })
        }
    }
}
