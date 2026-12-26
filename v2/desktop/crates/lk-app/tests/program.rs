//! The real program against a scripted daemon: command line, single instance and sending.
//! Needs a display, so `ui-test.sh` runs it in an invisible session of its own.

#![allow(clippy::unwrap_used)]

use lk_proto::frame::Frame;
use lk_proto::ipc::{AppState, Command, Phone, ToDaemon};
use serde_json::json;
use std::ffi::OsStr;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Default)]
struct Log {
    connections: usize,
    commands: Vec<Command>,
}

fn state() -> AppState {
    let phone = Phone {
        id: "a".repeat(64),
        name: "Pixel 8".into(),
        online: true,
        unsaved: false,
        last_seen: None,
        address: None,
        perms: Default::default(),
    };
    AppState { name: "my-laptop".into(), phones: vec![phone], ..AppState::default() }
}

fn serve(mut stream: UnixStream, log: &Mutex<Log>) {
    while let Ok(frame) = Frame::read_from(&mut stream) {
        let ToDaemon::Req { id, command } = frame.parse().unwrap();
        let data = match command {
            Command::State {} | Command::Subscribe {} => serde_json::to_value(state()).unwrap(),
            other => {
                log.lock().unwrap().commands.push(other);
                json!({})
            }
        };
        let answer = Frame::json(&json!({"t": "res", "id": id, "ok": true, "data": data})).unwrap();
        if answer.write_to(&mut stream).is_err() {
            return;
        }
    }
}

fn daemon() -> Arc<Mutex<Log>> {
    let path = lk_proto::paths::daemon_socket().unwrap();
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let listener = UnixListener::bind(path).unwrap();
    let log: Arc<Mutex<Log>> = Arc::default();
    let shared = log.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            shared.lock().unwrap().connections += 1;
            let shared = shared.clone();
            std::thread::spawn(move || serve(stream, &shared));
        }
    });
    log
}

fn start(folder: &Path, args: &[&OsStr]) -> Child {
    std::process::Command::new(env!("CARGO_BIN_EXE_linkable-app"))
        .args(args)
        .current_dir(folder)
        .stderr(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

fn wait_for<T>(what: &str, look: impl Fn() -> Option<T>) -> T {
    let end = Instant::now() + Duration::from_secs(8);
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn exit_code(mut child: Child) -> Option<i32> {
    let end = Instant::now() + Duration::from_secs(8);
    while Instant::now() < end {
        if let Some(status) = child.try_wait().unwrap() {
            return status.code();
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    None
}

/// Ends the program also when the test fails.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "needs a display, see ui-test.sh"]
fn command_line_and_single_instance() {
    assert!(std::env::var_os("LINKABLE_UI_TEST").is_some(), "run this with ui-test.sh");
    let log = daemon();
    let folder = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let names = ["report 1.pdf", "--recent"];
    for name in names {
        std::fs::write(folder.path().join(name), "x").unwrap();
    }
    let sent = |log: &Mutex<Log>| {
        let command = log.lock().unwrap().commands.pop()?;
        let Command::SendFiles { phone, paths } = command else { return None };
        Some((phone.unwrap(), paths.into_iter().map(PathBuf::from).collect::<Vec<_>>()))
    };

    // Started by the file manager: it opens, connects and sends.
    let first = Running(start(folder.path(), &["--send".as_ref(), "report 1.pdf".as_ref()]));
    let (phone, paths) = wait_for("the files are sent", || sent(&log));
    assert_eq!((phone, paths), ("a".repeat(64), vec![folder.path().join("report 1.pdf")]));

    // A second start hands its request to the first one. Paths count from the folder it was given in.
    let args = ["--send".as_ref(), "--".as_ref(), "--recent".as_ref()];
    assert_eq!(exit_code(start(folder.path(), &args)), Some(0));
    assert_eq!(wait_for("the file is sent", || sent(&log)).1, [folder.path().join("--recent")]);
    // A folder is not sent.
    assert_eq!(exit_code(start(elsewhere.path(), &["--send".as_ref(), folder.path().as_os_str()])), Some(0));
    for args in [&[][..], &["--recent".as_ref()], &["--reply".as_ref(), "gone".as_ref()]] {
        assert_eq!(exit_code(start(elsewhere.path(), args)), Some(0), "{args:?}");
    }
    assert_eq!(exit_code(start(elsewhere.path(), &["--nonsense".as_ref()])), Some(2));
    std::thread::sleep(Duration::from_millis(300));
    let log = log.lock().unwrap();
    assert_eq!((log.connections, log.commands.len()), (1, 0));
    drop(first);
}
