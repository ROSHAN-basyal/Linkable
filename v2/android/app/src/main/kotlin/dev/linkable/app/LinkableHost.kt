package dev.linkable.app

import dev.linkable.core.api.Linkable

/** The application object; it owns the connection, the activity only looks at it. */
interface LinkableHost {
    val linkable: Linkable
}
