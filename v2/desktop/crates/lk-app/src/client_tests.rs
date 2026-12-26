//! The client against a scripted daemon on a real socket.

#![allow(clippy::unwrap_used)]

use super::*;
use crate::fixtures;
use lk_proto::ipc::Perm;
use serde_json::json;
use tempfile::TempDir;
use tokio::io::AsyncWriteExt;
use tokio::net::UnixListener;

const PATIENCE: Duration = Duration::from_millis(400);

struct Daemon {
    listener: UnixListener,
    stream: Option<UnixStream>,
}

impl Daemon {
    fn new(dir: &TempDir) -> (Self, PathBuf) {
        let path = dir.path().join("daemon.sock");
        let _ = std::fs::remove_file(&path);
        (Self { listener: UnixListener::bind(&path).unwrap(), stream: None }, path)
    }

    async fn accept(&mut self) {
        self.stream = Some(self.listener.accept().await.unwrap().0);
    }

    async fn request(&mut self) -> (u64, Command) {
        let frame = aio::read(self.stream.as_mut().unwrap()).await.unwrap();
        let ToDaemon::Req { id, command } = frame.parse().unwrap();
        (id, command)
    }

    async fn say(&mut self, message: Value) {
        aio::write(self.stream.as_mut().unwrap(), &Frame::json(&message).unwrap()).await.unwrap();
    }

    async fn answer(&mut self, id: u64, data: Value) {
        self.say(json!({"t": "res", "id": id, "ok": true, "data": data})).await;
    }

    /// Answers the two opening requests; `subscribe` first without a state, as the contract allows.
    async fn welcome(&mut self, state: &AppState) {
        self.accept().await;
        let (id, command) = self.request().await;
        assert_eq!(command, Command::Subscribe {});
        self.answer(id, Value::Null).await;
        let (id, command) = self.request().await;
        assert_eq!(command, Command::State {});
        self.answer(id, serde_json::to_value(state).unwrap()).await;
    }
}

async fn wait_for(link: &mut watch::Receiver<Link>, wanted: impl Fn(&Link) -> bool) -> Link {
    timeout(Duration::from_secs(5), link.wait_for(wanted)).await.unwrap().unwrap().clone()
}

fn online(link: &Link) -> bool {
    matches!(link, Link::Online(_))
}

fn offline(link: &Link) -> bool {
    matches!(link, Link::Offline)
}

#[tokio::test]
async fn state_events_and_commands() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    let mut link = client.watch();
    let mut state = fixtures::state();
    daemon.welcome(&state).await;
    assert!(matches!(wait_for(&mut link, online).await, Link::Online(seen) if *seen == state));

    state.phones[0].online = false;
    daemon.say(json!({"t": "event", "name": "something_new", "data": 1})).await;
    daemon.say(json!({"t": "event", "name": "state", "data": state, "extra": true})).await;
    wait_for(&mut link, |link| matches!(link, Link::Online(seen) if !seen.phones[0].online)).await;

    let command = Command::SetPerm { phone: "p".into(), perm: Perm::Files, on: false };
    let (answer, ()) = tokio::join!(client.run(command.clone()), async {
        let (id, seen) = daemon.request().await;
        assert_eq!(seen, command);
        daemon.say(json!({"t": "res", "id": id, "ok": false, "error": "No such phone"})).await;
    });
    assert_eq!(answer, Err(Failure::Refused("No such phone".into())));
}

#[tokio::test]
async fn the_new_state_is_there_before_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    let mut state = fixtures::state();
    daemon.welcome(&state).await;
    wait_for(&mut client.watch(), online).await;
    state.pairing.open = true;
    let (answer, ()) = tokio::join!(client.run_and_refresh(Command::PairOpen {}), async {
        let (id, _) = daemon.request().await;
        daemon.answer(id, json!({})).await;
        let (id, command) = daemon.request().await;
        assert_eq!(command, Command::State {});
        daemon.answer(id, serde_json::to_value(&state).unwrap()).await;
    });
    assert_eq!(answer, Ok(()));
    assert!(matches!(client.link(), Link::Online(seen) if seen.pairing.open));
}

