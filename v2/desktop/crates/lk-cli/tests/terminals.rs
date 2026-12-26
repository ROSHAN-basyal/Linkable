//! Shared terminals from the outside: the real program in simulated windows, and phones.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use lk_proto::msg::{FromHost, Owner, TermKind, ToHost};
use lk_term::testing::Terminal;
use std::fs;
use std::io::Write;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};
use support::{Env, PROMPT, Window, wait_until};

fn not_empty(lines: Vec<String>) -> Vec<String> {
    lines.into_iter().filter(|line| !line.is_empty()).collect()
}

#[test]
fn a_shared_terminal_looks_like_any_other() {
    let env = Env::new();
    env.program("colours", r"printf '\033[1;31mred\033[0m \033[4:3;58:2::1:2:3mcurly\033[0m \033]8;;https://a.test\033\\link\033]8;;\033\\\n'");
    env.program("rows", "i=0; while [ $i -lt 60 ]; do echo row $i; i=$((i+1)); done");
    env.program("title", r"printf '\033]2;a title\007\033[?2004h\033[5 q'");
    env.program("full", r"printf '\033[?1049h\033[2J\033[3;5Hfull screen\033[?1049l'");

    let mut shared = env.share(80, 24);
    let mut terminal = Terminal::new(80, 24);
    terminal.print(format!("{}\r\n", shared.terminal.text()[0]).as_bytes());
    let mut plain = Window::open_in(terminal, env.external("/bin/sh"), 80, 24);
    plain.wait_for_line(PROMPT);
    for command in ["colours", "echo 漢字 🙂 e\u{301}", "rows", "title", "full", "printf 'no newline'; echo"] {
        plain.run(command);
        shared.run(command);
        assert_eq!(shared.terminal.all_text(), plain.terminal.all_text(), "after {command}");
    }
    // The window changes its size, also below a full screen program.
    for (cols, rows) in [(60, 30), (100, 12), (33, 40), (80, 24)] {
        for window in [&mut plain, &mut shared] {
            window.resize(cols, rows);
            window.settle();
            window.run("stty size");
        }
        assert_eq!(shared.terminal.all_text(), plain.terminal.all_text(), "at {cols}x{rows}");
        assert_eq!(shared.terminal.cursor(), plain.terminal.cursor());
    }
    shared.input(b"exit\r");
    assert!(shared.wait().success());
    assert!(shared.terminal.is_as_usual(), "a mode or the title was left behind");
}

#[test]
fn environment_and_settings_are_those_of_the_window() {
    let env = Env::new();
    fs::create_dir(env.path("work")).unwrap();
    let mut command = env.external("/bin/sh");
    // As if the user had typed `linkable` in a shell with its own settings.
    let script = format!(
        "stty intr ^A -ixon; umask 027; ulimit -n 200; export PS1='{PROMPT} '; exec {}",
        env!("CARGO_BIN_EXE_linkable")
    );
    command.args(["-c", &script]).env("TEST_FLAG", "kept").env("INVOCATION_ID", "mine").current_dir(env.path("work"));
    let mut window = Window::open(command, 90, 25);
    window.wait_for_line(PROMPT);
    let before = window.settings();
    let id = env.only_id();
    window.run("echo $TEST_FLAG $LINKABLE_TERM_ID $INVOCATION_ID ${PWD##*/} $(umask) $(ulimit -n)");
    window.wait_for_line(&format!("kept {id} mine work 0027 200"));
    window.run("stty -a | grep -o -e 'intr = [^;]*' -e '.ixon'");
    let text = window.terminal.text();
    assert!(text.contains(&"intr = ^A".to_owned()) && text.contains(&"-ixon".to_owned()), "{text:#?}");
    window.run("tty; ps -o sid=,pgid=,pid= -p $$ | awk '{ print ($1 == $2 && $2 == $3) }'");
    assert!(window.terminal.text().contains(&"1".to_owned()), "the shell leads its own session");

    // Inside, `linkable` only says so. A program with another terminal may share that one.
    window.run("linkable");
    window.wait_for_text("not found");
    window.run(&format!("{} && echo code $?", env!("CARGO_BIN_EXE_linkable")));
    window.wait_for_line("This terminal is already shared.");
    window.wait_for_line("code 0");

    assert_eq!(fs::metadata(env.socket(&id)).unwrap().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(env.path("run/linkable/terms")).unwrap().mode() & 0o777, 0o700);
    window.input(b"exit\r");
    window.wait();
    assert_ne!(before, window.settings(), "raw mode while it is shared");
    assert_eq!((window.settings().3[libc::VINTR], window.settings().0 & libc::IXON), (1, 0));
    assert_eq!(window.settings().2 & (libc::ICANON | libc::ECHO), libc::ICANON | libc::ECHO);
}

