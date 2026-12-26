package dev.linkable.app

import android.os.Looper
import org.robolectric.Shadows.shadowOf

/** Runs the main thread until [condition] holds, because part of the work happens on other threads. */
internal fun eventually(what: String, condition: () -> Boolean) {
    val end = System.nanoTime() + 5_000_000_000
    while (System.nanoTime() < end) {
        shadowOf(Looper.getMainLooper()).idle()
        if (condition()) return
        Thread.sleep(5)
    }
    throw AssertionError("Not within five seconds: $what")
}
