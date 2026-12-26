use anyhow::{Context, Result, bail, ensure};
use lk_proto::msg::{BadFile, Control, FileMsg, FromHost, NotifPost, PhoneAttach, SNAPSHOT_MORE};
use lk_proto::{Frame, MAX_PAYLOAD, kind, pair};
use lk_testphone::{PeerError, Phone, Role, Session};
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::fs::File;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

const USAGE: &str = "Usage: lk-testphone STATE_DIR ADDRESS COMMAND\n\
    Commands: pair, control, notify, term TERM [INPUT], push FILE, pull OFFER DESTINATION,\n\
              misbehave {unknown-kind|oversized}";

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    match run(std::env::args_os().skip(1).collect()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Vec<OsString>) -> Result<()> {
    if matches!(args.as_slice(), [help] if help == "--help" || help == "-h") {
        println!("{USAGE}");
        return Ok(());
    }
    let [dir, address, command, rest @ ..] = args.as_slice() else { bail!("{USAGE}") };
    let address: SocketAddr = argument(address)?.parse().context("invalid PC address")?;
    let mut phone = Phone::load(Path::new(dir), "Test phone")?;
    if command == "pair" && rest.is_empty() {
        let pending = phone.begin_pair(address).await?;
        let (first, second) = pending.code().split_at(3);
        println!("Pairing code {first} {second}");
        print!("Do the codes match? [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if matches!(answer.trim(), "y" | "Y" | "yes" | "YES") {
            pending.confirm(&mut phone).await?;
            println!("Paired");
        } else {
            pending.cancel().await?;
            println!("Pairing cancelled");
        }
        return Ok(());
    }
    tokio::time::timeout(Duration::from_secs(30), operate(&phone, address, argument(command)?, rest)).await?
}

async fn operate(phone: &Phone, address: SocketAddr, command: &str, args: &[OsString]) -> Result<()> {
    match (command, args) {
        ("control", []) => control(phone, address, false).await,
        ("notify", []) => control(phone, address, true).await,
        ("term", [term]) => term_view(phone, address, argument(term)?, None).await,
        ("term", [term, input]) => term_view(phone, address, argument(term)?, Some(argument(input)?)).await,
        ("push", [path]) => push(phone, address, Path::new(path)).await,
        ("pull", [id, path]) => pull(phone, address, argument(id)?, Path::new(path)).await,
        ("misbehave", [mode]) => misbehave(phone, address, argument(mode)?).await,
        _ => bail!("{USAGE}"),
    }
}

fn argument(arg: &OsStr) -> Result<&str> {
    arg.to_str().context("expected a UTF-8 argument")
}

async fn control(phone: &Phone, address: SocketAddr, notification: bool) -> Result<()> {
    let mut session = phone.connect(address, Role::Control).await?;
    if notification {
        let seq = unix_ms(SystemTime::now());
        session
            .send_json(&Control::NotifPost(NotifPost {
                seq,
                key: format!("test-{seq}"),
                app: "Test phone".into(),
                package: "dev.linkable.testphone".into(),
                title: "Sample notification".into(),
                conversation: None,
                text: "A test notification from the scripted phone.".into(),
                time: seq,
                popup: false,
                reply: None,
                icon: None,
                icon_png: None,
            }))
            .await?;
        loop {
            if let Control::NotifAck { seq: ack } = control_message(&mut session).await?
                && ack == seq
            {
                println!("Notification acknowledged");
                break;
            }
        }
    } else {
        session.send_json(&Control::Ping { n: 1 }).await?;
        while control_message(&mut session).await? != (Control::Pong { n: 1 }) {}
        println!("Pong received");
    }
    session.send_json(&Control::Bye).await?;
    session.close().await
}

async fn control_message(session: &mut Session) -> Result<Control> {
    loop {
        match session.recv_json::<Control>().await? {
            Control::Ping { n } => session.send_json(&Control::Pong { n }).await?,
            Control::Error { code, .. } => return Err(PeerError(code).into()),
            Control::Unpair | Control::Bye => bail!("PC ended the control session"),
            message => return Ok(message),
        }
    }
}

async fn term_view(phone: &Phone, address: SocketAddr, id: &str, input: Option<&str>) -> Result<()> {
    let mut session = phone.connect(address, Role::Term).await?;
    session.send_json(&PhoneAttach::Attach { term: id.into(), cols: 48, rows: 30 }).await?;
    loop {
        let frame = session.recv().await?;
        match frame.kind {
            kind::SNAPSHOT => {
                let (header, _) = frame.payload.split_first_chunk::<4>().context("short terminal snapshot")?;
                if u16::from_be_bytes([header[0], header[1]]) & SNAPSHOT_MORE == 0 {
                    break;
                }
            }
            kind::JSON => match frame.parse::<FromHost>()? {
                FromHost::Error { code, .. } => return Err(PeerError(code).into()),
                FromHost::Exit { .. } => bail!("Terminal exited"),
                _ => {}
            },
            _ => {}
        }
    }
    if let Some(input) = input {
        session.send(&Frame::new(kind::INPUT, input.as_bytes())).await?;
    }
    println!("Terminal snapshot received");
    session.close().await
}