#[tokio::test]
async fn comes_back_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    let mut link = client.watch();
    daemon.welcome(&fixtures::state()).await;
    wait_for(&mut link, online).await;

    let (answer, ()) = tokio::join!(client.run(Command::PairOpen {}), async {
        daemon.request().await;
        daemon.stream = None; // dies before it answers
    });
    assert_eq!(answer, Err(Failure::Offline));
    drop(daemon);
    wait_for(&mut link, offline).await;
    assert_eq!(client.run(Command::PairOpen {}).await, Err(Failure::Offline));

    let (mut daemon, _) = Daemon::new(&dir);
    daemon.welcome(&fixtures::state()).await;
    wait_for(&mut link, online).await;
}

#[tokio::test]
async fn starts_without_a_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let client = Client::start(dir.path().join("daemon.sock"), PATIENCE).unwrap();
    let mut link = client.watch();
    wait_for(&mut link, offline).await;
    let (mut daemon, _) = Daemon::new(&dir);
    daemon.welcome(&fixtures::state()).await;
    wait_for(&mut link, online).await;
}

#[tokio::test]
async fn garbage_ends_the_session_but_not_the_client() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    let mut link = client.watch();
    for garbage in [&[0xff, 0xff, 0xff, 0xff, 1][..], &[0, 0, 0, 0], &[0, 0, 0, 3, 1, b'{', b'}'], &[0, 0, 0, 2, 2, 0]]
    {
        daemon.welcome(&fixtures::state()).await;
        wait_for(&mut link, online).await;
        daemon.stream.as_mut().unwrap().write_all(garbage).await.unwrap();
        wait_for(&mut link, offline).await;
    }
}

#[tokio::test]
async fn a_silent_daemon_does_not_block_a_command_for_ever() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    daemon.welcome(&fixtures::state()).await;
    wait_for(&mut client.watch(), online).await;
    assert_eq!(client.run(Command::PairOpen {}).await, Err(Failure::NoAnswer));
    // The late answer is ignored and the connection still works.
    let (late, _) = daemon.request().await;
    daemon.answer(late, json!({})).await;
    let (answer, ()) = tokio::join!(client.run(Command::PairClose {}), async {
        let (id, _) = daemon.request().await;
        daemon.answer(id, json!({})).await;
    });
    assert_eq!(answer, Ok(()));
}

#[tokio::test]
async fn too_much_for_one_message() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    daemon.welcome(&fixtures::state()).await;
    wait_for(&mut client.watch(), online).await;
    let paths = vec!["x".repeat(1024); 1100];
    assert_eq!(client.run(Command::SendFiles { phone: None, paths }).await, Err(Failure::TooBig));
    assert!(online(&client.link()));
}

#[tokio::test]
async fn an_unknown_form_of_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    let mut link = client.watch();
    daemon.accept().await;
    let (id, _) = daemon.request().await;
    daemon.answer(id, json!({"phones": 7})).await;
    wait_for(&mut link, |link| matches!(link, Link::Mismatch { daemon_is_newer: false })).await;
}

#[tokio::test]
async fn a_newer_daemon() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    daemon.accept().await;
    daemon.say(json!({"t": "event", "name": "state", "data": {"phones": 7, "version": "99.0"}})).await;
    wait_for(&mut client.watch(), |link| matches!(link, Link::Mismatch { daemon_is_newer: true })).await;
    assert!(!is_newer(lk_proto::APP_VERSION) && !is_newer("1.9.9") && !is_newer("?"));
}

/// What the user clicked on belongs to the daemon of before.
#[tokio::test]
async fn nothing_is_sent_to_a_new_daemon_before_its_state() {
    let dir = tempfile::tempdir().unwrap();
    let (mut daemon, path) = Daemon::new(&dir);
    let client = Client::start(path, PATIENCE).unwrap();
    daemon.accept().await;
    daemon.request().await;
    let command = Command::NotifReply { key: "k1".into(), text: "Hi".into() };
    assert_eq!(client.run(command).await, Err(Failure::Offline));
    let (id, _) = daemon.request().await;
    daemon.answer(id, serde_json::to_value(fixtures::state()).unwrap()).await;
    wait_for(&mut client.watch(), online).await;
}