#[test]
fn exit_codes() {
    let env = Env::new();
    for (command, code) in [("exit 0", 0), ("exit 37", 37), ("kill -9 $$", 137), ("exec false", 1)] {
        let mut window = env.share(80, 24);
        let id = env.only_id();
        window.input(format!("{command}\r").as_bytes());
        assert_eq!(window.wait().code(), Some(code), "{command}");
        wait_until("the socket is gone", || !env.socket(&id).exists());
    }
    // A job in the background keeps the terminal open. That is no reason to wait for it.
    let mut window = env.share(80, 24);
    window.run("sleep 20 & jobs -p > pid");
    window.input(b"echo last; exit 3\r");
    let start = Instant::now();
    assert_eq!(window.wait().code(), Some(3));
    assert!(start.elapsed() < Duration::from_secs(1));
    window.wait_for_line("last");
    let pid = fs::read_to_string(env.path("pid")).unwrap();
    let _ = std::process::Command::new("kill").arg(pid.trim()).status();
}

#[test]
fn a_closed_window_can_be_opened_again() {
    let env = Env::new();
    let mut window = env.share(90, 25);
    let id = env.only_id();
    let mut observer = env.observe(&id);
    observer.wait_for(|info| info.pc_open && (info.cols, info.rows) == (90, 25));
    window.run("SURVIVES=yes; echo before; sleep 0.1");
    window.close();
    observer.wait_for(|info| !info.pc_open);

    // A part of the id is enough, and so is nothing when there is only one.
    for argument in [Some(&id[..3]), None] {
        let mut terminal = Terminal::new(70, 20);
        terminal.print(b"earlier\r\n$ linkable attach\r\n");
        let arguments: Vec<&str> = ["attach"].into_iter().chain(argument).collect();
        let mut again = Window::open_in(terminal, env.command(&arguments), 70, 20);
        observer.wait_for(|info| info.pc_open && (info.cols, info.rows) == (70, 20));
        again.settle();
        let text = not_empty(again.terminal.all_text());
        assert_eq!(text[..2], ["earlier", "$ linkable attach"]);
        assert!(text.contains(&"before".to_owned()), "{text:#?}");
        again.run("echo still $SURVIVES");
        again.wait_for_line("still yes");
        again.close();
        observer.wait_for(|info| !info.pc_open);
    }
    let output = env.output(&["stop", &id[..2]]);
    assert!(output.status.success(), "{output:?}");
    assert!(!env.socket(&id).exists());
}

#[test]
fn a_signal_ends_the_viewer_but_not_the_terminal() {
    let env = Env::new();
    let mut window = env.share(80, 24);
    let id = env.only_id();
    let before = window.settings();
    window.input(b"printf '\\033[?1049h\\033[?1000h\\033[31mfull'; cat\r");
    window.wait_for("the full screen program", |terminal| terminal.is_alternate());
    window.signal(libc::SIGTERM);
    assert_eq!(window.wait().code(), Some(128 + libc::SIGTERM));
    assert!(window.terminal.is_as_usual());
    assert_ne!(window.settings(), before);
    assert!(env.socket(&id).exists());
}

#[test]
fn the_window_is_given_back_when_the_host_dies() {
    let env = Env::new();
    let mut window = env.share(80, 24);
    window.run("echo $PPID > host");
    window.input(b"printf '\\033[?1049h\\033[?2004h\\033[4hx'; cat\r");
    window.wait_for("the full screen program", |terminal| terminal.is_alternate());
    let host = fs::read_to_string(env.path("host")).unwrap();
    assert!(std::process::Command::new("kill").args(["-9", host.trim()]).status().unwrap().success());
    assert_eq!(window.wait().code(), Some(1));
    window.wait_for_text("stopped unexpectedly");
    assert!(window.terminal.is_as_usual());
    // What it left behind does not get in the way.
    assert_eq!(String::from_utf8(env.output(&["list"]).stdout).unwrap(), "No shared terminals.\n");
}

