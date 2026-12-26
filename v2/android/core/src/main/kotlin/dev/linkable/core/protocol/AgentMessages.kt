package dev.linkable.core.protocol

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable @SerialName("agent_ready")
data object AgentReady : Message()

@Serializable @SerialName("agent_notice")
data class AgentNotice(val id: String, val term: String? = null, val title: String, val body: String) : Message()

@Serializable @SerialName("agent_question")
data class AgentQuestion(
    val id: String,
    val term: String? = null,
    val prompt: String,
    val choices: List<AgentChoice>,
    @SerialName("allow_text") val allowText: Boolean,
) : Message()

@Serializable
data class AgentChoice(val id: String, val label: String) {
    override fun toString() = "AgentChoice"
}

@Serializable @SerialName("agent_answer")
data class AgentAnswer(val id: String, val choice: String? = null, val text: String? = null) : Message()

@Serializable @SerialName("agent_question_clear")
data class AgentQuestionClear(val id: String) : Message()
