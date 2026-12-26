//! The commands, with a daemon that the tests play themselves.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use lk_proto::Frame;
use lk_proto::ipc::{AppState, Command as Request, FromDaemon, PairStage, Pairing, Phone, ToDaemon};
use serde_json::Value;
use std::fs;
use std::io;
use std::os::unix::net::{UnixListener, UnixStream};
use std::thread;
use support::{DEADLINE, Env, Window, wait_until};

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).unwrap()
}

#[test]
fn help_version_and_mistakes() {
    let env = Env::new();
    assert!(text(env.output(&["--help"]).stdout).contains("attach [id]"));
    assert_eq!(text(env.output(&["--version"]).stdout), format!("linkable {}\n", lk_proto::APP_VERSION));
    assert_eq!(text(env.output(&["list"]).stdout), "No shared terminals.\n");
    let fails = |args: &[&str], message: &str| {
        let output = env.output(args);
        assert_eq!(output.status.code(), Some(1), "{args:?}");
        let error = text(output.stderr);
        assert!(error.starts_with("linkable: ") && error.contains(message), "{args:?}: {error}");
    };
    fails(&[], "in a terminal");
    fails(&["attach"], "in a terminal");
    fails(&["stop", "../path"], "not found");
    fails(&["stop", ""], "not found");
    fails(&["list", "extra"], "--help");
    fails(&["nonsense"], "--help");
    fails(&["send", "--"], "send <files");
    fails(&["pair"], "in a terminal");
    fails(&["status"], "not running");
    // None of this leaves anything behind.
    assert!(!env.path("run/linkable").exists());
}

#[test]
fn sharing_starts_the_daemon_if_it_is_installed() {
    let env = Env::new();
    let mut window = env.share(90, 24);
    assert!(window.terminal.text()[0].contains("run linkable setup"));
    window.input(b"exit\r");
    window.wait();
    assert!(!env.path("systemctl.log").exists());

    fs::create_dir_all(env.path("config/systemd/user")).unwrap();
    fs::write(env.path("config/systemd/user/linkable.service"), "").unwrap();
    let mut window = env.share(90, 24);
    assert_eq!(window.terminal.text()[0], "Shared with your phone · type exit to stop");
    wait_until("systemctl", || env.path("systemctl.log").exists());
    assert_eq!(fs::read_to_string(env.path("systemctl.log")).unwrap(), "--user --no-block start linkable.service\n");
    window.input(b"exit\r");
    window.wait();
}

#[test]
fn sharing_does_not_wait_for_a_daemon_that_does_not_answer() {
    let env = Env::new();
    let _listener = env.daemon_listener();
    let mut window = env.share(90, 24);
    assert!(window.terminal.text()[0].contains("check linkable status"));
    window.input(b"exit\r");
    assert!(window.wait().success());
}

fn accept(listener: &UnixListener) -> UnixStream {
    let mut accepted = None;
    wait_until("a connection", || match listener.accept() {
        Ok((socket, _)) => {
            socket.set_read_timeout(Some(DEADLINE)).unwrap();
            socket.set_write_timeout(Some(DEADLINE)).unwrap();
            accepted = Some(socket);
            true
        }
        Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
        Err(error) => panic!("daemon mock accept failed: {error}"),
    });
    accepted.unwrap()
}

fn request(socket: &mut UnixStream, expected: Request, data: Option<Value>) {
    let ToDaemon::Req { id, command } = Frame::read_from(socket).unwrap().parse().unwrap();
    assert_eq!(command, expected);
    Frame::json(&FromDaemon::Res { id, ok: true, data, error: None }).unwrap().write_to(socket).unwrap();
}

fn state_data(state: &AppState) -> Option<Value> {
    Some(serde_json::to_value(state).unwrap())
}

#[test]
fn status_and_send_use_the_daemon_socket() {
    let env = Env::new();
    let listener = env.daemon_listener();
    let file = env.path("-notes with spaces");
    fs::write(&file, "").unwrap();
    let mock = thread::spawn(move || {
        let mut state = AppState::default();
        state.phones.push(Phone {
            id: "a".repeat(64),
            name: "Test Phone".into(),
            online: true,
            unsaved: false,
            last_seen: None,
            address: None,
            perms: Default::default(),
        });
        request(&mut accept(&listener), Request::State {}, state_data(&state));
        state.phones[0].online = false;
        state.phones[0].unsaved = true;
        request(&mut accept(&listener), Request::State {}, state_data(&state));
        request(
            &mut accept(&listener),
            Request::SendFiles { phone: None, paths: vec![file.into_os_string().into_string().unwrap()] },
            None,
        );
    });
    let status = env.output(&["status"]);
    assert!(status.status.success());
    assert!(String::from_utf8(status.stdout).unwrap().contains("Test Phone · Connected"));
    let status = env.output(&["status"]);
    assert!(status.status.success());
    assert!(text(status.stdout).contains("Test Phone · Couldn't be removed yet. Trying again."));
    assert!(env.output(&["send", "--", "-notes with spaces"]).status.success());
    mock.join().unwrap();
}

fn send_state(events: &mut UnixStream, state: &AppState) {
    Frame::json(&FromDaemon::Event { name: "state".into(), data: serde_json::to_value(state).unwrap() })
        .unwrap()
        .write_to(events)
        .unwrap();
}

