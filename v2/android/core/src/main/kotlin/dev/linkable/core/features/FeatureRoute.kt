package dev.linkable.core.features

import dev.linkable.core.protocol.Role
import dev.linkable.core.transport.PeerConnection

/**
 * Where file and terminal connections go. They have their own connections and outlive the control connection, so losing
 * that one only sets [online] to false: what runs may go on, but nothing new is tried until the PC is back.
 *
 * [open] must stay the same object for as long as the PC stays the same; a different one means a different PC.
 */
data class FeatureRoute(
    val pcId: String,
    val files: Boolean,
    val terminals: Boolean,
    val online: Boolean,
    val open: suspend (Role) -> PeerConnection,
)
