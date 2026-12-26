#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use lk_proto::frame::aio;
use lk_proto::ipc::TransferState;
use lk_proto::msg::{BadFile, Control, FileMsg};
use lk_proto::{Frame, MAX_PAYLOAD, kind};
use ring::digest::{Context, SHA256, digest};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;
use tokio::time::timeout;

use super::{Files, Key, RESERVE, disk::RETAIN_MS, hex, space::Space};
use crate::registry::{Grant, Registry, tests::trusting};
use crate::{Change, Clock, SystemClock};
use lk_proto::ipc::Perm;

const PHONE: &str = "test-phone";
const OTHER: &str = "another-phone";

/// The files of a daemon that trusts two phones.
struct Daemon {
    files: Files,
    registry: Arc<Registry>,
}

impl std::ops::Deref for Daemon {
    type Target = Files;

    fn deref(&self) -> &Files {
        &self.files
    }
}

impl Daemon {
    fn new(root: &Path, files: Files) -> Self {
        fs::create_dir_all(root.join("config")).unwrap();
        Self { files, registry: trusting(&root.join("config"), &[PHONE, OTHER]) }
    }

    fn grant(&self, phone: &str) -> Grant {
        self.registry.grant(phone, Perm::Files).unwrap()
    }
}

/// Not the usual reserve, so that these tests do not depend on how full this PC is.
fn build(root: &Path, clock: Arc<dyn Clock>, received: super::Received, reserve: u64) -> Files {
    with_space(root, clock, received, Space::new(reserve))
}

fn with_space(root: &Path, clock: Arc<dyn Clock>, received: super::Received, space: Space) -> Files {
    Files::with_space(root.join("Downloads/Linkable"), Change::new(), clock, received, space)
}

fn files(root: &Path) -> Daemon {
    Daemon::new(root, build(root, Arc::new(SystemClock), Arc::new(|_, _| {}), 0))
}

fn open(daemon: &Daemon, phone: &str) -> (DuplexStream, JoinHandle<()>) {
    let (client, mut server) = tokio::io::duplex(64 * 1024);
    let (files, grant) = (daemon.files.clone(), daemon.grant(phone));
    let task = tokio::spawn(async move {
        let _ = files.serve(&mut server, &grant).await;
    });
    (client, task)
}

fn push(id: &str, name: &str, size: Option<u64>) -> FileMsg {
    FileMsg::FilePush { id: id.into(), name: name.into(), size, mime: "application/octet-stream".into(), mtime: 0 }
}

fn end(bytes: &[u8]) -> FileMsg {
    FileMsg::FileEnd { sha256: hex(digest(&SHA256, bytes).as_ref()) }
}

async fn message(stream: &mut (impl tokio::io::AsyncWrite + Unpin), request: FileMsg) {
    timeout(Duration::from_secs(3), aio::write(stream, &Frame::json(&request).unwrap())).await.unwrap().unwrap();
}

async fn reply(stream: &mut (impl tokio::io::AsyncRead + Unpin)) -> FileMsg {
    timeout(Duration::from_secs(3), aio::read(stream)).await.unwrap().unwrap().parse().unwrap()
}

async fn data(stream: &mut DuplexStream, bytes: &[u8]) {
    timeout(Duration::from_secs(3), aio::write(stream, &Frame::new(kind::DATA, bytes))).await.unwrap().unwrap();
}

async fn await_done(task: JoinHandle<()>) {
    timeout(Duration::from_secs(3), task).await.unwrap().unwrap();
}

fn partials(root: &Path) -> usize {
    fs::read_dir(root.join("Downloads/Linkable/.linkable-partials")).map_or(0, Iterator::count)
}

async fn until(condition: impl Fn() -> bool) {
    timeout(Duration::from_secs(3), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    })
    .await
    .unwrap();
}

