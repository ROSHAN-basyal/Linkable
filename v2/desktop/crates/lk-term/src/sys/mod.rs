//! The few system calls the standard library does not offer.

mod process;
mod pty;
mod tty;

pub(crate) use process::{
    Signals, detach, exit_code, foreground_group, group_exists, hang_up, ignore_hangup, kill, open_pidfd, same_user,
};
pub(crate) use pty::{Pty, Shell, remember_environment};
pub(crate) use tty::{RawTty, Settings, reopen, window_size};

use std::io;
use std::os::fd::RawFd;
use std::time::Duration;

fn checked(result: libc::c_int) -> io::Result<libc::c_int> {
    if result == -1 { Err(io::Error::last_os_error()) } else { Ok(result) }
}

/// A file descriptor for `poll`. Negative ones are ignored.
pub(crate) fn poll_fd(fd: RawFd, events: libc::c_short) -> libc::pollfd {
    libc::pollfd { fd, events, revents: 0 }
}

/// Waits until something can be done. A signal may end the wait early.
pub(crate) fn poll(fds: &mut [libc::pollfd], timeout: Option<Duration>) -> io::Result<()> {
    // Rounded up, or a wait of less than a millisecond would turn into a busy loop.
    let milliseconds = timeout.map_or(-1, |time| time.as_micros().div_ceil(1_000).min(i32::MAX as u128) as i32);
    // SAFETY: the pointer and the length describe the same slice.
    match checked(unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, milliseconds) }) {
        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
            fds.iter_mut().for_each(|fd| fd.revents = 0);
            Ok(())
        }
        result => result.map(drop),
    }
}
