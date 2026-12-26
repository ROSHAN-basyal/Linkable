//! File transfers over the real connection, from the phone's side.

mod common;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use common::Daemon;
use lk_proto::{
    Frame,
    ipc::TransferState,
    kind,
    msg::{BadFile, ErrorCode, FileMsg, Role},
};
use lk_testphone::{Phone, Session};
use sha2::{Digest, Sha256};
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(4);

async fn receive(session: &mut Session) -> Result<FileMsg> {
    timeout(WAIT, session.recv_json()).await?
}

async fn push(session: &mut Session, id: &str, name: &str, size: Option<u64>, mtime: u64) -> Result<FileMsg> {
    session
        .send_json(&FileMsg::FilePush { id: id.into(), name: name.into(), size, mime: "text/plain".into(), mtime })
        .await?;
    receive(session).await
}

async fn data(session: &mut Session, bytes: &[u8]) -> Result<()> {
    session.send(&Frame::new(kind::DATA, bytes.to_vec())).await
}

async fn end(session: &mut Session, content: &[u8]) -> Result<FileMsg> {
    let sha256 = format!("{:x}", Sha256::digest(content));
    session.send_json(&FileMsg::FileEnd { sha256 }).await?;
    receive(session).await
}

async fn assert_offset(
    session: &mut Session,
    id: &str,
    name: &str,
    size: Option<u64>,
    mtime: u64,
    offset: u64,
) -> Result<()> {
    let got = push(session, id, name, size, mtime).await?;
    ensure!(got == (FileMsg::FileGo { offset }), "expected offset {offset}, got {got:?}");
    Ok(())
}

async fn wait_progress(daemon: &mut Daemon, id: &str, done: u64) -> Result<()> {
    timeout(WAIT, async {
        loop {
            if daemon.ipc.state().await?.transfers.iter().any(|t| t.id == id && t.done == done) {
                return Ok::<_, anyhow::Error>(());
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await?
}

async fn upload(session: &mut Session, id: &str, name: &str, bytes: &[u8]) -> Result<String> {
    assert_offset(session, id, name, Some(bytes.len() as u64), 1, 0).await?;
    data(session, bytes).await?;
    match end(session, bytes).await? {
        FileMsg::FileDone { name: Some(name) } => Ok(name),
        other => anyhow::bail!("expected file_done, got {other:?}"),
    }
}

#[tokio::test]
async fn one_transfer_has_one_writer_and_no_file_replaces_another() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let mut first = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut first, "same-id", "same.txt", Some(4), 0, 0).await?;
    data(&mut first, b"ab").await?;
    wait_progress(&mut daemon, "same-id", 2).await?;
    let mut next = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut next, "same-id", "same.txt", Some(4), 0, 2).await?;
    ensure!(timeout(WAIT, first.recv()).await?.is_err());
    let mut other = phone.connect(daemon.addr, Role::File).await?;
    let same_name = upload(&mut other, "other-id", "same.txt", b"other");
    let resume = async {
        data(&mut next, b"cd").await?;
        end(&mut next, b"abcd").await
    };
    let (other_name, result) = tokio::try_join!(same_name, resume)?;
    let FileMsg::FileDone { name: Some(name) } = result else { anyhow::bail!("resume failed: {result:?}") };
    ensure!(other_name != name);
    let dir = &daemon.options.paths.downloads;
    ensure!(fs::read(dir.join(name))? == b"abcd");
    ensure!(fs::read(dir.join(other_name))? == b"other");
    ensure!(upload(&mut next, "archive", "archive.zip", b"PK\x03\x04").await? == "archive.zip");
    let state = daemon.ipc.state().await?;
    ensure!(state.transfers.len() == 3);
    for transfer in state.transfers {
        ensure!(transfer.state == TransferState::Done && transfer.opens == (transfer.id != "archive"));
    }
    daemon.stop().await
}

#[tokio::test]
async fn a_changed_beginning_is_noticed_and_sent_again() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let mut first = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut first, "shared", "draft.txt", Some(6), 1, 0).await?;
    data(&mut first, b"abc").await?;
    wait_progress(&mut daemon, "shared", 3).await?;

    let mut next = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut next, "shared", "draft.txt", Some(6), 1, 3).await?;
    data(&mut next, b"456").await?;
    ensure!(end(&mut next, b"123456").await? == (FileMsg::FileBad { reason: BadFile::Hash }));
    ensure!(!daemon.options.paths.downloads.join("draft.txt").exists());
    ensure!(upload(&mut next, "shared", "draft.txt", b"123456").await? == "draft.txt");
    daemon.stop().await
}