async fn progress(files: &Files, expected: u64) {
    timeout(Duration::from_secs(3), async {
        while !files.snapshot().iter().any(|item| item.done == expected) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn resumes_after_daemon_restart_and_checks_the_whole_file() {
    let root = tempfile::tempdir().unwrap();
    let first = files(root.path());
    let (mut phone, session) = open(&first, PHONE);
    let metadata = push("upload", "../hello.txt", Some(6));
    message(&mut phone, metadata.clone()).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"abc").await;
    progress(&first, 3).await;
    drop(phone);
    await_done(session).await;
    drop(first);

    let notifications = Arc::new(Mutex::new(Vec::new()));
    let received_paths = notifications.clone();
    let download_dir = root.path().join("Downloads/Linkable");
    fs::write(download_dir.join("hello.txt"), b"keep").unwrap();
    let received = Arc::new(move |phone: &str, path| received_paths.lock().unwrap().push((phone.to_owned(), path)));
    let second = Daemon::new(root.path(), build(root.path(), Arc::new(SystemClock), received, 0));
    let (mut phone, session) = open(&second, PHONE);
    message(&mut phone, metadata.clone()).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 3 });
    data(&mut phone, b"def").await;
    message(&mut phone, end(b"abcdef")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileDone { name: Some("hello (2).txt".into()) });
    assert_eq!(fs::read(download_dir.join("hello.txt")).unwrap(), b"keep");
    let received = download_dir.join("hello (2).txt");
    assert_eq!(fs::read(&received).unwrap(), b"abcdef");
    assert_eq!(second.snapshot()[0].path.as_deref(), received.to_str());
    assert_eq!(*notifications.lock().unwrap(), [(PHONE.to_owned(), received)]);
    message(&mut phone, metadata).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 6 });
    message(&mut phone, end(b"abcdef")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileDone { name: Some("hello (2).txt".into()) });
    assert_eq!(notifications.lock().unwrap().len(), 1);
    drop(phone);
    await_done(session).await;
}

#[tokio::test]
async fn cancelled_partial_is_removed_without_touching_another_phones_upload() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut one, first) = open(&daemon, PHONE);
    let (mut two, second) = open(&daemon, OTHER);
    let metadata = push("same-id", "file.txt", None);
    message(&mut one, metadata.clone()).await;
    assert_eq!(reply(&mut one).await, FileMsg::FileGo { offset: 0 });
    message(&mut two, metadata).await;
    assert_eq!(reply(&mut two).await, FileMsg::FileGo { offset: 0 });
    data(&mut one, b"one").await;
    data(&mut two, b"two").await;
    progress(&daemon, 3).await;
    let rows = daemon.snapshot();
    assert_ne!(rows[0].id, rows[1].id);
    assert_eq!(daemon.cancel("same-id", Some(PHONE)).unwrap(), Some((PHONE.into(), "same-id".into())));
    await_done(first).await;
    assert_eq!(one.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);

    message(&mut two, end(b"two")).await;
    assert_eq!(reply(&mut two).await, FileMsg::FileDone { name: Some("file.txt".into()) });
    let destination = root.path().join("Downloads/Linkable");
    assert_eq!(fs::read(destination.join("file.txt")).unwrap(), b"two");
    until(|| partials(root.path()) == 0).await;
    assert!(daemon.snapshot().iter().any(|row| row.state == TransferState::Cancelled));
    drop(two);
    await_done(second).await;
}

#[tokio::test]
async fn revoking_a_live_upload_prevents_publication_and_retains_safe_prefix() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, push("revoked", "secret.txt", Some(3))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"abc").await;
    progress(&daemon, 3).await;
    daemon.revoke(PHONE);
    await_done(session).await;
    assert_eq!(phone.read_u8().await.unwrap_err().kind(), std::io::ErrorKind::UnexpectedEof);
    assert!(!root.path().join("Downloads/Linkable/secret.txt").exists());
    assert_eq!(fs::read_dir(root.path().join("Downloads/Linkable/.linkable-partials")).unwrap().count(), 1);
}

