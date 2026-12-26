package dev.linkable.core.notification

import kotlin.random.Random
import org.junit.Assert.assertEquals
import org.junit.Test

/**
 * Random histories in a [FreshnessWorld]. A failure prints the shortest history that shows it.
 *
 * The normal run is short and always the same. For a long one with other seeds:
 * `./gradlew :core:test --tests '*FreshnessSimulationTest' -Plinkable.simulation=SECONDS`
 */
class FreshnessSimulationTest {
    @Test fun nothingIsLostRepeatedOrOld() {
        val seconds = System.getProperty("linkable.simulation")?.toLong()
        val failures = LinkedHashMap<String, Pair<Int, List<Step>>>()
        var histories = 0
        val end = System.nanoTime() + (seconds ?: 0) * 1_000_000_000
        var seed = if (seconds == null) 1 else System.nanoTime().toInt()
        while (if (seconds == null) seed <= SHORT_RUN else System.nanoTime() < end) {
            val history = history(Random(seed++))
            histories++
            val wrong = play(history) ?: continue
            val (count, known) = failures[wrong.what] ?: (0 to history)
            val shortest = if (count < 40) shorten(history, wrong.what) else known
            failures[wrong.what] = count + 1 to if (count == 0 || shortest.size < known.size) shortest else known
        }
        if (seconds != null) println("$histories histories, ${failures.values.sumOf { it.first }} failures")
        val report = failures.map { (what, found) -> "${found.first} times $what\n  ${found.second.joinToString()}\n  ${play(found.second)?.message}" }
        assertEquals("$histories histories", "", report.joinToString("\n"))
    }

    private fun play(history: List<Step>): Wrong? = try {
        val world = FreshnessWorld()
        history.forEach(world::run)
        world.settleDown()
        null
    } catch (wrong: Wrong) {
        wrong
    }

    private fun shorten(history: List<Step>, what: String): List<Step> {
        var current = history
        var index = 0
        while (index < current.size) {
            val shorter = current.filterIndexed { i, _ -> i != index }
            if (play(shorter)?.what == what) current = shorter else index++
        }
        return if (current.size == history.size) current else shorten(current, what)
    }

    private fun history(random: Random) = listOf(Step.Connect) + List(random.nextInt(3, 45)) { step(random) }

    private fun step(random: Random): Step {
        val key = KEYS.random(random)
        val word = listOf("one", "two", "three", "one", "").random(random)
        return when (random.nextInt(100)) {
            in 0..11 -> Step.Text(listOf("a", "a", "b", "own").random(random), word, listOf(0L, 0L, 0L, 121L).random(random), random.nextInt(8) > 0)
            in 12..17 -> Step.Chat("chat", word, listOf(0L, 0L, 0L, 300L, 43_300L).random(random))
            in 18..21 -> Step.Line("lines", word)
            in 22..24 -> Step.Child(listOf("c1", "c2").random(random), word)
            in 25..27 -> Step.Summary(word)
            in 28..34 -> Step.Repeat(key, oldCall = random.nextInt(4) == 0)
            in 35..42 -> Step.Remove(key)
            in 43..52 -> Step.Pass(listOf(1L, 2L, 20L, 59L, 60L, 119L, 121L, 3_600L, 43_200L).random(random))
            in 53..54 -> Step.SetClock(listOf(-86_400L, -301L, 301L, 86_400L).random(random))
            in 55..56 -> Step.Policy(random.nextBoolean(), listOf(emptySet(), setOf("mail"), setOf("other")).random(random))
            57 -> Step.Permit(random.nextBoolean())
            in 58..61 -> Step.Disconnect(heard = random.nextBoolean())
            in 62..66 -> Step.Connect
            in 67..69 -> Step.Detach
            in 70..73 -> Step.Attach
            in 74..75 -> Step.Save
            76 -> Step.Die(reboot = random.nextInt(3) == 0)
            in 77..87 -> Step.Answers
            else -> Step.Write(listOf(1, 1, 10).random(random))
        }
    }

    private companion object {
        const val SHORT_RUN = 4_000
        val KEYS = listOf("a", "a", "b", "chat", "lines", "c1", "c2", "summary")
    }
}