fn comparing(attempt: &str, code: &str) -> Pairing {
    Pairing {
        open: true,
        stage: PairStage::Compare,
        attempt: Some(attempt.into()),
        code: Some(code.into()),
        ..Pairing::default()
    }
}

/// Answers everything `linkable pair` asks before it waits for changes.
fn start_pairing(listener: &UnixListener, pairing: Pairing) -> (UnixStream, AppState) {
    request(&mut accept(listener), Request::PairOpen {}, None);
    let mut events = accept(listener);
    let state = AppState { pairing, ..AppState::default() };
    request(&mut events, Request::Subscribe {}, None);
    request(&mut events, Request::State {}, state_data(&state));
    (events, state)
}

#[test]
fn pair_ignores_an_answer_typed_before_the_code_and_honours_no() {
    let env = Env::new();
    let listener = env.daemon_listener();
    let (show_code, wait_to_show) = std::sync::mpsc::channel();
    let mock = thread::spawn(move || {
        let (mut events, mut state) = start_pairing(&listener, Pairing { open: true, ..Pairing::default() });
        wait_to_show.recv_timeout(DEADLINE).unwrap();
        state.pairing = comparing("first", "012345");
        send_state(&mut events, &state);
        request(&mut accept(&listener), Request::PairCancel { attempt: "first".into() }, None);
        request(&mut accept(&listener), Request::PairClose {}, None);
    });
    let mut viewer = Window::open(env.command(&["pair"]), 80, 24);
    viewer.wait_for_text("Open Linkable on your phone");
    viewer.input(b"y\n");
    viewer.wait_for_line("y");
    show_code.send(()).unwrap();
    viewer.wait_for_text("Compare 012 345");
    viewer.input(b"n\n");
    viewer.wait_for_text("Pairing was closed.");
    assert!(!viewer.wait().success());
    mock.join().unwrap();
}

#[test]
fn pair_reports_timeout_and_failure() {
    for (stage, message) in
        [(PairStage::Waiting, "That took too long."), (PairStage::Failed, "Couldn't connect the phone.")]
    {
        let env = Env::new();
        let listener = env.daemon_listener();
        let mock = thread::spawn(move || {
            let (_events, _) = start_pairing(&listener, Pairing { stage, ..Pairing::default() });
            request(&mut accept(&listener), Request::PairClose {}, None);
        });
        let mut viewer = Window::open(env.command(&["pair"]), 80, 24);
        viewer.wait_for_text(message);
        assert!(!viewer.wait().success());
        mock.join().unwrap();
    }
}

#[test]
fn pair_confirms_the_attempt_on_the_screen_and_waits_for_the_phone() {
    let env = Env::new();
    let listener = env.daemon_listener();
    let mock = thread::spawn(move || {
        let (mut events, mut state) = start_pairing(&listener, comparing("first", "987654"));
        // The time left may change without making it another attempt.
        state.pairing.until = Some(5);
        send_state(&mut events, &state);
        request(&mut accept(&listener), Request::PairConfirm { attempt: "first".into() }, None);
        state.pairing = Pairing { stage: PairStage::Done, ..Pairing::default() };
        send_state(&mut events, &state);
    });
    let mut viewer = Window::open(env.command(&["pair"]), 80, 24);
    viewer.wait_for_text("Compare 987 654");
    viewer.input(b"y\n");
    viewer.wait_for_text("Now confirm on your phone.");
    viewer.wait_for_text("Phone paired.");
    assert!(viewer.wait().success());
    mock.join().unwrap();
}

#[test]
fn pair_never_confirms_an_attempt_that_replaced_the_one_on_the_screen() {
    // The daemon already has another attempt, and may or may not have told us before the answer.
    for told in [true, false] {
        let env = Env::new();
        let listener = env.daemon_listener();
        let (seen, code_seen) = std::sync::mpsc::channel::<()>();
        let mock = thread::spawn(move || {
            let (mut events, mut state) = start_pairing(&listener, comparing("first", "987654"));
            code_seen.recv_timeout(DEADLINE).unwrap();
            state.pairing = comparing("second", "111111");
            if told {
                send_state(&mut events, &state);
            } else {
                let mut socket = accept(&listener);
                let ToDaemon::Req { id, command } = Frame::read_from(&mut socket).unwrap().parse().unwrap();
                assert_eq!(command, Request::PairConfirm { attempt: "first".into() });
                let refusal =
                    FromDaemon::Res { id, ok: false, data: None, error: Some("That attempt is over.".into()) };
                Frame::json(&refusal).unwrap().write_to(&mut socket).unwrap();
            }
            request(&mut accept(&listener), Request::PairClose {}, None);
        });
        let mut viewer = Window::open(env.command(&["pair"]), 80, 24);
        viewer.wait_for_text("Compare 987 654");
        seen.send(()).unwrap();
        if told {
            viewer.wait_for_text("Another phone tried to pair.");
        } else {
            viewer.input(b"y\n");
            viewer.wait_for_text("That attempt is over.");
        }
        assert!(!viewer.wait().success());
        mock.join().unwrap();
    }
}