#[tokio::test]
async fn hash_and_size_errors_allow_next_transfer_on_same_connection() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, push("size", "small", Some(1))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"abc").await;
    message(&mut phone, end(b"abc")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileBad { reason: BadFile::Size });

    for _ in 0..2 {
        message(&mut phone, push("hash", "bad", None)).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
        data(&mut phone, b"bad").await;
        message(&mut phone, end(b"good")).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileBad { reason: BadFile::Hash });
    }
    assert_eq!(daemon.snapshot().iter().filter(|row| row.state == TransferState::Failed).count(), 2);

    message(&mut phone, push("success", "good", None)).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"good").await;
    message(&mut phone, end(b"good")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileDone { name: Some("good".into()) });
    let destination = root.path().join("Downloads/Linkable");
    assert_eq!(fs::read(destination.join("good")).unwrap(), b"good");
    assert!(!destination.join("bad").exists());
    assert!(!destination.join("small").exists());
    assert_eq!(fs::read_dir(destination.join(".linkable-partials")).unwrap().count(), 0);
    drop(phone);
    await_done(session).await;
}

#[tokio::test]
async fn final_name_collisions_and_destination_symlinks_cannot_overwrite_files() {
    let root = tempfile::tempdir().unwrap();
    let outside = root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    let victim = outside.join("victim");
    fs::write(&victim, b"keep").unwrap();
    let downloads = root.path().join("Downloads");
    fs::create_dir(&downloads).unwrap();
    let destination = downloads.join("Linkable");
    symlink(&outside, &destination).unwrap();
    let daemon = files(root.path());
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, push("symlink", "victim", Some(4))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileBad { reason: BadFile::Disk });
    assert_eq!(fs::read(&victim).unwrap(), b"keep");

    fs::remove_file(&destination).unwrap();
    fs::create_dir(&destination).unwrap();
    symlink(&victim, destination.join("victim")).unwrap();
    message(&mut phone, push("collision", "../../victim", Some(4))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"safe").await;
    message(&mut phone, end(b"safe")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileDone { name: Some("victim (2)".into()) });
    assert_eq!(fs::read(&victim).unwrap(), b"keep");
    assert_eq!(fs::read(destination.join("victim (2)")).unwrap(), b"safe");
    drop(phone);
    await_done(session).await;
}

#[tokio::test]
async fn partials_expire_after_seven_days() {
    struct FutureClock;
    impl Clock for FutureClock {
        fn now_ms(&self) -> u64 {
            SystemClock.now_ms() + super::disk::RETAIN_MS
        }
    }

    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut phone, session) = open(&daemon, PHONE);
    let metadata = push("expired", "expired", None);
    message(&mut phone, metadata.clone()).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, b"abc").await;
    progress(&daemon, 3).await;
    drop(phone);
    await_done(session).await;

    let next = Daemon::new(root.path(), build(root.path(), Arc::new(FutureClock), Arc::new(|_, _| {}), 0));
    next.reap().await.unwrap();
    let (mut phone, session) = open(&next, PHONE);
    message(&mut phone, metadata).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    drop(phone);
    await_done(session).await;
}

async fn offer(daemon: &Daemon, path: &Path) -> String {
    daemon.send_files(&daemon.grant(PHONE), vec![path.to_string_lossy().into()]).await.unwrap();
    let Control::FileOffer { id, .. } = daemon.offers(PHONE).pop().unwrap() else {
        panic!("expected an offer");
    };
    id
}

async fn pull(phone: &mut DuplexStream, id: &str, wanted_offset: u64, accepted_offset: u64, bytes: &[u8]) {
    message(phone, FileMsg::FilePull { id: id.into(), offset: wanted_offset }).await;
    assert!(matches!(reply(phone).await, FileMsg::FileInfo { offset, .. } if offset == accepted_offset));
    let frame = timeout(Duration::from_secs(3), aio::read(phone)).await.unwrap().unwrap();
    assert_eq!(frame.kind, kind::DATA);
    assert_eq!(frame.payload, &bytes[accepted_offset as usize..]);
    assert_eq!(reply(phone).await, end(bytes));
}

