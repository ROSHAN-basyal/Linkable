//! The shared terminal itself: a pseudo terminal with a shell in it.

use super::{checked, open_pidfd, tty};
use crate::Size;
use std::ffi::{CStr, OsStr, OsString};
use std::fs::File;
use std::io;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

/// systemd sets this for everything it starts. The shell must see what the user's own shell had.
const INVOCATION: &str = "INVOCATION_ID";
const ORIGINAL_INVOCATION: &str = "LINKABLE_INVOCATION_ID";

/// Signals that this process or its parents may have changed for their children.
const SIGNALS: &[libc::c_int] = &[
    libc::SIGHUP,
    libc::SIGINT,
    libc::SIGQUIT,
    libc::SIGTERM,
    libc::SIGPIPE,
    libc::SIGCHLD,
    libc::SIGTSTP,
    libc::SIGTTIN,
    libc::SIGTTOU,
];

pub(crate) struct Pty {
    pub(crate) master: File,
}

pub(crate) struct Shell {
    pub(crate) child: Child,
    /// Becomes readable when the shell exits.
    pub(crate) pidfd: OwnedFd,
    pub(crate) name: String,
}

impl Pty {
    /// Starts the user's shell in a new terminal, with the settings of the one they typed in before.
    pub(crate) fn start(size: Size, settings: Option<&tty::Settings>, id: &str) -> io::Result<(Self, Shell)> {
        let (mut master, mut slave) = (-1, -1);
        let size = winsize(size);
        // SAFETY: openpty returns two new descriptors, and from here on nothing else owns them.
        let (master, slave) = unsafe {
            checked(libc::openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size))?;
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        for file in [&master, &slave] {
            // SAFETY: changes flags of a descriptor we own.
            checked(unsafe { libc::fcntl(file.as_raw_fd(), libc::F_SETFD, libc::FD_CLOEXEC) })?;
        }
        // SAFETY: as above. A new master has no other flags that matter.
        checked(unsafe { libc::fcntl(master.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) })?;
        if let Some(settings) = settings {
            settings.apply(slave.as_raw_fd())?;
        }

        let path = shell_path();
        let mut command = Command::new(&path);
        command
            .env(lk_proto::TERM_ID_ENV, id)
            .env_remove(ORIGINAL_INVOCATION)
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave));
        match std::env::var_os(ORIGINAL_INVOCATION) {
            Some(original) if original.is_empty() => _ = command.env_remove(INVOCATION),
            Some(original) => _ = command.env(INVOCATION, original),
            None => (),
        }
        // SAFETY: only system calls that are allowed between fork and exec.
        unsafe { command.pre_exec(own_terminal) };
        let mut child = command.spawn()?;
        let pidfd = open_pidfd(child.id()).inspect_err(|_| {
            let _ = child.kill();
            let _ = child.wait();
        })?;
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        Ok((Self { master }, Shell { child, pidfd, name }))
    }

    /// The program gets a SIGWINCH when this changes something.
    pub(crate) fn resize(&self, size: Size) -> io::Result<()> {
        // SAFETY: only reads the structure.
        checked(unsafe { libc::ioctl(self.master.as_raw_fd(), libc::TIOCSWINSZ, &winsize(size)) }).map(drop)
    }
}

/// Keeps the caller's INVOCATION_ID for the shell when systemd is about to replace it.
pub(crate) fn remember_environment(command: &mut Command) {
    command.env(ORIGINAL_INVOCATION, std::env::var_os(INVOCATION).unwrap_or_default());
}

fn winsize(size: Size) -> libc::winsize {
    libc::winsize { ws_row: size.rows, ws_col: size.cols, ws_xpixel: 0, ws_ypixel: 0 }
}

/// Runs in the child: a new session with this terminal, and signals as in a login shell.
fn own_terminal() -> io::Result<()> {
    // SAFETY: plain system calls on this process and its standard input.
    unsafe {
        let mut none = MaybeUninit::<libc::sigset_t>::uninit();
        libc::sigemptyset(none.as_mut_ptr());
        checked(libc::sigprocmask(libc::SIG_SETMASK, none.as_ptr(), std::ptr::null_mut()))?;
        for &signal in SIGNALS {
            libc::signal(signal, libc::SIG_DFL);
        }
        checked(libc::setsid())?;
        checked(libc::ioctl(libc::STDIN_FILENO, libc::TIOCSCTTY, 0))?;
        Ok(())
    }
}

/// `$SHELL`, else the login shell from the user database.
fn shell_path() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .or_else(login_shell)
        .unwrap_or_else(|| "/bin/sh".into())
        .into()
}

fn login_shell() -> Option<OsString> {
    let mut buffer = vec![0_u8; 16 * 1024];
    let mut entry = MaybeUninit::<libc::passwd>::uninit();
    let mut found = std::ptr::null_mut();
    // SAFETY: the strings of the entry live in `buffer`, and are copied before it is dropped.
    unsafe {
        let error =
            libc::getpwuid_r(libc::getuid(), entry.as_mut_ptr(), buffer.as_mut_ptr().cast(), buffer.len(), &mut found);
        if error != 0 || found.is_null() || (*found).pw_shell.is_null() {
            return None;
        }
        let shell = CStr::from_ptr((*found).pw_shell).to_bytes();
        (!shell.is_empty()).then(|| OsStr::from_bytes(shell).to_owned())
    }
}
