//! The local socket for the app and the command line (PROTOCOL.md 7).

use std::{
    fs::{self, File, OpenOptions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use anyhow::{Context, bail};
use lk_proto::ipc::{Command, FromDaemon, ToDaemon};
use tokio::{
    net::{UnixListener, UnixStream},
    task::JoinSet,
    time::{Instant, sleep, sleep_until, timeout},
};

use crate::{identity, shared::Shared, wire};

const CONCURRENT_CLIENTS: usize = 64;
const CONCURRENT_COMMANDS: usize = 8;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const UPDATE_INTERVAL: Duration = Duration::from_millis(100);

pub(crate) struct Socket {
    listener: UnixListener,
    path: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

impl Socket {
    pub(crate) async fn bind(dir: &Path) -> anyhow::Result<Self> {
        identity::private_dir(dir)?;
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(dir.join("daemon.lock"))?;
        if !lock.metadata()?.is_file() {
            bail!("The daemon lock must be a regular file");
        }
        // Closing the descriptor releases the lock, even after a crash.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error()).context("Lock the daemon runtime directory");
        }
        let path = dir.join("daemon.sock");
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.file_type().is_socket() => match UnixStream::connect(&path).await {
                Ok(_) => bail!("A Linkable daemon is already running"),
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(&path)?,
                Err(e) => return Err(e).context("Check the existing daemon socket"),
            },
            Ok(_) => bail!("The daemon socket path is already in use"),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("Check the daemon socket path"),
        }
        let listener = UnixListener::bind(&path).context("Bind the daemon socket")?;
        let metadata = fs::symlink_metadata(&path)?;
        let socket = Self { listener, path, identity: (metadata.dev(), metadata.ino()), _lock: lock };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        Ok(socket)
    }

    pub(crate) async fn serve(&self, shared: Arc<Shared>) -> anyhow::Result<()> {
        let uid = nix::unistd::geteuid().as_raw();
        let mut clients = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept() => {
                    let Ok((socket, _)) = accepted else {
                        // Out of descriptors, most likely. That passes, and the phones do not need this socket.
                        sleep(Duration::from_millis(500)).await;
                        continue;
                    };
                    if clients.len() < CONCURRENT_CLIENTS && socket.peer_cred().is_ok_and(|creds| creds.uid() == uid) {
                        let shared = shared.clone();
                        clients.spawn(async move {
                            let _ = client(socket, shared).await;
                        });
                    }
                }
                _ = clients.join_next(), if !clients.is_empty() => {}
            }
        }
    }
}

impl Drop for Socket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| (m.dev(), m.ino()) == self.identity) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Serve one client. Commands that wait for a phone, a terminal or many files run on the side, so that they do not hold up
/// its other requests; everything else happens in the order it was asked for.
async fn client(socket: UnixStream, shared: Arc<Shared>) -> anyhow::Result<()> {
    let mut running = JoinSet::new();
    let result = answer(socket, &shared, &mut running).await;
    // `linkable send` may be gone already, but the user still wants the files sent.
    while running.join_next().await.is_some() {}
    result
}

async fn answer(socket: UnixStream, shared: &Arc<Shared>, running: &mut JoinSet<FromDaemon>) -> anyhow::Result<()> {
    let (mut requests, mut answers) = socket.into_split();
    let mut reader = wire::Reader::default();
    let mut changed = shared.changed.subscribe();
    let mut subscribed = false;
    let mut update_at = Instant::now();
    let mut listening = true;
    while listening || !running.is_empty() {
        tokio::select! {
            frame = reader.read(&mut requests), if listening && running.len() < CONCURRENT_COMMANDS => {
                let frame = match frame {
                    Err(error) if error.is::<io::Error>() => {
                        listening = false;
                        continue;
                    }
                    frame => frame?,
                };
                let ToDaemon::Req { id, command } = frame.parse::<ToDaemon>().map_err(wire::frame_error)?;
                if command == (Command::Subscribe {}) {
                    // The first event follows at once, so a client can live on events alone.
                    subscribed = true;
                    changed.mark_changed();
                }
                if is_slow(&command) {
                    let shared = shared.clone();
                    running.spawn(async move { run(&shared, id, command).await });
                } else {
                    let response = run(shared, id, command).await;
                    wire::json(&mut answers, &response).await?;
                }
            }
            Some(done) = running.join_next(), if !running.is_empty() => wire::json(&mut answers, &done?).await?,
            _ = async {
                let _ = changed.clone().changed().await;
                sleep_until(update_at).await;
            }, if subscribed && listening => {
                changed.borrow_and_update();
                let event = FromDaemon::Event { name: "state".into(), data: shared.snapshot()? };
                wire::json(&mut answers, &event).await?;
                update_at = Instant::now() + UPDATE_INTERVAL;
            }
        }
    }
    Ok(())
}

fn is_slow(command: &Command) -> bool {
    matches!(
        command,
        Command::NotifReply { .. }
            | Command::TermEnd { .. }
            | Command::SendFiles { .. }
            | Command::AgentNotify { .. }
            | Command::AgentAsk { .. }
    )
}

async fn run(shared: &Arc<Shared>, id: u64, command: Command) -> FromDaemon {
    match timeout(COMMAND_TIMEOUT, shared.command(command)).await {
        Ok(Ok(data)) => FromDaemon::Res { id, ok: true, data, error: None },
        Ok(Err(error)) => FromDaemon::Res { id, ok: false, data: None, error: Some(format!("{error:#}")) },
        Err(_) => FromDaemon::Res { id, ok: false, data: None, error: Some("That took too long.".into()) },
    }
}
