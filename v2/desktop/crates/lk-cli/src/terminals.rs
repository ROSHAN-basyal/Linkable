//! Sharing this terminal, and the commands for terminals that are already shared.

use std::env;
use std::ffi::OsStr;
use std::io::{self, Write};
use std::time::Duration;

use lk_term::{End, Session};

use crate::{local, print_line, require_tty, strings};

/// The prompt must not wait for a slow daemon.
const PROBE_TIMEOUT: Duration = Duration::from_millis(20);

pub(crate) fn share(shared: bool) -> io::Result<i32> {
    if lk_term::current().is_some() {
        return print_line(strings::ALREADY_SHARED);
    }
    require_tty()?;
    let session = lk_term::launch(&env::current_exe()?, shared)?;
    if shared {
        let probe =
            local::runtime().map_or(local::Probe::Unavailable, |runtime| runtime.block_on(local::probe(PROBE_TIMEOUT)));
        let probe = if probe == local::Probe::Missing { local::start_daemon() } else { probe };
        print_line(strings::shared(probe))?;
    }
    view(session)
}

/// Without an id: the only terminal whose window was closed, or else the only one there is.
pub(crate) fn attach(id: Option<&OsStr>) -> io::Result<i32> {
    require_tty()?;
    let id = match id {
        Some(id) => find(id)?,
        None => {
            let terms = lk_term::list()?;
            let all: Vec<_> = terms.iter().collect();
            let closed: Vec<_> = terms.iter().filter(|term| !term.pc_open).collect();
            match (closed.as_slice(), all.as_slice()) {
                ([term], _) | ([], [term]) => term.id.clone(),
                (_, []) => return Err(io::Error::other(strings::NO_TERMINALS)),
                _ => return Err(io::Error::other(strings::SEVERAL_TERMS)),
            }
        }
    };
    if lk_term::current().is_some_and(|own| own == id) {
        // It would show itself in itself for ever.
        return print_line(strings::ALREADY_SHARED);
    }
    view(lk_term::attach(&id).map_err(explain)?)
}

fn view(session: Session) -> io::Result<i32> {
    match lk_term::view(session, strings::OTHER_WINDOW_SIZE)? {
        End::Exited(code) => Ok(code),
        End::Closed(signal) => Ok(128 + signal),
        End::Lost => {
            let _ = writeln!(io::stderr(), "{}", strings::HOST_LOST);
            Ok(1)
        }
    }
}

pub(crate) fn stop(id: &OsStr) -> io::Result<i32> {
    lk_term::stop(&find(id)?).map(|()| 0).map_err(explain)
}

pub(crate) fn list() -> io::Result<i32> {
    let terms = lk_term::list()?;
    if terms.is_empty() {
        return print_line(strings::NO_TERMINALS);
    }
    let mut stdout = io::stdout().lock();
    for term in terms {
        writeln!(stdout, "{}", strings::term(&term))?;
    }
    stdout.flush()?;
    Ok(0)
}

fn find(id: &OsStr) -> io::Result<String> {
    lk_term::find(&id.to_string_lossy()).map_err(explain)
}

fn explain(error: io::Error) -> io::Error {
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
            io::Error::new(error.kind(), strings::TERM_NOT_FOUND)
        }
        io::ErrorKind::InvalidInput => io::Error::new(error.kind(), strings::SEVERAL_TERMS),
        _ => error,
    }
}