#[tokio::test]
async fn pulls_resume_and_hash_retry_restarts_from_zero() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let source = root.path().join("x.txt");
    fs::write(&source, b"abcdef").unwrap();
    let id = offer(&daemon, &source).await;
    let (mut phone, session) = open(&daemon, PHONE);
    pull(&mut phone, &id, 3, 3, b"abcdef").await;
    message(&mut phone, FileMsg::FileBad { reason: BadFile::Hash }).await;
    assert_eq!(daemon.offers(PHONE).len(), 1);
    // The good copy breaks off halfway. What the phone has of it is fine, so it goes on from there.
    message(&mut phone, FileMsg::FilePull { id: id.clone(), offset: 3 }).await;
    assert!(matches!(reply(&mut phone).await, FileMsg::FileInfo { offset: 0, .. }));
    drop(phone);
    await_done(session).await;
    let (mut phone, session) = open(&daemon, PHONE);
    pull(&mut phone, &id, 4, 4, b"abcdef").await;
    message(&mut phone, FileMsg::FileDone { name: None }).await;
    drop(phone);
    await_done(session).await;
    assert_eq!(daemon.snapshot()[0].state, TransferState::Done);
    assert!(daemon.offers(PHONE).is_empty());
}

#[tokio::test]
async fn sends_what_the_user_chose_and_nothing_else() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let source = root.path().join("source.txt");
    let link = root.path().join("link.txt");
    fs::write(&source, b"original").unwrap();
    symlink(&source, &link).unwrap();
    let send = |path: PathBuf| {
        let grant = daemon.grant(PHONE);
        let files = daemon.files.clone();
        async move { files.send_files(&grant, vec![path.to_string_lossy().into()]).await }
    };
    // A link in the user's own folder is as good as the file. Everything that is not a file is refused by name.
    send(link).await.unwrap();
    let error = send(root.path().join("missing.txt")).await.unwrap_err().to_string();
    assert_eq!(error, "“missing.txt” does not exist.");
    assert!(send(root.path().to_path_buf()).await.unwrap_err().to_string().ends_with("Only files can be sent."));
    assert!(send("relative.txt".into()).await.is_err());
    let pipe = std::ffi::CString::new(root.path().join("pipe").to_str().unwrap()).unwrap();
    // SAFETY: the path is a valid C string for the call.
    assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
    assert!(send(root.path().join("pipe")).await.is_err());

    // Many at once keep their order.
    let names: Vec<_> = (0..20).map(|index| format!("{index}.txt")).collect();
    names.iter().for_each(|name| fs::write(root.path().join(name), name).unwrap());
    let paths = names.iter().map(|name| root.path().join(name).to_string_lossy().into_owned()).collect();
    daemon.send_files(&daemon.grant(PHONE), paths).await.unwrap();
    let name = |offer| match offer {
        Control::FileOffer { name, .. } => Some(name),
        _ => None,
    };
    assert_eq!(daemon.offers(PHONE).into_iter().skip(1).filter_map(name).collect::<Vec<_>>(), names);

    let id = offer(&daemon, &source).await;
    fs::rename(&source, root.path().join("old")).unwrap();
    fs::write(&source, b"replaced").unwrap();
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, FileMsg::FilePull { id: id.clone(), offset: 0 }).await;
    assert!(matches!(reply(&mut phone).await, FileMsg::Error { .. }));
    assert!(daemon.snapshot().iter().any(|row| row.id == id && row.state == TransferState::Failed));
    // The connection is still good for the next file.
    let id = offer(&daemon, &source).await;
    pull(&mut phone, &id, 0, 0, b"replaced").await;
    drop(phone);
    await_done(session).await;
}

