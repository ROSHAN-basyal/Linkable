package dev.linkable.app.ui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import dev.linkable.app.R
import dev.linkable.app.ui.theme.Linkable
import dev.linkable.core.api.AgentPrompt
import dev.linkable.core.api.MAX_AGENT_ANSWER_BYTES

@Composable
internal fun AgentQuestionDialog(prompt: AgentPrompt, respond: (choice: String?, text: String?) -> Unit) {
    Dialog(onDismissRequest = { respond(null, null) }, properties = DialogProperties(dismissOnClickOutside = false)) {
        AgentQuestionContent(prompt, respond)
    }
}

@Composable
internal fun AgentQuestionContent(prompt: AgentPrompt, respond: (choice: String?, text: String?) -> Unit) {
    val question = prompt.question
    var answer by remember(prompt) { mutableStateOf("") }
    val tooLong = answer.encodeToByteArray().size > MAX_AGENT_ANSWER_BYTES
    Surface(shape = Linkable.slab, color = Linkable.colors.raised) {
        Column(Modifier.padding(24.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text(stringResource(R.string.agent_question), style = Linkable.heading)
            Column(
                Modifier.weight(1f, fill = false).verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Text(question.prompt, style = Linkable.row)
                for (choice in question.choices) {
                    SecondaryButton(choice.label, { respond(choice.id, null) }, Modifier.fillMaxWidth())
                }
                if (question.allowText) {
                    OutlinedTextField(
                        value = answer,
                        onValueChange = { answer = it },
                        modifier = Modifier.fillMaxWidth(),
                        maxLines = 4,
                        label = { Text(stringResource(R.string.agent_your_answer)) },
                        isError = tooLong,
                        supportingText = if (tooLong) {
                            { Text(stringResource(R.string.agent_answer_too_long)) }
                        } else null,
                    )
                }
            }
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.End)) {
                QuietButton(stringResource(R.string.cancel), { respond(null, null) }, color = Linkable.colors.ink)
                if (question.allowText) {
                    PrimaryButton(
                        stringResource(R.string.agent_send_answer),
                        { respond(null, answer) },
                        enabled = answer.isNotBlank() && !tooLong,
                    )
                }
            }
        }
    }
}