#[test]
fn stop_kills_what_does_not_want_to_end() {
    let env = Env::new();
    env.program("stubborn", "trap '' HUP TERM INT; echo ready; while :; do sleep 0.2; done");
    let mut window = env.share(80, 24);
    let id = env.only_id();
    window.input(b"trap '' HUP; stubborn\r");
    window.wait_for_line("ready");
    let start = Instant::now();
    assert!(env.output(&["stop", &id]).status.success());
    assert!((Duration::from_secs(3)..Duration::from_secs(5)).contains(&start.elapsed()), "{:?}", start.elapsed());
    assert_eq!(window.wait().code(), Some(137));

    // Others end at once.
    let mut window = env.share(80, 24);
    let id = env.only_id();
    window.input(b"cat\r");
    window.settle();
    let start = Instant::now();
    assert!(env.output(&["stop", &id]).status.success());
    assert!(start.elapsed() < Duration::from_secs(1));
    window.wait();
}

#[test]
fn phone_input_and_legacy_resize_requests_leave_the_pc_window_alone() {
    let env = Env::new();
    let mut window = env.share(80, 24);
    let id = env.only_id();
    window.run("echo on the pc");
    let mut phone = env.phone(&id, 40, 15);
    phone.wait_for_line("on the pc");
    assert_eq!((phone.phone.size, phone.phone.owner), (Some((80, 24)), Some(Owner::Pc)));

    phone.tell(&ToHost::Take);
    phone.tell(&ToHost::Resize { cols: 42, rows: 16 });
    phone.input(b"stty size\r");
    phone.wait_for_line("24 80");
    window.wait_for_line("24 80");
    assert!(!window.terminal.is_alternate());

    window.resize(100, 30);
    window.settle();
    phone.wait_for("the size of the window", |phone| phone.owner == Some(Owner::Pc) && phone.size == Some((100, 30)));
    window.run("clear; stty size");
    window.wait_for_line("30 100");
    phone.wait_for_line("30 100");
    assert!(!window.terminal.is_alternate());
    let text = window.terminal.text();
    phone.wait_for("the same as the window", |phone| phone.text() == text);

    drop(phone);
    window.run("stty size");
    assert_eq!(not_empty(window.terminal.text()).iter().rev().nth(1).unwrap(), "30 100");
}

#[test]
fn output_while_the_window_changes_is_complete() {
    let env = Env::new();
    env.program("count", "i=1; while [ $i -le 600 ]; do echo n$i; i=$((i+1)); [ $((i % 20)) = 0 ] && sleep 0.01; done");
    let mut window = env.share(80, 24);
    let id = env.only_id();
    let mut phone = env.phone(&id, 30, 12);
    window.input(b"count\r");
    let sizes = [(60, 30), (100, 12), (33, 40), (80, 24), (70, 25), (120, 50)];
    for (turn, (cols, rows)) in sizes.into_iter().cycle().take(18).enumerate() {
        window.resize(cols, rows);
        if turn % 5 == 1 {
            phone.tell(&ToHost::Take);
        }
        window.show(Duration::from_millis(7));
        window.show(Duration::from_millis(7));
        window.show(Duration::from_millis(7));
    }
    window.input(b"\x15");
    window.wait_for_line("n600");
    window.run("echo end");
    let text = window.terminal.all_text();
    let mut rest = text.iter();
    let missing: Vec<_> = (1..=600).map(|n| format!("n{n}")).filter(|line| !rest.any(|other| other == line)).collect();
    assert!(missing.is_empty(), "missing: {missing:?}");
    let expected = window.terminal.text();
    phone.wait_for("the same screen including the next prompt", |phone| phone.text() == expected);
}