/// Upload everything but the last message, and give the worker time to write it.
async fn upload(daemon: &Daemon, id: &str, name: &str, bytes: &[u8]) -> (DuplexStream, JoinHandle<()>) {
    let (mut phone, session) = open(daemon, PHONE);
    message(&mut phone, push(id, name, Some(bytes.len() as u64))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    data(&mut phone, bytes).await;
    until(|| daemon.snapshot().iter().any(|row| row.name == name && row.done == bytes.len() as u64)).await;
    (phone, session)
}

/// The worker is past every check but the last one when the phone loses its rights. Nothing but the grant stops it.
#[tokio::test]
async fn an_upload_that_outlives_its_grant_is_not_published() {
    let changes: [fn(&Registry); 3] = [
        |registry| registry.set_perm(PHONE, Perm::Files, false, || ()).unwrap(),
        |registry| registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap(),
        |registry| registry.unpair(PHONE, None, || ()).unwrap(),
    ];
    for change in changes {
        let root = tempfile::tempdir().unwrap();
        let daemon = files(root.path());
        let (mut phone, session) = upload(&daemon, "late", "late.txt", b"abc").await;
        change(&daemon.registry);
        message(&mut phone, end(b"abc")).await;
        assert!(!matches!(
            timeout(Duration::from_secs(3), aio::read(&mut phone)).await.unwrap().map(|frame| frame.parse::<FileMsg>()),
            Ok(Ok(FileMsg::FileDone { .. }))
        ));
        assert!(!root.path().join("Downloads/Linkable/late.txt").exists());
        assert_ne!(daemon.snapshot()[0].state, TransferState::Done);
        drop(phone);
        await_done(session).await;
    }
}

#[tokio::test]
async fn unpairing_ends_running_and_waiting_transfers() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let source = root.path().join("source.txt");
    fs::write(&source, b"private").unwrap();
    offer(&daemon, &source).await;
    let (mut phone, session) = upload(&daemon, "running", "running.txt", b"abc").await;
    // Another transfer has left a part behind and waits for the phone to come back.
    drop(upload(&daemon, "waiting", "waiting.txt", b"abc").await);
    until(|| daemon.snapshot().iter().any(|row| row.name == "waiting.txt" && row.state == TransferState::Waiting))
        .await;
    assert_eq!(partials(root.path()), 2);

    daemon.registry.unpair(PHONE, None, || daemon.files.forget_phone(PHONE)).unwrap();
    assert!(daemon.snapshot().iter().all(|row| row.state == TransferState::Cancelled));
    assert!(timeout(Duration::from_secs(3), phone.read_u8()).await.unwrap().is_err());
    await_done(session).await;
    assert_eq!(partials(root.path()), 0);
    daemon.registry.pair(PHONE.into(), "Phone".into(), || ()).unwrap();
    assert!(daemon.offers(PHONE).is_empty(), "nothing is offered to the phone after it is paired again");
}

#[tokio::test]
async fn a_new_connection_takes_over_a_dead_one() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    // The first connection never notices that its phone is gone.
    let (_dead, _session) = upload(&daemon, "same", "photo.jpg", b"abc").await;
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, push("same", "photo.jpg", Some(3))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 3 });
    message(&mut phone, end(b"abc")).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileDone { name: Some("photo.jpg".into()) });
    drop(phone);
    await_done(session).await;
}

#[tokio::test]
async fn the_disk_never_gets_too_full() {
    let root = tempfile::tempdir().unwrap();
    let full = Daemon::new(root.path(), build(root.path(), Arc::new(SystemClock), Arc::new(|_, _| {}), 1 << 60));
    let (mut phone, session) = open(&full, PHONE);
    for size in [Some(3), None] {
        message(&mut phone, push("big", "big.bin", size)).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileBad { reason: BadFile::Disk });
        assert_eq!(full.snapshot()[0].error.as_deref(), Some("Not enough free space on this PC."));
    }
    drop(phone);
    await_done(session).await;

    // A file larger than what is left is refused before a single byte of it is sent.
    let normal = files(root.path());
    let (mut phone, session) = open(&normal, PHONE);
    message(&mut phone, push("huge", "huge.bin", Some(1 << 60))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileBad { reason: BadFile::Disk });
    drop(phone);
    await_done(session).await;
    assert_eq!(RESERVE, 1 << 30);
}

