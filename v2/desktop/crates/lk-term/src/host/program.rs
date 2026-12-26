//! The shell in the shared terminal, from its start to its end.

use crate::Size;
use crate::sys::{self, Pty, Shell};
use crate::wire;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant};

/// How long programs may take to react to the hangup before they are killed.
const GRACE: Duration = Duration::from_secs(3);
/// The last output of a shell that has exited is there within microseconds. When a job in the
/// background keeps the terminal open, this much silence means that there is no more.
const LAST_OUTPUT: Duration = Duration::from_millis(20);
/// And when such a job keeps printing, the terminal closes anyway.
const LAST_OUTPUT_TOTAL: Duration = Duration::from_millis(250);

const READ_AT_ONCE: usize = 64 * 1024;

struct Ending {
    kill_at: Instant,
    /// The program that had the keyboard when the end began.
    foreground: Option<i32>,
    killed: bool,
}

struct Exit {
    code: i32,
    at: Instant,
    heard: Instant,
    /// Nothing has the terminal open any more.
    closed: bool,
}

pub(super) struct Program {
    pty: Pty,
    shell: Shell,
    ending: Option<Ending>,
    exit: Option<Exit>,
}

impl Program {
    pub(super) fn start(size: Size, settings: Option<&sys::Settings>, id: &str) -> io::Result<Self> {
        let (pty, shell) = Pty::start(size, settings, id)?;
        Ok(Self { pty, shell, ending: None, exit: None })
    }

    pub(super) fn terminal(&self) -> RawFd {
        self.pty.master.as_raw_fd()
    }

    /// The shell leads its own session and process group.
    pub(super) fn group(&self) -> i32 {
        self.shell.child.id() as i32
    }

    pub(super) fn shell_name(&self) -> &str {
        &self.shell.name
    }

    /// Readable when the shell exits. Not worth watching afterwards.
    pub(super) fn exit_fd(&self) -> RawFd {
        if self.exit.is_none() { self.shell.pidfd.as_raw_fd() } else { -1 }
    }

    pub(super) fn is_running(&self) -> bool {
        self.exit.is_none() && self.ending.is_none()
    }

    pub(super) fn is_open(&self) -> bool {
        self.exit.as_ref().is_none_or(|exit| !exit.closed)
    }

    pub(super) fn resize(&self, size: Size) {
        // Fails only when everything in the terminal is gone, and then the size does not matter.
        let _ = self.pty.resize(size);
    }

    /// Output that is ready, up to a limit. Empty when there is none.
    pub(super) fn read(&mut self, now: Instant) -> Vec<u8> {
        let mut output = vec![0; READ_AT_ONCE];
        let mut length = 0;
        // The kernel hands out at most 4 KiB at a time.
        while length < output.len() {
            match wire::attempt(|| self.pty.master.read(&mut output[length..])) {
                Ok(Some(count @ 1..)) => length += count,
                Ok(None) => break,
                Ok(Some(_)) | Err(_) => {
                    // EIO: no process has the terminal open. Between two programs of a script that
                    // can happen too, so it only counts when the shell is gone.
                    match &mut self.exit {
                        Some(exit) => exit.closed = true,
                        None => self.check_exit(now),
                    }
                    break;
                }
            }
        }
        output.truncate(length);
        if length > 0
            && let Some(exit) = &mut self.exit
        {
            exit.heard = now;
        }
        output
    }

    /// Passes on what fits. The rest stays in the queue.
    pub(super) fn write(&mut self, input: &mut wire::Queue) {
        struct Master<'a>(&'a Pty);
        impl Write for Master<'_> {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                (&self.0.master).write(bytes)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        if input.write(&mut Master(&self.pty), 16 * 1024).is_err() {
            // Nobody will read it any more.
            *input = wire::Queue::default();
        }
    }

    pub(super) fn check_exit(&mut self, now: Instant) {
        if self.exit.is_none()
            && let Ok(Some(status)) = self.shell.child.try_wait()
        {
            self.exit = Some(Exit { code: sys::exit_code(status), at: now, heard: now, closed: false });
        }
    }

    /// Closes the terminal the way a closed window does.
    pub(super) fn end(&mut self, now: Instant) {
        if !self.is_running() {
            return;
        }
        let foreground = sys::foreground_group(self.terminal()).filter(|&group| group != self.group());
        if let Some(group) = foreground {
            sys::hang_up(group);
        }
        sys::hang_up(self.group());
        self.ending = Some(Ending { kill_at: now + GRACE, foreground, killed: false });
    }

    /// Kills what did not react. Returns the exit code when everything is over.
    pub(super) fn due(&mut self, now: Instant) -> Option<i32> {
        if let Some(ending) = &mut self.ending
            && !ending.killed
            && now >= ending.kill_at
        {
            ending.killed = true;
            if let Some(group) = ending.foreground {
                sys::kill(group);
            }
            if self.exit.is_none() {
                if let Some(group) = sys::foreground_group(self.pty.master.as_raw_fd()) {
                    sys::kill(group);
                }
                sys::kill(self.shell.child.id() as i32);
            }
        }
        let exit = self.exit.as_ref()?;
        let silent = exit.closed || now >= exit.heard + LAST_OUTPUT || now >= exit.at + LAST_OUTPUT_TOTAL;
        (silent && self.survivor().is_none()).then_some(exit.code)
    }

    /// A program that is still there although its shell is gone, and that will be killed.
    fn survivor(&self) -> Option<Instant> {
        let ending = self.ending.as_ref().filter(|ending| !ending.killed)?;
        ending.foreground.filter(|&group| sys::group_exists(group)).map(|_| ending.kill_at)
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        let Some(exit) = &self.exit else {
            return self.ending.as_ref().filter(|ending| !ending.killed).map(|ending| ending.kill_at);
        };
        // Whether the survivor is gone can only be found out by looking.
        let look = |kill_at: Instant| kill_at.min(Instant::now() + LAST_OUTPUT);
        self.survivor().map(look).or(Some((exit.heard + LAST_OUTPUT).min(exit.at + LAST_OUTPUT_TOTAL)))
    }
}

impl Drop for Program {
    fn drop(&mut self) {
        if self.exit.is_none() {
            // Only after an unexpected error: nobody is left to wait for a gentle end.
            if let Some(group) = sys::foreground_group(self.terminal()) {
                sys::kill(group);
            }
            sys::kill(self.group());
            let _ = self.shell.child.wait();
        }
    }
}