#[test]
fn a_large_file_does_not_wait_for_a_sleeping_phone() {
    let env = Env::new();
    let mut file = fs::File::create(env.path("large")).unwrap();
    for block in 0..200 {
        let lines: String = (0..1000)
            .map(|line| format!("\x1b[3{}mblock {block} line {line} and some more text\x1b[0m\n", line % 8))
            .collect();
        file.write_all(lines.as_bytes()).unwrap();
    }
    let mut window = env.share(100, 30);
    let id = env.only_id();
    let mut phone = env.phone(&id, 100, 30);
    phone.wait_for_line(PROMPT);
    let start = Instant::now();
    window.input(b"cat large; echo done\r");
    window.wait_for_line("done");
    println!("{:?} for {} bytes", start.elapsed(), fs::metadata(env.path("large")).unwrap().len());
    let host = fs::read_to_string("/proc/self/stat").map(|_| host_memory(&env, &mut window)).unwrap();
    assert!(host < 120 * 1024, "the host needs {host} KiB");

    // The phone did not read anything in the meantime. It continues with a snapshot.
    window.settle();
    let text = window.terminal.text();
    phone.wait_for("the end", |phone| phone.text() == text);
    assert!(phone.phone.snapshots >= 2);
    let (own, other) = (phone.phone.all_text(), window.terminal.all_text());
    assert_eq!(own[own.len() - 2000..], other[other.len() - 2000..]);
}

