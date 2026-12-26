package dev.linkable.app.demo

/** Terminal contents for the demo and for the screenshots. */
object DemoScreens {
    private const val E = "\u001b["

    val claude = listOf(
        "${E}1m~/Linkable-v2${E}0m ${E}32mphone-ui${E}0m",
        "${E}2m$${E}0m claude",
        "",
        "${E}38;2;215;119;87m✻${E}0m ${E}1mClaude Code${E}0m ${E}2mv2.4.1${E}0m",
        "",
        "${E}2m❯${E}0m make the retry button work when the",
        "  PC comes back",
        "",
        "⏺ The button calls ${E}36mretryTransfer${E}0m, but the queue",
        "  drops failed items first. I'll keep them.",
        "",
        "⏺ ${E}1mUpdate${E}0m(core/files/Queue.kt)",
        "  ⎿  Added ${E}1m3${E}0m lines, removed ${E}1m1${E}0m line",
        "     ${E}2m41${E}0m    fun fail(id: String) {",
        "     ${E}2m42${E}0m ${E}48;2;70;30;28m-    items.remove(id)              ${E}0m",
        "     ${E}2m42${E}0m ${E}48;2;28;60;40m+    items[id] = Failed            ${E}0m",
        "",
        "⏺ ${E}1mBash${E}0m(./gradlew :core:test)",
        "",
        "${E}38;2;120;150;230m──────────────────────────────────────────────${E}0m",
        " ${E}1mBash command${E}0m",
        "",
        "   ./gradlew :core:test",
        "",
        " Do you want to proceed?",
        " ${E}36m❯ 1. Yes${E}0m",
        "   2. Yes, and don't ask again",
        "   3. No, and tell Claude what to do",
    )

    val cargo = listOf(
        "${E}1;32mme@my-laptop${E}0m:${E}1;34m~/api${E}0m$ cargo test",
        "${E}1;32m   Compiling${E}0m serde v1.0.219",
        "${E}1;32m   Compiling${E}0m tokio v1.47.1",
        "${E}1;32m   Compiling${E}0m api v0.3.0 (/home/me/api)",
        "${E}1;33mwarning${E}0m${E}1m: unused variable: `key`${E}0m",
        "  ${E}1;34m-->${E}0m src/routes.rs:88:9",
        "   ${E}1;34m|${E}0m",
        "${E}1;34m88${E}0m ${E}1;34m|${E}0m     let key = read_key()?;",
        "   ${E}1;34m|${E}0m         ${E}1;33m^^^ help: try `_key`${E}0m",
        "",
        "${E}1;32m    Finished${E}0m test profile in 14.2s",
        "",
        "running 12 tests",
        "test auth::expired_token ... ${E}32mok${E}0m",
        "test auth::wrong_key ... ${E}32mok${E}0m",
        "test routes::health ... ${E}32mok${E}0m",
        "test routes::upload_large ... ",
    )

    val shell = listOf("${E}1;32mme@my-laptop${E}0m:${E}1;34m~/notes${E}0m$ ")

    /** A wide program, the way it looks while the PC still has the size. */
    fun wide(columns: Int, rows: Int): List<String> = buildList {
        add("${E}7m" + "  PID USER      PRI  NI  VIRT   RES   SHR S  CPU%  MEM%   TIME+  Command".padEnd(columns) + "${E}0m")
        val names = listOf("gnome-shell", "firefox", "java -Xmx2g org.gradle.launcher", "claude", "cargo test", "linkable daemon", "ptyxis", "systemd --user")
        for (row in 1 until rows) {
            val name = names[row % names.size]
            add(
                "%5d ${E}2mme${E}0m         20   0 %5dM %4dM  %3dM S  ${E}32m%4.1f${E}0m  %4.1f  0:%02d.%02d  %s".format(
                    1200 + row * 37, 900 + row * 71 % 4000, 30 + row * 13 % 900, 10 + row * 7 % 90,
                    (rows - row) * 0.7, row * .3 % 9, row % 60, row * 17 % 100, name,
                ),
            )
        }
    }
}

fun List<String>.toScreen(): ByteArray = joinToString("\r\n").toByteArray()
