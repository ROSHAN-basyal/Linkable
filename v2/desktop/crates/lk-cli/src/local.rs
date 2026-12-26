//! Client of the daemon's local control socket.

use std::env;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::time::Duration;

use lk_proto::frame::aio;
use lk_proto::ipc::{AppState, Command, FromDaemon, Pairing, ToDaemon};
use lk_proto::{Frame, paths};
use serde_json::Value;
use tokio::net::UnixStream;
use tokio::runtime::{Builder, Runtime};
use tokio::sync::mpsc;
use tokio::time::timeout;

use crate::strings;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(3);

#[derive(PartialEq, Eq)]
pub(crate) enum Probe {
    Ready,
    NoPhones,
    Starting,
    Missing,
    Unavailable,
}

pub(crate) fn runtime() -> io::Result<Runtime> {
    Builder::new_current_thread().enable_all().build()
}

async fn connect() -> io::Result<UnixStream> {
    let socket = UnixStream::connect(paths::daemon_socket()?).await?;
    // The kernel supplies the effective UID of the socket's peer.
    if socket.peer_cred()?.uid() != unsafe { libc::geteuid() } {
        return Err(io::Error::new(ErrorKind::PermissionDenied, strings::DAEMON_DENIED));
    }
    Ok(socket)
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::ConnectionRefused)
}

async fn connect_for_request() -> io::Result<UnixStream> {
    connect()
        .await
        .map_err(|error| if is_missing(&error) { io::Error::new(error.kind(), strings::DAEMON_OFFLINE) } else { error })
}

async fn receive(socket: &mut UnixStream) -> io::Result<FromDaemon> {
    loop {
        let frame = aio::read(socket).await.map_err(io::Error::other)?;
        let value: Value = frame.parse().map_err(io::Error::other)?;
        match value.get("t").and_then(Value::as_str) {
            Some("res" | "event") => {
                return serde_json::from_value(value).map_err(|_| io::Error::other(strings::DAEMON_RESPONSE));
            }
            Some(_) => (),
            None => return Err(io::Error::other(strings::DAEMON_RESPONSE)),
        }
    }
}

async fn request(socket: &mut UnixStream, id: u64, command: Command) -> io::Result<Option<Value>> {
    let frame = Frame::json(&ToDaemon::Req { id, command }).map_err(io::Error::other)?;
    aio::write(socket, &frame).await.map_err(io::Error::other)?;
    loop {
        if let FromDaemon::Res { id: reply, ok, data, error } = receive(socket).await? {
            if reply != id {
                return Err(io::Error::other(strings::DAEMON_RESPONSE));
            }
            return if ok { Ok(data) } else { Err(strings::rejected(error)) };
        }
    }
}

fn response_state(data: Option<Value>) -> io::Result<AppState> {
    serde_json::from_value(data.unwrap_or_default()).map_err(|_| io::Error::other(strings::DAEMON_RESPONSE))
}

fn timeout_error() -> io::Error {
    io::Error::new(ErrorKind::TimedOut, strings::DAEMON_TIMEOUT)
}

pub(crate) async fn call(command: Command) -> io::Result<Option<Value>> {
    timeout(REQUEST_TIMEOUT, async { request(&mut connect_for_request().await?, 1, command).await })
        .await
        .map_err(|_| timeout_error())?
}

pub(crate) async fn command(command: Command) -> io::Result<()> {
    call(command).await.map(|_| ())
}

pub(crate) async fn state() -> io::Result<AppState> {
    response_state(call(Command::State {}).await?)
}

pub(crate) async fn probe(budget: Duration) -> Probe {
    timeout(budget, async {
        let mut socket = match connect().await {
            Ok(socket) => socket,
            Err(error) if is_missing(&error) => return Probe::Missing,
            Err(_) => return Probe::Unavailable,
        };
        match request(&mut socket, 1, Command::State {}).await.and_then(response_state) {
            Ok(state) if state.phones.is_empty() => Probe::NoPhones,
            Ok(_) => Probe::Ready,
            Err(_) => Probe::Unavailable,
        }
    })
    .await
    .unwrap_or(Probe::Unavailable)
}

pub(crate) async fn pairing_events() -> io::Result<(Pairing, mpsc::Receiver<io::Result<Pairing>>)> {
    let (mut socket, initial) = timeout(REQUEST_TIMEOUT, async {
        let mut socket = connect_for_request().await?;
        request(&mut socket, 1, Command::Subscribe {}).await?;
        let state = response_state(request(&mut socket, 2, Command::State {}).await?)?;
        Ok::<_, io::Error>((socket, state.pairing))
    })
    .await
    .map_err(|_| timeout_error())??;
    let (sender, receiver) = mpsc::channel(8);
    // A frame read continues while the pairing prompt waits for input.
    tokio::spawn(async move {
        loop {
            let result = match receive(&mut socket).await {
                Ok(FromDaemon::Event { name, mut data }) if name == "state" => {
                    let pairing = data.get_mut("pairing").map(Value::take).unwrap_or_default();
                    serde_json::from_value(pairing).map_err(|_| io::Error::other(strings::DAEMON_RESPONSE))
                }
                Ok(_) => continue,
                Err(error) => Err(error),
            };
            let failed = result.is_err();
            if sender.send(result).await.is_err() || failed {
                break;
            }
        }
    });
    Ok((initial, receiver))
}

/// Starts the daemon if `linkable setup`, or a package, has installed it. Does not wait: sharing works
/// without it, and it finds this terminal by itself.
pub(crate) fn start_daemon() -> Probe {
    let home = |variable: &str, fallback: &str| {
        let directory = env::var_os(variable).map(PathBuf::from).filter(|path| path.is_absolute());
        directory.or_else(|| env::var_os("HOME").map(|home| Path::new(&home).join(fallback)))
    };
    let own = [home("XDG_CONFIG_HOME", ".config"), home("XDG_DATA_HOME", ".local/share")];
    let shared = ["/etc", "/usr/local/lib", "/usr/lib"].map(|path| Some(PathBuf::from(path)));
    let mut directories = own.into_iter().chain(shared).flatten();
    if !directories.any(|directory| directory.join("systemd/user/linkable.service").exists()) {
        return Probe::Missing;
    }
    let started = Process::new("systemctl")
        .args(["--user", "--no-block", "start", "linkable.service"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match started {
        Ok(mut systemctl) => {
            std::thread::spawn(move || systemctl.wait());
            Probe::Starting
        }
        Err(_) => Probe::Missing,
    }
}
