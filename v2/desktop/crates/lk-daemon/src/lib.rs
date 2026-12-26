//! PC listener, local socket and session supervision for Linkable 2.

mod agents;
pub mod client;
mod control;
mod files;
mod identity;
mod local;
mod network;
mod notifications;
mod opening;
mod pairing;
mod registry;
mod server;
mod shared;
mod systemd;
mod terms;
mod wire;

pub use opening::opens_safely;

use std::{
    future::Future,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use lk_proto::{DEFAULT_PORT, paths};
use tokio::{
    signal::unix::{SignalKind, signal},
    sync::watch,
    time::Instant,
};

/// Wall time is for display and wire timestamps. Deadlines always use monotonic time.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;

    fn now(&self) -> Instant {
        Instant::now()
    }
}

#[derive(Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
        u64::try_from(ms).unwrap_or(u64::MAX)
    }
}

#[derive(Clone, Debug)]
pub struct Paths {
    pub config: PathBuf,
    pub cache: PathBuf,
    pub runtime: PathBuf,
    pub downloads: PathBuf,
}

#[derive(Clone)]
pub struct Options {
    pub paths: Paths,
    pub name: String,
    pub port: u16,
    pub allow_loopback: bool,
    pub discovery: bool,
    pub clock: Arc<dyn Clock>,
}

impl Options {
    pub fn from_env() -> anyhow::Result<Self> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or_else(|| anyhow::anyhow!("HOME is not set"))?;
        let name = std::fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_else(|_| "Linkable".into());
        Ok(Self {
            paths: Paths {
                config: paths::config_dir()?,
                cache: paths::cache_dir()?,
                runtime: paths::runtime_dir()?,
                downloads: home.join("Downloads/Linkable"),
            },
            name,
            port: DEFAULT_PORT,
            allow_loopback: std::env::var_os("LINKABLE_TEST_LOOPBACK").is_some_and(|v| v == "1"),
            discovery: true,
            clock: Arc::new(SystemClock),
        })
    }
}

#[derive(Clone)]
pub(crate) struct Change(watch::Sender<u64>);

impl Change {
    pub(crate) fn new() -> Self {
        Self(watch::channel(0).0)
    }

    pub(crate) fn notify(&self) {
        self.0.send_modify(|revision| *revision = revision.wrapping_add(1));
    }

    pub(crate) fn subscribe(&self) -> watch::Receiver<u64> {
        self.0.subscribe()
    }
}

/// `Instant` stands still while the PC sleeps. `CLOCK_BOOTTIME` does not.
pub(crate) fn read_clock(clock: libc::clockid_t) -> Duration {
    let mut value = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `value` is a valid place for the result. Both clocks exist on every Linux that can run this.
    unsafe { libc::clock_gettime(clock, &mut value) };
    Duration::new(value.tv_sec.unsigned_abs(), u32::try_from(value.tv_nsec).unwrap_or_default())
}

/// Run until SIGINT or SIGTERM and release the local socket and discovery advertisements.
pub async fn run(options: Options) -> anyhow::Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    run_until(options, async {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
    .await
}

/// Run with an explicit shutdown signal for embedders and isolated tests.
pub async fn run_until(options: Options, shutdown: impl Future<Output = ()>) -> anyhow::Result<()> {
    server::run(options, shutdown).await
}
