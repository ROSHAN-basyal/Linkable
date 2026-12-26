//! Starts the process that hosts a new shared terminal.

use crate::{socket, sys};
use lk_proto::ipc::{Command as Request, ToDaemon};
use lk_proto::{Frame, TERM_ID_ENV, paths};
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// The hidden subcommand that runs a host.
pub const HOST_COMMAND: &str = "__term-host";

const START_TIMEOUT: Duration = Duration::from_secs(2);

/// A viewer's connection to a shared terminal.
pub struct Session {
    pub id: String,
    pub(crate) stream: UnixStream,
    pub(crate) fresh: bool,
}

/// Starts a host with this executable. The shell in it starts when the viewer connects.
pub fn launch(executable: &Path, shared: bool) -> io::Result<Session> {
    let id = free_id()?;
    let mut last = None;
    for mut command in [scope(executable, &id, shared), Some(plain(executable, &id, shared))].into_iter().flatten() {
        sys::detach(&mut command);
        match command.spawn().and_then(|child| wait_for(child, &id)) {
            Ok(stream) => return Ok(Session { id, stream, fresh: true }),
            Err(error) => last = Some(error),
        }
    }
    Err(last.unwrap_or_else(|| io::ErrorKind::NotFound.into()))
}

/// Six characters are enough to tell terminals apart, and short enough to type.
fn free_id() -> io::Result<String> {
    const CHARACTERS: &[u8; 32] = b"abcdefghijkmnpqrstuvwxyz23456789";
    let mut random = File::open("/dev/urandom")?;
    loop {
        let mut bytes = [0; 6];
        random.read_exact(&mut bytes)?;
        let id: String = bytes.iter().map(|byte| char::from(CHARACTERS[usize::from(byte % 32)])).collect();
        if !socket::path(&id)?.exists() {
            return Ok(id);
        }
    }
}

fn plain(executable: &Path, id: &str, shared: bool) -> Command {
    let mut command = Command::new(executable);
    start_host(&mut command, id, shared);
    command
}

fn start_host(command: &mut Command, id: &str, shared: bool) {
    command.args([HOST_COMMAND, id]);
    if !shared {
        command.arg("--private");
    }
}

/// A scope of its own keeps the terminal alive when the PC terminal's own unit is stopped, and makes
/// it visible in `systemctl --user`.
fn scope(executable: &Path, id: &str, shared: bool) -> Option<Command> {
    let runtime = paths::runtime_dir().ok()?;
    // Without a user manager systemd-run would only waste time looking for one.
    if !runtime.parent()?.join("systemd/private").exists() {
        return None;
    }
    let mut command = Command::new("systemd-run");
    command
        .args(["--user", "--scope", "--quiet", "--collect"])
        .arg(format!("--unit=linkable-term-{id}"))
        .arg("--description=Terminal shared by Linkable")
        .arg("--")
        .arg(executable);
    start_host(&mut command, id, shared);
    sys::remember_environment(&mut command);
    Some(command)
}

fn wait_for(mut child: std::process::Child, id: &str) -> io::Result<UnixStream> {
    let path = socket::path(id)?;
    let deadline = Instant::now() + START_TIMEOUT;
    loop {
        let error = match socket::connect(&path) {
            Ok(stream) => return Ok(stream),
            Err(error) => error,
        };
        if !matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused) {
            return Err(error);
        }
        if child.try_wait()?.is_some() {
            return Err(io::Error::other("The terminal host could not start"));
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::new(io::ErrorKind::TimedOut, "The terminal host did not start"));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// The shared terminal this process runs in. The variable alone does not count: programs such as tmux
/// or a new terminal window inherit it although they have terminals of their own.
pub fn current() -> Option<String> {
    let id = std::env::var(TERM_ID_ENV).ok().filter(|id| paths::is_term_id(id))?;
    // SAFETY: only asks.
    let leader = unsafe { libc::getsid(0) };
    let stat = std::fs::read_to_string(format!("/proc/{leader}/stat")).ok()?;
    // The name is in parentheses and may contain anything. State and parent follow it.
    let parent = stat.rsplit_once(')')?.1.split_ascii_whitespace().nth(1)?;
    let arguments = std::fs::read(format!("/proc/{parent}/cmdline")).ok()?;
    let mut arguments = arguments.split(|&byte| byte == 0).skip(1);
    (arguments.next()? == HOST_COMMAND.as_bytes() && arguments.next()? == id.as_bytes()).then_some(id)
}

/// Tells the daemon about a new terminal, so that phones see it at once. Without a daemon nothing is
/// lost: it looks for terminals when it starts.
pub(crate) fn announce(id: &str) {
    let tell = || -> io::Result<()> {
        let mut stream = socket::connect(&paths::daemon_socket()?)?;
        stream.set_write_timeout(Some(Duration::from_millis(20)))?;
        let request = ToDaemon::Req { id: 1, command: Request::TermAdded { id: id.to_owned() } };
        Frame::json(&request).and_then(|frame| frame.write_to(&mut stream)).map_err(io::Error::other)
    };
    let _ = tell();
}