async fn push(phone: &Phone, address: SocketAddr, path: &Path) -> Result<()> {
    let mut file = File::open(path).await?;
    let metadata = file.metadata().await?;
    ensure!(metadata.is_file(), "File source must be a regular file");
    let name = path.file_name().context("file name missing")?.to_string_lossy().into_owned();
    let mut session = phone.connect(address, Role::File).await?;
    session
        .send_json(&FileMsg::FilePush {
            id: new_transfer_id()?,
            name,
            size: Some(metadata.len()),
            mime: "application/octet-stream".into(),
            mtime: unix_ms(metadata.modified()?),
        })
        .await?;
    let FileMsg::FileGo { offset } = file_message(&mut session).await? else { bail!("Expected file acceptance") };
    ensure!(offset <= metadata.len(), "PC returned an invalid file offset");
    let mut hash = Sha256::new();
    let mut done = 0;
    let mut buffer = vec![0; MAX_PAYLOAD];
    loop {
        let count = file.read(&mut buffer).await?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        let skip = offset.saturating_sub(done);
        if skip < count as u64 {
            session.send(&Frame::new(kind::DATA, &buffer[skip as usize..count])).await?;
        }
        done += count as u64;
    }
    ensure!(done == metadata.len(), "File size changed during transfer");
    session.send_json(&FileMsg::FileEnd { sha256: pair::hex(&hash.finalize()) }).await?;
    ensure!(matches!(file_message(&mut session).await?, FileMsg::FileDone { .. }), "Expected file completion");
    println!("File sent");
    Ok(())
}

async fn pull(phone: &Phone, address: SocketAddr, id: &str, destination: &Path) -> Result<()> {
    let parent = destination.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let partial = tempfile::NamedTempFile::new_in(parent)?;
    let mut file = File::from_std(partial.reopen()?);
    let mut session = phone.connect(address, Role::File).await?;
    session.send_json(&FileMsg::FilePull { id: id.into(), offset: 0 }).await?;
    let FileMsg::FileInfo { id: offered_id, size, offset, .. } = file_message(&mut session).await? else {
        bail!("Expected file information")
    };
    ensure!(offered_id == id && offset == 0, "PC returned a different transfer");
    let mut hash = Sha256::new();
    let mut count = 0;
    let expected = loop {
        let frame = session.recv().await?;
        if frame.kind == kind::DATA {
            count += frame.payload.len() as u64;
            if count > size {
                return reject(&mut session, BadFile::Size).await;
            }
            hash.update(&frame.payload);
            if file.write_all(&frame.payload).await.is_err() {
                return reject(&mut session, BadFile::Disk).await;
            }
            continue;
        }
        match frame.parse::<FileMsg>()? {
            FileMsg::FileEnd { sha256 } => break sha256,
            FileMsg::Error { code, .. } => return Err(PeerError(code).into()),
            FileMsg::Unknown => continue,
            _ => bail!("Expected file data or completion"),
        }
    };
    if count != size {
        return reject(&mut session, BadFile::Size).await;
    }
    if pair::hex(&hash.finalize()) != expected {
        return reject(&mut session, BadFile::Hash).await;
    }
    if file.sync_all().await.is_err() {
        return reject(&mut session, BadFile::Disk).await;
    }
    drop(file);
    if partial.persist_noclobber(destination).is_err() {
        return reject(&mut session, BadFile::Disk).await;
    }
    session.send_json(&FileMsg::FileDone { name: None }).await?;
    println!("File received");
    Ok(())
}

async fn reject(session: &mut Session, reason: BadFile) -> Result<()> {
    session.send_json(&FileMsg::FileBad { reason }).await?;
    bail!("File rejected ({reason:?})")
}

async fn file_message(session: &mut Session) -> Result<FileMsg> {
    loop {
        match session.recv_json::<FileMsg>().await? {
            FileMsg::Error { code, .. } => return Err(PeerError(code).into()),
            FileMsg::FileBad { reason } => bail!("PC rejected the file ({reason:?})"),
            FileMsg::Unknown => continue,
            message => return Ok(message),
        }
    }
}

async fn misbehave(phone: &Phone, address: SocketAddr, mode: &str) -> Result<()> {
    let mut session = phone.connect(address, Role::File).await?;
    match mode {
        "unknown-kind" => session.send(&Frame::new(0xff, Vec::new())).await?,
        "oversized" => session.send_raw(&(MAX_PAYLOAD as u32 + 2).to_be_bytes()).await?,
        _ => bail!("{USAGE}"),
    }
    let reply = session.recv_json::<FileMsg>().await?;
    ensure!(
        matches!(reply, FileMsg::Error { code: lk_proto::msg::ErrorCode::BadRequest, .. }),
        "Expected PC to reject the frame"
    );
    println!("PC rejected the malformed frame");
    Ok(())
}

fn new_transfer_id() -> Result<String> {
    let mut id = [0; 16];
    SystemRandom::new().fill(&mut id).map_err(|_| anyhow::anyhow!("cannot generate transfer ID"))?;
    id[6] = (id[6] & 0x0f) | 0x40;
    id[8] = (id[8] & 0x3f) | 0x80;
    let text = pair::hex(&id);
    Ok(format!("{}-{}-{}-{}-{}", &text[..8], &text[8..12], &text[12..16], &text[16..20], &text[20..]))
}

fn unix_ms(time: SystemTime) -> u64 {
    let elapsed = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
}
