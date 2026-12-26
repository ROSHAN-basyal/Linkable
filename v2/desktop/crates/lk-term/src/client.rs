//! What the command line does with terminals that are already shared.

use crate::launch::Session;
use crate::socket;
use lk_proto::Frame;
use lk_proto::msg::{FromHost, TermInfo, ToHost, ViewerKind};
use std::io;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// Hosts answer at once. One that does not is stuck, and must not hold up the others.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);
/// A program that ignores the hangup is killed after 3 seconds.
const STOP_TIMEOUT: Duration = Duration::from_secs(5);

/// The full id for the beginning of one.
///
/// Fails with `NotFound` when there is none, and with `InvalidInput` when several begin like this.
pub fn find(start: &str) -> io::Result<String> {
    let mut ids = socket::ids()?;
    if ids.iter().any(|id| id == start) {
        return Ok(start.to_owned());
    }
    ids.retain(|id| !start.is_empty() && id.starts_with(start));
    match ids.pop() {
        None => Err(io::ErrorKind::NotFound.into()),
        Some(id) if ids.is_empty() => Ok(id),
        Some(_) => Err(io::ErrorKind::InvalidInput.into()),
    }
}

pub fn attach(id: &str) -> io::Result<Session> {
    let path = socket::path(id)?;
    let stream = socket::connect(&path).inspect_err(|error| {
        if error.kind() == io::ErrorKind::ConnectionRefused {
            let _ = socket::remove_stale(&path);
        }
    })?;
    Ok(Session { id: id.to_owned(), stream, fresh: false })
}

fn observe(id: &str) -> io::Result<UnixStream> {
    let mut stream = attach(id)?.stream;
    stream.set_read_timeout(Some(ANSWER_TIMEOUT))?;
    stream.set_write_timeout(Some(ANSWER_TIMEOUT))?;
    send(&mut stream, &ToHost::Attach { viewer: ViewerKind::Observer, cols: 0, rows: 0 })?;
    Ok(stream)
}

fn send(stream: &mut UnixStream, message: &ToHost) -> io::Result<()> {
    Frame::json(message).and_then(|frame| frame.write_to(stream)).map_err(io::Error::other)
}

fn receive(stream: &mut UnixStream) -> io::Result<FromHost> {
    Frame::read_from(stream).and_then(|frame| frame.parse()).map_err(io::Error::other)
}

/// All shared terminals of this user, the oldest first.
pub fn list() -> io::Result<Vec<TermInfo>> {
    let mut terminals: Vec<TermInfo> = socket::ids()?
        .iter()
        .filter_map(|id| match receive(&mut observe(id).ok()?) {
            Ok(FromHost::Meta { info, private: false, .. }) => Some(info),
            _ => None,
        })
        .collect();
    terminals.sort_by_key(|info| info.created);
    Ok(terminals)
}

/// Whether a prepared terminal is currently available to paired phones.
pub fn is_shared(id: &str) -> io::Result<bool> {
    match receive(&mut observe(id)?)? {
        FromHost::Meta { private, .. } => Ok(!private),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }
}

/// Changes phone access without stopping the program or its PC viewer.
pub fn set_shared(id: &str, enabled: bool) -> io::Result<()> {
    let mut stream = observe(id)?;
    send(&mut stream, &ToHost::Share { enabled })?;
    loop {
        match receive(&mut stream)? {
            FromHost::Sharing { enabled: shared } if shared == enabled => return Ok(()),
            FromHost::Exit { .. } => return Err(io::ErrorKind::NotFound.into()),
            _ => (),
        }
    }
}

/// Ends a terminal and waits until it is gone.
pub fn stop(id: &str) -> io::Result<()> {
    let mut stream = observe(id)?;
    send(&mut stream, &ToHost::End { shared_only: false })?;
    let deadline = Instant::now() + STOP_TIMEOUT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        stream.set_read_timeout(Some(left))?;
        if let FromHost::Exit { .. } = receive(&mut stream)? {
            return Ok(());
        }
    }
}
