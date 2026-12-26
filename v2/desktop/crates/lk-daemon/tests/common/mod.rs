//! A daemon of its own for each test: temporary folders, a free port, loopback only, no discovery.
#![allow(dead_code)]

use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use lk_daemon::{Clock, Options, Paths, SystemClock, client::Client, run_until};
use lk_proto::{
    ipc::{Command, PairStage},
    msg::{Control, ErrorCode, Role},
};
use lk_testphone::{PeerError, Phone, Session};
use tempfile::TempDir;
use tokio::{
    sync::oneshot,
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

#[derive(Default)]
pub struct TestClock(pub AtomicU64);

impl Clock for TestClock {
    fn now_ms(&self) -> u64 {
        // Real time and more, because the files these tests make carry the real time.
        SystemClock.now_ms() + self.0.load(Ordering::Relaxed)
    }

    fn now(&self) -> Instant {
        Instant::now() + Duration::from_millis(self.0.load(Ordering::Relaxed))
    }
}

pub struct Daemon {
    _directory: TempDir,
    pub options: Options,
    pub clock: Arc<TestClock>,
    stop: Option<oneshot::Sender<()>>,
    task: JoinHandle<Result<()>>,
    pub addr: SocketAddr,
    pub ipc: Client,
}

impl Daemon {
    pub async fn start(allow_loopback: bool) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let clock = Arc::new(TestClock::default());
        let config = Options {
            paths: Paths {
                config: directory.path().join("config"),
                cache: directory.path().join("cache"),
                runtime: directory.path().join("run"),
                downloads: directory.path().join("Downloads/Linkable"),
            },
            name: "LK test PC".into(),
            port: 0,
            allow_loopback,
            discovery: false,
            clock: clock.clone(),
        };
        let (stop, task, addr, ipc) = spawn(config.clone()).await?;
        Ok(Self { _directory: directory, options: config, clock, stop: Some(stop), task, addr, ipc })
    }

    pub async fn stop(&mut self) -> Result<()> {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
            timeout(Duration::from_secs(3), &mut self.task).await???;
        }
        Ok(())
    }

    pub async fn restart(&mut self) -> Result<()> {
        self.stop().await?;
        let (stop, task, addr, ipc) = spawn(self.options.clone()).await?;
        (self.stop, self.task, self.addr, self.ipc) = (Some(stop), task, addr, ipc);
        Ok(())
    }

    pub async fn stage(&mut self, stage: PairStage) -> Result<lk_proto::ipc::Pairing> {
        timeout(Duration::from_secs(2), async {
            loop {
                let pairing = self.ipc.state().await?.pairing;
                if pairing.stage == stage {
                    return Ok::<_, anyhow::Error>(pairing);
                }
                sleep(Duration::from_millis(5)).await;
            }
        })
        .await?
    }

    /// The attempt on the screen.
    pub async fn attempt(&mut self) -> Result<String> {
        self.stage(PairStage::Compare).await?.attempt.context("The attempt has no id")
    }

    pub async fn pair(&mut self, phone: &mut Phone) -> Result<()> {
        self.ipc.request(Command::PairOpen {}).await?;
        let pending = phone.begin_pair(self.addr).await?;
        let state = self.stage(PairStage::Compare).await?;
        ensure!(state.code.as_deref() == Some(pending.code()), "Pairing codes differ");
        let attempt = state.attempt.context("The attempt has no id")?;
        self.ipc.request(Command::PairConfirm { attempt }).await?;
        pending.confirm(phone).await?;
        Ok(())
    }
}

/// The first control connection of a phone, past the messages it starts with.
pub async fn control(daemon: &Daemon, phone: &Phone) -> Result<Session> {
    let mut session = phone.connect(daemon.addr, Role::Control).await?;
    initial(&mut session).await?;
    Ok(session)
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub async fn spawn(options: Options) -> Result<(oneshot::Sender<()>, JoinHandle<Result<()>>, SocketAddr, Client)> {
    let socket = options.paths.runtime.join("daemon.sock");
    let (stop, stopped) = oneshot::channel();
    let task = tokio::spawn(run_until(options, async {
        let _ = stopped.await;
    }));
    let mut ipc = timeout(Duration::from_secs(3), async {
        loop {
            if let Ok(client) = Client::connect(&socket).await {
                return Ok::<_, anyhow::Error>(client);
            }
            ensure!(!task.is_finished(), "Daemon stopped before opening the local socket");
            sleep(Duration::from_millis(5)).await;
        }
    })
    .await??;
    let addr = (Ipv4Addr::LOCALHOST, ipc.state().await?.port).into();
    Ok((stop, task, addr, ipc))
}

pub async fn next_control(session: &mut Session) -> Result<Control> {
    timeout(Duration::from_secs(2), session.recv_json()).await?
}

pub async fn initial(session: &mut Session) -> Result<()> {
    ensure!(matches!(next_control(session).await?, Control::Perms(_)));
    ensure!(matches!(next_control(session).await?, Control::IconsHave { .. }));
    ensure!(matches!(next_control(session).await?, Control::Terms { .. }));
    Ok(())
}

pub async fn rejected(mut session: Session, role: Role, expected: ErrorCode) -> Result<()> {
    let result = session.hello(role, "Unknown").await;
    let err = result.err().context("Expected rejection")?;
    ensure!(err.downcast_ref::<PeerError>().is_some_and(|code| code.0 == expected));
    Ok(())
}
