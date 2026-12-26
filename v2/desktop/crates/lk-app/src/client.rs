//! The connection to the daemon's local socket (PROTOCOL.md 7), on its own thread.
//!
//! The window sees only two things: a `watch` channel with the newest state, and one answer per command.
//! The connection comes back by itself.

use lk_proto::frame::{Frame, FrameError, aio};
use lk_proto::ipc::{AppState, Command, FromDaemon, ToDaemon};
use serde_json::Value;
use std::collections::HashMap;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{Instant, MissedTickBehavior, interval, sleep_until, timeout};

const FIRST_DELAY: Duration = Duration::from_millis(100);
const LONGEST_DELAY: Duration = Duration::from_secs(2);
/// Connecting, the first state and every write must be done within this time.
const PATIENCE: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum Link {
    Connecting,
    Online(Arc<AppState>),
    Offline,
    /// The daemon answers, but in a form this version does not understand.
    Mismatch {
        daemon_is_newer: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Offline,
    NoAnswer,
    /// Larger than one message can be.
    TooBig,
    Refused(String),
}

pub type Answer = Result<(), Failure>;

struct Job {
    command: Command,
    answer: oneshot::Sender<Answer>,
}

#[derive(Clone)]
pub struct Client {
    jobs: mpsc::UnboundedSender<Job>,
    link: watch::Receiver<Link>,
}

impl Client {
    /// `patience` is how long a command may take; the slowest one waits for an answer from the phone.
    pub fn start(path: PathBuf, patience: Duration) -> io::Result<Self> {
        let (jobs, job_queue) = mpsc::unbounded_channel();
        let (link_sender, link) = watch::channel(Link::Connecting);
        let runtime = tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build()?;
        std::thread::Builder::new().name("daemon-client".into()).spawn(move || {
            runtime.block_on(Worker { path, patience, jobs: job_queue, link: link_sender }.run());
        })?;
        Ok(Self { jobs, link })
    }

    /// A client without a daemon: the link is set by hand and `answer` decides about every command.
    #[cfg(feature = "demo")]
    pub fn fake(link: Link, answer: impl Fn(Command) -> Answer + Send + 'static) -> (Self, watch::Sender<Link>) {
        let (sender, receiver) = watch::channel(link);
        let (jobs, mut queue) = mpsc::unbounded_channel::<Job>();
        std::thread::spawn(move || {
            while let Some(job) = queue.blocking_recv() {
                let _ = job.answer.send(answer(job.command));
            }
        });
        (Self { jobs, link: receiver }, sender)
    }

    /// Changes of the connection and of the state. Only the newest one is kept.
    pub fn watch(&self) -> watch::Receiver<Link> {
        self.link.clone()
    }

    pub fn link(&self) -> Link {
        self.link.borrow().clone()
    }

    pub async fn run(&self, command: Command) -> Answer {
        let (answer, wait) = oneshot::channel();
        self.jobs.send(Job { command, answer }).map_err(|_| Failure::Offline)?;
        wait.await.unwrap_or(Err(Failure::Offline))
    }

    /// Runs the command and then waits until `link` shows its effect.
    pub async fn run_and_refresh(&self, command: Command) -> Answer {
        let answer = self.run(command).await;
        if answer != Err(Failure::Offline) {
            let _ = self.run(Command::State {}).await;
        }
        answer
    }
}

struct Worker {
    path: PathBuf,
    patience: Duration,
    jobs: mpsc::UnboundedReceiver<Job>,
    link: watch::Sender<Link>,
}

/// Why a session ended.
enum End {
    /// Every `Client` is gone.
    Closed,
    Lost {
        was_online: bool,
    },
}

struct Waiting {
    deadline: Instant,
    answer: Option<oneshot::Sender<Answer>>,
}

impl Worker {
    async fn run(mut self) {
        let mut delay = FIRST_DELAY;
        loop {
            if let Ok(Ok(stream)) = timeout(PATIENCE, UnixStream::connect(&self.path)).await {
                match self.session(stream).await {
                    End::Closed => return,
                    End::Lost { was_online: true } => delay = FIRST_DELAY,
                    End::Lost { was_online: false } => {}
                }
            }
            self.link.send_if_modified(|link| {
                let changed = !matches!(link, Link::Offline);
                *link = Link::Offline;
                changed
            });
            let retry_at = Instant::now() + delay;
            delay = (delay * 2).min(LONGEST_DELAY);
            loop {
                tokio::select! {
                    () = sleep_until(retry_at) => break,
                    job = self.jobs.recv() => match job {
                        Some(job) => drop(job.answer.send(Err(Failure::Offline))),
                        None => return,
                    }
                }
            }
        }
    }

    async fn session(&mut self, stream: UnixStream) -> End {
        let (mut reader, mut writer) = stream.into_split();
        let (frame_sender, mut frames) = mpsc::channel(4);
        // Reading a frame must not be interrupted half-way, so it has a task of its own.
        let reading = tokio::spawn(async move {
            while let Ok(frame) = aio::read(&mut reader).await {
                if frame_sender.send(frame).await.is_err() {
                    break;
                }
            }
        });
        let mut waiting: HashMap<u64, Waiting> = HashMap::new();
        let end = self.talk(&mut writer, &mut frames, &mut waiting).await;
        reading.abort();
        for (_, waiting) in waiting {
            finish(waiting, Err(Failure::Offline));
        }
        end
    }

    async fn talk(
        &mut self,
        writer: &mut OwnedWriteHalf,
        frames: &mut mpsc::Receiver<Frame>,
        waiting: &mut HashMap<u64, Waiting>,
    ) -> End {
        let mut online = false;
        let mut next_id = 0;
        let first_state = Instant::now() + PATIENCE;
        let mut check = interval(Duration::from_millis(250).min(self.patience));
        check.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // The contract does not say that `subscribe` answers with a state, so it is asked for as well.
        for command in [Command::Subscribe {}, Command::State {}] {
            if self.send(writer, waiting, &mut next_id, command, None).await.is_err() {
                return End::Lost { was_online: online };
            }
        }
        loop {
            tokio::select! {
                frame = frames.recv() => {
                    let Some(frame) = frame else { return End::Lost { was_online: online } };
                    match self.receive(&frame, waiting) {
                        Ok(true) => online = true,
                        Ok(false) => {}
                        Err(_) => return End::Lost { was_online: online },
                    }
                }
                job = self.jobs.recv() => {
                    let Some(Job { command, answer }) = job else { return End::Closed };
                    // Before the first state the window still shows what an earlier daemon said. Its keys and ids
                    // may mean something else to this one.
                    if !online {
                        drop(answer.send(Err(Failure::Offline)));
                        continue;
                    }
                    if self.send(writer, waiting, &mut next_id, command, Some(answer)).await.is_err() {
                        return End::Lost { was_online: online };
                    }
                }
                () = sleep_until(first_state), if !online => return End::Lost { was_online: false },
                _ = check.tick(), if !waiting.is_empty() => {
                    let now = Instant::now();
                    for (_, late) in waiting.extract_if(|_, entry| entry.deadline <= now) {
                        finish(late, Err(Failure::NoAnswer));
                    }
                }
            }
        }
    }

    async fn send(
        &self,
        writer: &mut OwnedWriteHalf,
        waiting: &mut HashMap<u64, Waiting>,
        next_id: &mut u64,
        command: Command,
        answer: Option<oneshot::Sender<Answer>>,
    ) -> Result<(), FrameError> {
        *next_id += 1;
        let entry = Waiting { deadline: Instant::now() + self.patience, answer };
        // Only a message that is too long fails here; the connection itself is fine.
        let Ok(bytes) = Frame::json(&ToDaemon::Req { id: *next_id, command }).and_then(|frame| frame.encode()) else {
            finish(entry, Err(Failure::TooBig));
            return Ok(());
        };
        waiting.insert(*next_id, entry);
        let write = async {
            use tokio::io::AsyncWriteExt;
            writer.write_all(&bytes).await
        };
        timeout(PATIENCE, write).await.map_err(io::Error::from)??;
        Ok(())
    }

    /// `true` when the frame held a state.
    fn receive(&self, frame: &Frame, waiting: &mut HashMap<u64, Waiting>) -> Result<bool, FrameError> {
        match frame.parse::<FromDaemon>()? {
            FromDaemon::Event { name, data } => Ok(name == "state" && self.publish(data)),
            FromDaemon::Res { id, ok, data, error } => {
                let entry = waiting.remove(&id);
                // The state goes out before the answer: whoever waits for the answer finds the new state.
                let is_state = data.as_ref().is_some_and(|data| data.get("phones").is_some());
                let published = is_state && data.is_some_and(|data| self.publish(data));
                if let Some(entry) = entry {
                    finish(entry, if ok { Ok(()) } else { Err(Failure::Refused(error.unwrap_or_default())) });
                }
                Ok(published)
            }
        }
    }

    fn publish(&self, data: Value) -> bool {
        let daemon_is_newer = data.get("version").and_then(Value::as_str).is_some_and(is_newer);
        let link = serde_json::from_value::<AppState>(data)
            .map_or(Link::Mismatch { daemon_is_newer }, |state| Link::Online(Arc::new(state)));
        self.link.send_if_modified(|current| {
            let same = match (&*current, &link) {
                (Link::Online(old), Link::Online(new)) => old == new,
                (Link::Mismatch { .. }, Link::Mismatch { .. }) => true,
                _ => false,
            };
            if !same {
                *current = link;
            }
            !same
        });
        true
    }
}

/// Whether a version like `2.1.0` is newer than this program.
fn is_newer(version: &str) -> bool {
    let numbers = |text: &str| text.split('.').map(|part| part.parse().unwrap_or(0)).collect::<Vec<u32>>();
    numbers(version) > numbers(lk_proto::APP_VERSION)
}

fn finish(entry: Waiting, answer: Answer) {
    if let Some(sender) = entry.answer {
        // Nobody waits any more when the window that asked is closed.
        let _ = sender.send(answer);
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
