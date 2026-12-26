//! The local viewer: connects the PC terminal it runs in with a host.

mod core;
mod window;

#[cfg(test)]
pub(crate) use self::core::{Core, Probe};
#[cfg(not(test))]
use self::core::{Core, Probe};

use crate::filter::InputFilter;
use crate::launch::Session;
use crate::sys::{self, RawTty, Signals};
use crate::wire::{self, Queue, Reader};
use std::fs::{File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// How long to wait for a terminal that does not answer questions. Others need a few milliseconds.
const PROBE_TIMEOUT: Duration = Duration::from_millis(100);
const CHUNK: usize = 64 * 1024;

/// Terminals keep a stack of titles. Programs may change the title of the window while it is shared.
const SAVE_TITLE: &[u8] = b"\x1b[22;0t";
const RESTORE_TITLE: &[u8] = b"\x1b[23;0t";

/// What is safe to send in any situation, for when nothing is known about the screen.
const EMERGENCY: &[u8] = b"\x18\x1b[?2026l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1004l\x1b[?1006l\x1b[?2004l\
    \x1b[?1l\x1b>\x1b[?7h\x1b[?25h\x1b[4l\x1b[0m\x1b]8;;\x1b\\\x1b(B\x0f";

/// Why a viewer stopped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The shared terminal ended, with the exit code of its shell.
    Exited(i32),
    /// This window was closed, or a signal ended the viewer. The shared terminal goes on.
    Closed(i32),
    /// The host disappeared without a word.
    Lost,
}

/// Shows a shared terminal in this one until it ends or this window is closed.
///
/// `hint` is shown while the terminal has the size of another window.
pub fn view(session: Session, hint: &str) -> io::Result<End> {
    let mut tty = Tty::open()?;
    session.stream.set_nonblocking(true)?;
    let mut keys = InputFilter::default();
    let probe = tty.probe(&mut keys)?;
    let settings = Some(tty.raw.original());
    let mut core = Core::new(tty.size()?, probe, keys, settings, session.fresh, hint)?;
    let result = run(&mut core, &mut tty, session.stream);
    let rest = std::mem::take(&mut core.display);
    tty.leave(rest, core.restore());
    result
}

/// The terminal this process was started in.
struct Tty {
    input: File,
    output: File,
    signals: Signals,
    raw: RawTty,
}

impl Tty {
    fn open() -> io::Result<Self> {
        let input = sys::reopen(libc::STDIN_FILENO, OpenOptions::new().read(true))?;
        let output = sys::reopen(libc::STDOUT_FILENO, OpenOptions::new().write(true))?;
        let signals = Signals::new(&[
            libc::SIGWINCH,
            libc::SIGHUP,
            libc::SIGINT,
            libc::SIGTERM,
            libc::SIGQUIT,
            libc::SIGTSTP,
            libc::SIGCONT,
        ])?;
        let raw = RawTty::enter(&input, &output, EMERGENCY)?;
        Ok(Self { input, output, signals, raw })
    }

    fn size(&self) -> io::Result<crate::Size> {
        sys::window_size(self.output.as_raw_fd())
    }

    /// Asks the terminal about itself.
    fn probe(&mut self, keys: &mut InputFilter) -> io::Result<Probe> {
        let mut probe = Probe::default();
        let mut display = Queue::default();
        display.push(SAVE_TITLE.to_vec());
        display.push(Probe::questions(keys));
        let end = Instant::now() + PROBE_TIMEOUT;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if probe.complete || left.is_zero() {
                return Ok(probe);
            }
            display.write(&mut self.output, CHUNK)?;
            let mut fds = [
                sys::poll_fd(self.input.as_raw_fd(), libc::POLLIN),
                sys::poll_fd(self.output.as_raw_fd(), if display.is_empty() { 0 } else { libc::POLLOUT }),
            ];
            sys::poll(&mut fds, Some(left))?;
            if fds[0].revents != 0 {
                let bytes = self.read()?;
                probe.add(keys.advance(&bytes));
            }
        }
    }

    /// Fails when the terminal is gone.
    fn read(&mut self) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; 4096];
        let count = match wire::attempt(|| self.input.read(&mut bytes))? {
            Some(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            count => count.unwrap_or(0),
        };
        bytes.truncate(count);
        Ok(bytes)
    }

    /// Puts everything back. The terminal may be gone or stopped, so do not wait for it for ever.
    fn leave(mut self, mut display: Queue, restore: Vec<u8>) {
        // Output that waits is only in the way when the user ended this with a signal.
        display.drop_unstarted();
        display.push(restore);
        display.push(RESTORE_TITLE.to_vec());
        let end = Instant::now() + Duration::from_secs(1);
        while display.write(&mut self.output, CHUNK).is_ok() && !display.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            let mut fds = [sys::poll_fd(self.output.as_raw_fd(), libc::POLLOUT)];
            if left.is_zero()
                || sys::poll(&mut fds, Some(left)).is_err()
                || fds[0].revents & (libc::POLLERR | libc::POLLHUP) != 0
            {
                break;
            }
        }
    }
}

fn run(core: &mut Core, tty: &mut Tty, mut stream: UnixStream) -> io::Result<End> {
    const CLOSED: End = End::Closed(libc::SIGHUP);
    let mut reader = Reader::default();
    loop {
        let now = Instant::now();
        core.due(now)?;
        // Try at once what has just arrived, instead of after another round.
        if !core.display.is_empty() && core.display.write(&mut tty.output, CHUNK).is_err() {
            // The window was closed. The shared terminal goes on without it.
            return Ok(CLOSED);
        }
        if let Some(end) = core.finished() {
            return Ok(end);
        }

        let mut host = 0;
        if core.can_receive() {
            host |= libc::POLLIN;
        }
        if !core.has_ended() && !core.outgoing.is_empty() {
            host |= libc::POLLOUT;
        }
        let mut fds = [
            sys::poll_fd(tty.signals.as_raw_fd(), libc::POLLIN),
            sys::poll_fd(if host == 0 { -1 } else { stream.as_raw_fd() }, host),
            sys::poll_fd(tty.input.as_raw_fd(), if core.can_type() { libc::POLLIN } else { 0 }),
            sys::poll_fd(tty.output.as_raw_fd(), if core.display.is_empty() { 0 } else { libc::POLLOUT }),
        ];
        sys::poll(&mut fds, core.deadline().map(|at| at.saturating_duration_since(now)))?;
        let now = Instant::now();

        if fds[0].revents != 0 {
            while let Some(signal) = tty.signals.next() {
                match signal {
                    libc::SIGWINCH => core.resized(tty.size()?, now)?,
                    libc::SIGCONT => tty.raw.resume()?,
                    // Ctrl+Z goes to the program inside. Stopping the viewer would only freeze the window.
                    libc::SIGTSTP => (),
                    _ => return Ok(End::Closed(signal)),
                }
            }
        }
        if fds[2].revents != 0 {
            match tty.read() {
                Ok(bytes) => core.typed(&bytes, now)?,
                Err(_) => return Ok(CLOSED),
            }
        }
        if fds[1].revents & libc::POLLOUT != 0 && core.outgoing.write(&mut stream, CHUNK).is_err() {
            // The host closes after its last message, which may still be waiting to be read.
            core.outgoing.drop_unstarted();
        }
        if fds[1].revents & !libc::POLLOUT != 0 {
            while core.can_receive() {
                match reader.next(&mut stream) {
                    Ok(Some(frame)) => core.received(frame)?,
                    Ok(None) => break,
                    Err(_) => core.end(End::Lost),
                }
            }
        }
    }
}
