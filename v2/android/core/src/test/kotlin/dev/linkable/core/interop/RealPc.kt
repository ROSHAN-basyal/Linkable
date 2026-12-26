package dev.linkable.core.interop

import java.io.Closeable
import java.io.DataInputStream
import java.io.EOFException
import java.io.File
import java.net.StandardProtocolFamily
import java.net.UnixDomainSocketAddress
import java.nio.ByteBuffer
import java.nio.channels.Channels
import java.nio.channels.SocketChannel
import java.nio.file.Files
import java.nio.file.attribute.PosixFilePermissions
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.put

/**
 * The real daemon in a home of its own, without D-Bus and thus without popups on the desktop of whoever runs the tests.
 * [program] gets a folder and has to start the daemon there with loopback allowed, on a free port and unannounced.
 */
internal class RealPc(private val program: String) : Closeable {
    // The path of a Unix socket can have about 100 characters only.
    val home: File = Files.createTempDirectory(
        "lk", PosixFilePermissions.asFileAttribute(PosixFilePermissions.fromString("rwx------")),
    ).toFile()
    private val socket = File(home, "run/linkable/daemon.sock")
    private val started = CopyOnWriteArrayList<Process>()
    @Volatile private var daemon = start()

    fun restart() {
        stop(daemon)
        daemon = start()
    }

    private fun start(): Process {
        val process = process(program, home.path)
        eventually("the daemon runs") {
            check(process.isAlive) { "The daemon has stopped: " + File(home, "log").readText() }
            runCatching { state() }.isSuccess
        }
        return process
    }

    /** Shares a terminal just like a user does. Python provides the window that it needs. */
    fun shareTerminal(linkable: String) {
        val window = "import pty, sys; pty.spawn(['/bin/sh', '-c', 'stty cols 100 rows 30; exec \"\$1\"', 'sh', sys.argv[1]])"
        check(process("python3", "-c", window, linkable).isAlive)
    }

    private fun process(vararg command: String): Process {
        val builder = ProcessBuilder(*command).redirectErrorStream(true)
            .redirectOutput(ProcessBuilder.Redirect.appendTo(File(home, "log")))
        val path = builder.environment()["PATH"].orEmpty()
        builder.environment().clear()
        builder.environment() += mapOf(
            "PATH" to path, "HOME" to home.path, "SHELL" to "/bin/sh", "TERM" to "xterm-256color", "PS1" to "$ ", "LANG" to "C.UTF-8",
            "XDG_RUNTIME_DIR" to File(home, "run").path, "XDG_CONFIG_HOME" to File(home, "config").path,
            "XDG_CACHE_HOME" to File(home, "cache").path, "LINKABLE_TEST_LOOPBACK" to "1",
        )
        return builder.start().also(started::add)
    }

    fun state(): JsonObject = request("state").jsonObject

    fun request(command: String, arguments: JsonObject = JsonObject(emptyMap())): JsonElement {
        SocketChannel.open(StandardProtocolFamily.UNIX).use { channel ->
            check(channel.connect(UnixDomainSocketAddress.of(socket.path)))
            val body = buildJsonObject {
                put("t", "req")
                put("id", 1)
                put("cmd", command)
                put("args", arguments)
            }.toString().encodeToByteArray()
            val frame = ByteBuffer.allocate(5 + body.size).putInt(body.size + 1).put(1).put(body).flip()
            while (frame.hasRemaining()) check(channel.write(frame) > 0)
            val input = DataInputStream(Channels.newInputStream(channel))
            val answer = ByteArray(input.readInt()).also(input::readFully)
            val json = Json.parseToJsonElement(answer.decodeToString(1)).jsonObject
            if (json["ok"]?.jsonPrimitive?.content != "true") throw EOFException("Refused: ${json["error"]}")
            return json["data"] ?: JsonObject(emptyMap())
        }
    }

    override fun close() {
        started.forEach(::stop)
        // Terminals outlive the window they were started in, by design.
        for (host in File(home, "run/linkable/terms").listFiles().orEmpty()) {
            val pid = ProcessHandle.allProcesses().filter { it.info().commandLine().orElse("").contains(host.nameWithoutExtension) }
            pid.forEach { check(it.destroy() || !it.isAlive) }
        }
        check(home.deleteRecursively()) { "Cannot remove $home" }
    }

    private fun stop(process: Process) {
        process.destroy()
        if (!process.waitFor(5, TimeUnit.SECONDS)) process.destroyForcibly().waitFor()
    }
}

internal fun eventually(what: String, condition: () -> Boolean) {
    val end = System.nanoTime() + TimeUnit.SECONDS.toNanos(10)
    while (System.nanoTime() < end) {
        if (condition()) return
        Thread.sleep(20)
    }
    throw AssertionError("Not within ten seconds: $what")
}