/// Files of unknown size, and several at once, on a disk with room for 10 000 bytes above the reserve.
#[tokio::test]
async fn running_uploads_together_leave_the_reserve_alone() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("Downloads/Linkable");
    let used = {
        let folder = folder.clone();
        move || -> u64 {
            let files = [folder.clone(), folder.join(".linkable-partials")];
            let sizes = files.iter().flat_map(|folder| fs::read_dir(folder).unwrap()).map(|entry| {
                let meta = entry.unwrap().metadata().unwrap();
                if meta.is_file() { meta.len().div_ceil(4096) * 4096 } else { 0 }
            });
            sizes.sum()
        }
    };
    let measured = used.clone();
    let space = Space::measured_by(1000, Box::new(move |_| Ok(3 * 4096 + 1000 - measured())));
    let daemon = Daemon::new(root.path(), with_space(root.path(), Arc::new(SystemClock), Arc::new(|_, _| {}), space));
    let full = FileMsg::FileBad { reason: BadFile::Disk };

    let (mut first, first_session) = open(&daemon, PHONE);
    let (mut second, second_session) = open(&daemon, OTHER);
    message(&mut first, push("known", "known.bin", Some(8000))).await;
    assert_eq!(reply(&mut first).await, FileMsg::FileGo { offset: 0 });
    // The first one has not written anything yet, but there is no room for another like it.
    message(&mut second, push("known", "known.bin", Some(8000))).await;
    assert_eq!(reply(&mut second).await, full);
    message(&mut second, push("unknown", "unknown.bin", None)).await;
    assert_eq!(reply(&mut second).await, FileMsg::FileGo { offset: 0 });
    data(&mut second, &[1; 4096]).await;
    data(&mut second, &[1; 10]).await;
    message(&mut second, end(&[1; 4106])).await;
    assert_eq!(reply(&mut second).await, full);
    // What was refused is gone again, and the first one gets what it was promised.
    data(&mut first, &[2; 8000]).await;
    message(&mut first, end(&[2; 8000])).await;
    assert_eq!(reply(&mut first).await, FileMsg::FileDone { name: Some("known.bin".into()) });
    assert_eq!((used(), partials(root.path())), (8192, 0));

    message(&mut second, push("small", "small.bin", None)).await;
    assert_eq!(reply(&mut second).await, FileMsg::FileGo { offset: 0 });
    data(&mut second, &[3; 100]).await;
    message(&mut second, end(&[3; 100])).await;
    assert_eq!(reply(&mut second).await, FileMsg::FileDone { name: Some("small.bin".into()) });
    drop((first, second));
    await_done(first_session).await;
    await_done(second_session).await;
}

#[tokio::test]
async fn unfinished_files_are_limited_for_each_phone() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut other, others) = open(&daemon, OTHER);
    message(&mut other, push("other", "other.txt", Some(3))).await;
    assert_eq!(reply(&mut other).await, FileMsg::FileGo { offset: 0 });
    // The oldest one is in use and has to stay.
    let (mut busy, busy_session) = upload(&daemon, "busy", "busy.txt", b"abc").await;
    for index in 0..super::MAX_PARTIALS + 5 {
        let (phone, session) = upload(&daemon, &format!("id-{index}"), &format!("{index}.txt"), b"abc").await;
        drop(phone);
        await_done(session).await;
    }
    assert_eq!(partials(root.path()), super::MAX_PARTIALS + 1);
    message(&mut busy, end(b"abc")).await;
    assert_eq!(reply(&mut busy).await, FileMsg::FileDone { name: Some("busy.txt".into()) });
    data(&mut other, b"abc").await;
    message(&mut other, end(b"abc")).await;
    assert_eq!(reply(&mut other).await, FileMsg::FileDone { name: Some("other.txt".into()) });
    // The newest can be resumed, the oldest starts again.
    let (mut phone, session) = open(&daemon, PHONE);
    message(&mut phone, push("id-24", "24.txt", Some(3))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 3 });
    message(&mut phone, end(b"abc")).await;
    assert!(matches!(reply(&mut phone).await, FileMsg::FileDone { .. }));
    message(&mut phone, push("id-0", "0.txt", Some(3))).await;
    assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
    for (stream, task) in [(busy, busy_session), (other, others), (phone, session)] {
        drop(stream);
        await_done(task).await;
    }
}

