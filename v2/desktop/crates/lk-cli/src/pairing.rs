//! Prompt the PC user to confirm the six-digit comparison.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt as _;
use std::time::Duration;

use lk_proto::ipc::{Command, PairStage};
use tokio::io::unix::AsyncFd;
use tokio::signal::unix::{SignalKind, signal};
use tokio::time::{Instant, sleep_until, timeout_at};

use crate::{local, strings};

const PAIRING_WINDOW: Duration = Duration::from_secs(180);
const COMPARE_WINDOW: Duration = Duration::from_secs(60);

pub(crate) async fn run() -> io::Result<()> {
    let tty = Tty::open()?;
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    let mut hangup = signal(SignalKind::hangup())?;
    local::command(Command::PairOpen {}).await?;
    let cancelled = || Err(io::Error::other(strings::PAIR_CANCELLED));
    let result = tokio::select! {
        result = compare(&tty) => result,
        _ = interrupt.recv() => cancelled(),
        _ = terminate.recv() => cancelled(),
        _ = hangup.recv() => cancelled(),
    };
    if result.is_err() {
        let _ = local::command(Command::PairClose {}).await;
    }
    result
}

async fn compare(tty: &Tty) -> io::Result<()> {
    let window = Instant::now() + PAIRING_WINDOW;
    tty.line(strings::PAIR_WAITING)?;
    let (mut state, mut events) = local::pairing_events().await?;
    // The attempt whose code is on the screen. The answer counts for that one and no other.
    let mut shown: Option<String> = None;
    let mut confirmed = false;
    let mut deadline = window;

    loop {
        if shown.is_some() && state.attempt.is_some() && shown != state.attempt {
            return Err(io::Error::other(strings::PAIR_CHANGED));
        }
        match state.stage {
            PairStage::Done => return tty.line(strings::PAIR_DONE),
            PairStage::Failed => return Err(io::Error::other(strings::PAIR_FAILED)),
            _ if !state.open => return Err(io::Error::other(strings::PAIR_TIMEOUT)),
            PairStage::Waiting if shown.is_some() => return Err(io::Error::other(strings::PAIR_FAILED)),
            PairStage::Compare if shown.is_none() => {
                let code =
                    state.code.as_deref().filter(|code| code.len() == 6 && code.bytes().all(|c| c.is_ascii_digit()));
                let (Some(code), Some(attempt)) = (code, &state.attempt) else {
                    return Err(io::Error::other(strings::DAEMON_RESPONSE));
                };
                let (first, last) = code.split_at(3);
                tty.prompt(&strings::compare(first, last))?;
                shown = Some(attempt.clone());
                deadline = window.min(Instant::now() + COMPARE_WINDOW);
            }
            _ => (),
        }

        tokio::select! {
            // A change that has already arrived counts before the answer.
            biased;
            _ = sleep_until(deadline) => return Err(io::Error::other(strings::PAIR_TIMEOUT)),
            change = events.recv() => {
                state = change.ok_or_else(|| io::Error::other(strings::DAEMON_RESPONSE))??;
            }
            answer = tty.answer(), if state.stage == PairStage::Compare && !confirmed => {
                let Some(attempt) = shown.clone() else { continue };
                if !answer? {
                    let _ = local::command(Command::PairCancel { attempt }).await;
                    return Err(io::Error::other(strings::PAIR_CANCELLED));
                }
                // The daemon refuses if this attempt is over in the meantime.
                timeout_at(deadline, local::command(Command::PairConfirm { attempt }))
                    .await
                    .map_err(|_| io::Error::other(strings::PAIR_TIMEOUT))??;
                confirmed = true;
                tty.line(strings::PAIR_CONFIRMED)?;
            }
        }
    }
}

struct Tty(AsyncFd<File>);

impl Tty {
    fn open() -> io::Result<Self> {
        crate::require_tty()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open("/dev/tty")
            .map_err(|_| io::Error::other(strings::NEED_TERMINAL))?;
        // SAFETY: the file owns its descriptor, and both live and close together inside `AsyncFd`.
        unsafe { AsyncFd::register(file) }.map(Self).map_err(io::Error::from)
    }

    fn line(&self, text: &str) -> io::Result<()> {
        let mut tty = self.0.get_ref();
        writeln!(tty, "{text}")
    }

    fn prompt(&self, text: &str) -> io::Result<()> {
        // An answer typed before the comparison cannot confirm it.
        let fd = self.0.get_ref().as_raw_fd();
        if unsafe { libc::tcflush(fd, libc::TCIFLUSH) } != 0 {
            return Err(io::Error::last_os_error());
        }
        self.line(text)
    }

    async fn answer(&self) -> io::Result<bool> {
        let mut answer = [0u8; 32];
        loop {
            let mut ready = self.0.readable().await?;
            if let Ok(read) = ready.try_io(|tty| tty.get_ref().read(&mut answer)) {
                let answer = &answer[..read?];
                // A canonical terminal returns at most one line per read. A partial line is
                // never confirmation, including an overlong line whose prefix spells "yes".
                let reply = answer.strip_suffix(b"\n").map(<[u8]>::trim_ascii);
                return Ok(
                    reply.is_some_and(|reply| reply.eq_ignore_ascii_case(b"y") || reply.eq_ignore_ascii_case(b"yes"))
                );
            }
        }
    }
}
