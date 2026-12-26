//! Processes, process groups and signals.

use super::checked;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};

/// The process group that has the keyboard of a terminal.
pub(crate) fn foreground_group(terminal: RawFd) -> Option<i32> {
    // SAFETY: only asks.
    Some(unsafe { libc::tcgetpgrp(terminal) }).filter(|&group| group > 0)
}

fn signal_group(group: i32, signal: libc::c_int) {
    // 0 and 1 would mean our own group and every process.
    if group > 1 {
        // SAFETY: no memory involved.
        unsafe { libc::kill(-group, signal) };
    }
}

/// Tells a group that its terminal is gone. Stopped jobs only notice when they are continued.
pub(crate) fn hang_up(group: i32) {
    signal_group(group, libc::SIGHUP);
    signal_group(group, libc::SIGCONT);
}

pub(crate) fn kill(group: i32) {
    signal_group(group, libc::SIGKILL);
}

pub(crate) fn group_exists(group: i32) -> bool {
    // SAFETY: signal 0 only checks.
    group > 1 && unsafe { libc::kill(-group, 0) } == 0
}

pub(crate) fn exit_code(status: ExitStatus) -> i32 {
    // The same number that a shell reports.
    status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))
}

pub(crate) fn open_pidfd(pid: u32) -> io::Result<OwnedFd> {
    // SAFETY: returns a new descriptor, already with close-on-exec.
    unsafe {
        let fd = libc::syscall(libc::SYS_pidfd_open, pid as libc::pid_t, 0);
        checked(fd as libc::c_int)?;
        Ok(OwnedFd::from_raw_fd(fd as RawFd))
    }
}

/// Lets `command` outlive this process and the terminal it was started from.
pub(crate) fn detach(command: &mut Command) {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // SAFETY: only system calls that are allowed between fork and exec.
    unsafe { command.pre_exec(|| checked(libc::setsid()).and_then(|_| ignore_hangup())) };
}

pub(crate) fn ignore_hangup() -> io::Result<()> {
    // SAFETY: installs no handler of ours.
    if unsafe { libc::signal(libc::SIGHUP, libc::SIG_IGN) } == libc::SIG_ERR {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the other end of a Unix socket belongs to this user.
pub(crate) fn same_user(socket: &impl AsRawFd) -> io::Result<bool> {
    let mut peer = libc::ucred { pid: 0, uid: libc::uid_t::MAX, gid: libc::gid_t::MAX };
    let mut length = size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: the pointer and the length describe the same structure.
    unsafe {
        checked(libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&raw mut peer).cast(),
            &mut length,
        ))?;
        Ok(peer.uid == libc::geteuid())
    }
}

/// Signals as something to `poll`, instead of handlers that interrupt.
pub(crate) struct Signals {
    fd: OwnedFd,
    before: libc::sigset_t,
}

impl Signals {
    pub(crate) fn new(signals: &[libc::c_int]) -> io::Result<Self> {
        // SAFETY: sigemptyset and pthread_sigmask initialize the sets before they are used.
        unsafe {
            let mut mask = MaybeUninit::<libc::sigset_t>::uninit();
            let mut before = MaybeUninit::<libc::sigset_t>::uninit();
            checked(libc::sigemptyset(mask.as_mut_ptr()))?;
            let mut mask = mask.assume_init();
            for &signal in signals {
                checked(libc::sigaddset(&mut mask, signal))?;
            }
            let fd = OwnedFd::from_raw_fd(checked(libc::signalfd(-1, &mask, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK))?);
            match libc::pthread_sigmask(libc::SIG_BLOCK, &mask, before.as_mut_ptr()) {
                0 => Ok(Self { fd, before: before.assume_init() }),
                error => Err(io::Error::from_raw_os_error(error)),
            }
        }
    }

    pub(crate) fn next(&self) -> Option<libc::c_int> {
        let mut info = MaybeUninit::<libc::signalfd_siginfo>::uninit();
        let size = size_of::<libc::signalfd_siginfo>();
        // SAFETY: the kernel writes whole structures only.
        unsafe {
            let read = libc::read(self.fd.as_raw_fd(), info.as_mut_ptr().cast(), size);
            (read == size as isize).then(|| info.assume_init().ssi_signo as libc::c_int)
        }
    }
}

impl AsRawFd for Signals {
    fn as_raw_fd(&self) -> RawFd {
        self.fd.as_raw_fd()
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        // SAFETY: `before` was filled in by pthread_sigmask.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &self.before, std::ptr::null_mut()) };
    }
}