#[tokio::test]
async fn hostile_names_stay_visible_inside_the_folder() {
    let root = tempfile::tempdir().unwrap();
    let daemon = files(root.path());
    let (mut phone, session) = open(&daemon, PHONE);
    let names = [
        "/etc/passwd",
        "../../.bashrc",
        ". .bashrc",
        ".. ..",
        "...",
        "a/../b",
        "nul\0byte",
        "line\nbreak",
        "",
        "\u{202e}gpj.exe",
        ".linkable-partials",
        "~/.ssh/authorized_keys",
        "CON",
        &"ü".repeat(300),
    ];
    for (index, name) in names.iter().enumerate() {
        message(&mut phone, push(&format!("id-{index}"), name, Some(1))).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 }, "{name:?}");
        data(&mut phone, b"x").await;
        message(&mut phone, end(b"x")).await;
        let FileMsg::FileDone { name: Some(saved) } = reply(&mut phone).await else { panic!("{name:?}") };
        assert!(
            !saved.starts_with('.') && !saved.contains('/') && !saved.is_empty() && saved.len() <= 200,
            "{saved:?}"
        );
        assert!(!saved.chars().any(|c| c.is_control() || c == '\u{202e}'), "{saved:?}");
        assert_eq!(fs::read(root.path().join("Downloads/Linkable").join(&saved)).unwrap(), b"x");
    }
    drop(phone);
    await_done(session).await;
    let everything = fs::read_dir(root.path()).unwrap().count();
    assert_eq!(everything, 2, "only the settings and Downloads");
}

#[test]
fn partial_names_tell_phones_and_contents_apart() {
    let push = |name: &str, mime: &str| super::Push { name: name.into(), size: None, mime: mime.into(), mtime: 0 };
    let key = Key::new(PHONE, "id");
    let name = push("ab", "c").partial_name(&key);
    assert!(name.starts_with(&super::phone_prefix(PHONE)) && name.starts_with(&key.partial_prefix()));
    assert_ne!(name, push("a", "bc").partial_name(&key));
    assert!(!name.starts_with(&super::phone_prefix(OTHER)));
}

