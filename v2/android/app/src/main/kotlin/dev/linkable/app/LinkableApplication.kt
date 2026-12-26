package dev.linkable.app

import android.app.Application
import android.content.Context
import dev.linkable.core.api.Linkable

class LinkableApplication : Application(), LinkableHost {
    internal val graph by lazy { AppGraph(this) }
    override val linkable: Linkable get() = graph
}

internal val Context.appGraph: AppGraph
    get() = (applicationContext as LinkableApplication).graph