/// In KiB.
fn host_memory(env: &Env, window: &mut Window) -> u64 {
    window.run("echo $PPID > host");
    let host = fs::read_to_string(env.path("host")).unwrap();
    let status = fs::read_to_string(format!("/proc/{}/status", host.trim())).unwrap();
    let line = status.lines().find(|line| line.starts_with("VmHWM")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn programs_learn_the_colours_of_the_window() {
    let env = Env::new();
    // Asks for the background and shows what comes back.
    env.program("ask", "stty raw -echo min 0 time 10; printf '\\033]11;?\\007'; dd bs=64 count=1 2>/dev/null | tr -d '\\033\\007' > answer; stty sane; echo; echo answered");
    for (background, dark) in [((0x1d, 0x1d, 0x20), true), ((0xff, 0xff, 0xff), false)] {
        let mut terminal = Terminal::new(80, 24);
        terminal.set_background(background.0, background.1, background.2);
        let mut window = Window::open_in(terminal, env.command(&[]), 80, 24);
        window.wait_for_line(PROMPT);
        let id = env.only_id();
        let mut observer = env.observe(&id);
        observer.wait_for(|info| info.dark == Some(dark));
        window.input(b"ask\r");
        window.wait_for_line("answered");
        let answer = fs::read_to_string(env.path("answer")).unwrap();
        let hex = |part: u8| format!("{part:02x}{part:02x}");
        assert_eq!(answer, format!("]11;rgb:{}/{}/{}", hex(background.0), hex(background.1), hex(background.2)));
        // It is still known when there is no window any more.
        window.close();
        observer.wait_for(|info| !info.pc_open && info.dark == Some(dark));
        env.output(&["stop", &id]);
    }
}

#[test]
fn images_and_the_clipboard_are_for_the_window_only() {
    let env = Env::new();
    env.program("special", "printf '\\033]52;c;aGVsbG8=\\007'; printf '\\033_G'; head -c 200000 /dev/zero | tr '\\0' A; printf '\\033\\\\'; echo; echo after");
    let mut window = env.share(80, 24);
    let id = env.only_id();
    let mut phone = env.phone(&id, 80, 24);
    phone.wait_for_line(PROMPT);
    window.run("special");
    // What was in the window before is not a part of the shared terminal.
    let text = window.terminal.text()[1..].to_vec();
    phone.wait_for("the same", |phone| phone.text()[1..] == text);
    assert!(window.raw.windows(18).any(|bytes| bytes.starts_with(b"\x1b]52;c;aGVsbG8=\x07")));
    let start = window.raw.windows(3).position(|bytes| bytes == b"\x1b_G").unwrap();
    assert!(window.raw[start + 3..start + 200_003].iter().all(|&byte| byte == b'A'));
    assert!(window.raw[start + 200_003..].starts_with(b"\x1b\\"));
}

#[test]
fn an_observer_hears_what_goes_on() {
    let env = Env::new();
    fs::create_dir(env.path("shop")).unwrap();
    let mut window = env.share(80, 24);
    let id = env.only_id();
    let mut observer = env.observe(&id);
    let info = observer.wait_for(|_| true);
    assert_eq!((info.program.as_str(), info.kind, info.title.as_str()), ("sh", TermKind::Shell, "~ · sh"));
    window.run("cd shop");
    observer.wait_for(|info| info.title == "shop · sh" && info.cwd.ends_with("/shop"));
    window.input(b"cat\r");
    observer.wait_for(|info| info.title == "shop · cat" && info.kind == TermKind::Program);
    window.input(b"\x04");
    observer.wait_for(|info| info.kind == TermKind::Shell);

    let socket = env.socket(&id);
    std::fs::copy("/usr/bin/sleep", env.path("bin/codex")).unwrap();
    window.input(b"codex 1.5\r");
    observer.wait_for(|info| info.title == "shop · codex" && info.kind == TermKind::Ai);
    window.input(b"exit\r");
    window.wait();
    loop {
        if let FromHost::Exit { code } = observer.next() {
            assert_eq!(code, 0);
            break;
        }
    }
    wait_until("the socket is gone", || !socket.exists());
}

#[test]
fn real_programs_look_the_same_at_both_sizes() {
    const PC: (u16, u16) = (80, 24);
    const PHONE: (u16, u16) = (44, 18);
    let env = Env::new();
    let text: String = (0..300).map(|line| format!("{line:03} {}\n", "words and 漢字 ".repeat(line % 9))).collect();
    fs::write(env.path("text"), text).unwrap();
    fs::write(env.path("empty.py"), "import sys; sys.ps1 = 'py> '\n").unwrap();
    // What to start, what to type in it, and how to leave it.
    let programs: [(&str, &[&str], &str); 4] = [
        ("less", &["less text", " ", "/150\r", "k"], "q"),
        ("vi", &["vi -n -u NONE text", "G", "ggOhello\x1b", ":set number\r", "20j"], ":q!\r"),
        ("python3", &["python3 -q -i empty.py", "print('a' * 100)\r", "[n for n in range(40)]\r"], "exit()\r"),
        ("top", &["top -b -n 1 -p $$ | head -7 | tail -1"], ""),
    ];
    for (name, inputs, leave) in programs {
        if !["/usr/bin", "/bin"].iter().any(|bin| fs::exists(format!("{bin}/{name}")).unwrap()) {
            println!("{name} is not installed");
            continue;
        }
        let new_plain = |(cols, rows): (u16, u16)| {
            let mut plain = Window::open(env.external("/bin/sh"), cols, rows);
            plain.wait_for_line(PROMPT);
            plain.input(b"clear\r");
            plain.settle();
            plain
        };
        let mut plain = new_plain(PC);
        let mut shared = env.share(PC.0, PC.1);
        let id = env.only_id();
        let mut phone = env.phone(&id, PHONE.0, PHONE.1);
        shared.input(b"clear\r");
        shared.settle();
        for (turn, input) in inputs.iter().enumerate() {
            let enter = if turn == 0 { "\r" } else { "" };
            for window in [&mut plain, &mut shared] {
                window.input(format!("{input}{enter}").as_bytes());
                window.settle();
            }
            assert_eq!(shared.terminal.text(), plain.terminal.text(), "{name} after {input:?}");
            assert_eq!(shared.terminal.cursor(), plain.terminal.cursor(), "{name} after {input:?}");
        }
        let expected = plain.terminal.text();
        phone.wait_for("the same as the window", |phone| phone.text() == expected);

        if !leave.is_empty() {
            // Viewing on the phone keeps the program at the PC's size.
            phone.tell(&ToHost::Take);
            shared.settle();
            assert_eq!(shared.terminal.text(), plain.terminal.text(), "{name} while the phone is viewing");

            // A real resize on the PC still reaches both displays.
            phone.tell(&ToHost::Release);
            plain.resize(PHONE.0, PHONE.1);
            shared.resize(PHONE.0, PHONE.1);
            plain.settle();
            shared.settle();
            assert_eq!(shared.terminal.text(), plain.terminal.text(), "{name} after resizing the window");
            let expected = plain.terminal.text();
            phone.wait_for("the resized PC grid", |phone| phone.text() == expected);
            for window in [&mut plain, &mut shared] {
                window.input(leave.as_bytes());
                window.settle();
                assert!(!window.terminal.is_alternate(), "{name} did not end");
            }
        }
        shared.input(b"exit\r");
        shared.wait();
        assert!(shared.terminal.is_as_usual(), "{name} left something behind");
    }
}