async fn benchmark_session(daemon: &Daemon) -> (TcpStream, JoinHandle<()>) {
    let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    let (files, grant) = (daemon.files.clone(), daemon.grant(PHONE));
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        stream.set_nodelay(true).unwrap();
        let _ = files.serve(&mut stream, &grant).await;
    });
    let phone = TcpStream::connect(address).await.unwrap();
    phone.set_nodelay(true).unwrap();
    (phone, server)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn file_loopback_throughput() {
    const FRAMES: usize = if cfg!(debug_assertions) { 8 } else { 256 };
    let fixture: TempDir = tempfile::tempdir().unwrap();
    let daemon = files(fixture.path());
    let (mut phone, session) = benchmark_session(&daemon).await;
    let chunk: Vec<u8> = (0..MAX_PAYLOAD).map(|index| (index * 7) as u8).collect();
    let packet = Frame::new(kind::DATA, chunk.clone()).encode().unwrap();
    let mut digest = Context::new(&SHA256);
    for _ in 0..FRAMES {
        digest.update(&chunk);
    }
    let sha256 = hex(digest.finish().as_ref());
    let size = FRAMES * MAX_PAYLOAD;
    let mut receive = None;
    let mut send = None;
    timeout(Duration::from_secs(30), async {
        message(&mut phone, push("throughput", "bench.bin", Some(size as u64))).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
        let started = Instant::now();
        for _ in 0..FRAMES {
            phone.write_all(&packet).await.unwrap();
        }
        message(&mut phone, FileMsg::FileEnd { sha256: sha256.clone() }).await;
        assert!(matches!(reply(&mut phone).await, FileMsg::FileDone { .. }));
        receive = Some(size as f64 / started.elapsed().as_secs_f64() / 1_000_000.0);

        let source: PathBuf = fixture.path().join("Downloads/Linkable/bench.bin");
        let id = offer(&daemon, &source).await;
        let started = Instant::now();
        message(&mut phone, FileMsg::FilePull { id, offset: 0 }).await;
        assert!(matches!(reply(&mut phone).await, FileMsg::FileInfo { offset: 0, .. }));
        let mut downloaded = Context::new(&SHA256);
        let mut incoming = vec![0; packet.len()];
        for _ in 0..FRAMES {
            phone.read_exact(&mut incoming).await.unwrap();
            assert_eq!(&incoming[..5], &packet[..5]);
            downloaded.update(&incoming[5..]);
        }
        assert_eq!(reply(&mut phone).await, FileMsg::FileEnd { sha256: sha256.clone() });
        assert_eq!(hex(downloaded.finish().as_ref()), sha256);
        message(&mut phone, FileMsg::FileDone { name: None }).await;
        send = Some(size as f64 / started.elapsed().as_secs_f64() / 1_000_000.0);
    })
    .await
    .unwrap();
    drop(phone);
    await_done(session).await;
    eprintln!(
        "File role over TCP loopback, {} MiB: phone → PC {:.1} MB/s, PC → phone {:.1} MB/s",
        size / MAX_PAYLOAD,
        receive.unwrap(),
        send.unwrap()
    );
}

/// A clock that goes wrong, as after an empty battery, and is set right again.
#[tokio::test]
async fn a_clock_that_jumps_neither_reorders_nor_keeps_anything() {
    struct Jumps(std::sync::atomic::AtomicU64);
    impl Clock for Jumps {
        fn now_ms(&self) -> u64 {
            self.0.load(std::sync::atomic::Ordering::Relaxed)
        }
    }
    let real = SystemClock.now_ms();
    let root = tempfile::tempdir().unwrap();
    let clock = Arc::new(Jumps((real + 10 * RETAIN_MS).into()));
    let daemon = Daemon::new(root.path(), build(root.path(), clock.clone(), Arc::new(|_, _| {}), 0));
    let (mut phone, session) = open(&daemon, PHONE);
    for (id, now) in [("first", real + 10 * RETAIN_MS), ("second", real), ("third", 0)] {
        clock.0.store(now, std::sync::atomic::Ordering::Relaxed);
        message(&mut phone, push(id, "a.txt", Some(2))).await;
        assert_eq!(reply(&mut phone).await, FileMsg::FileGo { offset: 0 });
        data(&mut phone, b"ok").await;
        message(&mut phone, end(b"ok")).await;
        assert!(matches!(reply(&mut phone).await, FileMsg::FileDone { .. }));
    }
    let ids: Vec<_> = daemon.snapshot().into_iter().map(|transfer| transfer.id).collect();
    assert_eq!(ids, ["third", "second", "first"]);
    drop(phone);
    await_done(session).await;

    let name = format!("lk2-{0}-{0}-{0}.part", "0".repeat(32));
    let partial = root.path().join("Downloads/Linkable/.linkable-partials").join(name);
    clock.0.store(real, std::sync::atomic::Ordering::Relaxed);
    for (days, kept) in [(0, true), (6, true), (3650, false)] {
        let file = fs::File::create(&partial).unwrap();
        file.set_modified(std::time::SystemTime::now() + Duration::from_secs(days * 24 * 3600)).unwrap();
        daemon.reap().await.unwrap();
        assert_eq!(partial.exists(), kept, "{days} days from the future");
    }
}
