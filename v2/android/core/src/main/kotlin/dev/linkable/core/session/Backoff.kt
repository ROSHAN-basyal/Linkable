package dev.linkable.core.session

import kotlin.random.Random

/** Waiting times between attempts: quick at first, never faster than every 30 s once the other side stays away. */
class Backoff(private val jitter: (Long) -> Long = { it + Random.nextLong(-it / 5, it / 5 + 1) }) {
    var failures = 0
        private set

    fun next(): Long {
        val base = STEPS[failures.coerceAtMost(STEPS.lastIndex)]
        failures++
        // Many devices that lost the same PC must not come back in step.
        return jitter(base).coerceIn(base * 4 / 5, base * 6 / 5)
    }

    fun reset() {
        failures = 0
    }

    private companion object {
        val STEPS = longArrayOf(500, 1_000, 2_000, 5_000, 10_000, 30_000)
    }
}
