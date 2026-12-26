package dev.linkable.core.terminal

import dev.linkable.core.api.TerminalLink
import dev.linkable.core.features.FeatureRoute
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.StateFlow

/** Opens live views. Give it a scope off the main thread: a busy terminal produces thousands of frames. */
class TerminalClient(private val scope: CoroutineScope, private val route: StateFlow<FeatureRoute?>) {
    /** The view belongs to this PC for good, also while it is away. Null means the first one that connects. */
    fun open(id: String, pcId: String?): TerminalLink = TerminalViewer(scope, route, pcId, id)
}