#[tokio::test]
async fn names_sizes_and_a_folder_that_cannot_be_written() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let dir = daemon.options.paths.downloads.clone();
    fs::create_dir_all(&dir)?;
    let mut session = phone.connect(daemon.addr, Role::File).await?;
    // Nothing is read-only for root, as whom this may run in a sandbox.
    if !nix::unistd::geteuid().is_root() {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o500))?;
        let failed = push(&mut session, "denied", "letter.txt", Some(5), 0).await;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
        ensure!(failed? == (FileMsg::FileBad { reason: BadFile::Disk }));
    }
    let cases = [
        (".hidden".to_owned(), "hidden".to_owned()),
        (".desktop".to_owned(), "desktop".to_owned()),
        ("عرض\u{202e}.txt".to_owned(), "عرض.txt".to_owned()),
        (format!("{}.jpeg", "é".repeat(500)), format!("{}.jpeg", "é".repeat(97))),
    ];
    for (index, (raw, expected)) in cases.iter().enumerate() {
        let name = upload(&mut session, &format!("name-{index}"), raw, b"plain").await?;
        ensure!(name == *expected, "{name:?} != {expected:?}");
        ensure!(fs::metadata(dir.join(name))?.permissions().mode() & 0o111 == 0);
    }
    let too_large = push(&mut session, "too-large", "letter.txt", Some(u64::MAX), 0).await?;
    ensure!(matches!(too_large, FileMsg::Error { code: ErrorCode::BadRequest, .. }));
    daemon.stop().await
}

#[tokio::test]
async fn a_folder_that_moves_takes_the_file_along() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let dir = daemon.options.paths.downloads.clone();
    let relocated = dir.with_file_name("Relocated");
    let replacement = dir.with_file_name("Replacement");
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let mut session = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut session, "relocated", "letter.txt", Some(5), 0, 0).await?;
    data(&mut session, b"plain").await?;
    wait_progress(&mut daemon, "relocated", 5).await?;
    fs::rename(&dir, &relocated)?;
    fs::create_dir(&replacement)?;
    symlink(&replacement, &dir)?;

    let reply = end(&mut session, b"plain").await?;
    ensure!(!replacement.join("letter.txt").exists(), "the new symlink destination was followed");
    if let FileMsg::FileDone { .. } = reply {
        let state = daemon.ipc.state().await?;
        let t = state.transfers.iter().find(|t| t.id == "relocated").context("missing transfer")?;
        let path = t.path.as_deref().context("no completed path")?;
        ensure!(Path::new(path) == relocated.join("letter.txt"));
        ensure!(
            t.state == TransferState::Done && Path::new(path).is_file(),
            "file_done reported a path with no file. Original directory contains file: {}",
            relocated.join("letter.txt").exists()
        );
    }
    daemon.stop().await
}

#[tokio::test]
async fn a_finished_upload_can_start_again_with_other_contents() -> Result<()> {
    let mut daemon = Daemon::start(true).await?;
    let mut phone = Phone::new("Review phone")?;
    daemon.pair(&mut phone).await?;
    let mut session = phone.connect(daemon.addr, Role::File).await?;
    let name = upload(&mut session, "draft", "draft.txt", b"one").await?;
    ensure!(name == "draft.txt");
    // It has arrived, but the phone did not hear that. Meanwhile the user has changed the file.
    drop(session);
    let mut retry = phone.connect(daemon.addr, Role::File).await?;
    assert_offset(&mut retry, "draft", "draft.txt", Some(3), 1, 3).await?;
    ensure!(end(&mut retry, b"two").await? == (FileMsg::FileBad { reason: BadFile::Hash }));
    assert_offset(&mut retry, "draft", "draft.txt", Some(3), 1, 0).await?;
    data(&mut retry, b"two").await?;
    let reply = end(&mut retry, b"two").await?;
    ensure!(matches!(reply, FileMsg::FileDone { .. }));
    ensure!(fs::read(daemon.options.paths.downloads.join("draft.txt"))? == b"one");
    ensure!(fs::read(daemon.options.paths.downloads.join("draft (2).txt"))? == b"two");
    daemon.stop().await
}
