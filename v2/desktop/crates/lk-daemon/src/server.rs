//! Starts everything, listens for phones, and takes each connection from TCP to its role.

use std::{
    collections::HashMap,
    future::Future,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};

use anyhow::Context;
use lk_proto::{
    ALPN, APP_VERSION, PROTOCOL_VERSION,
    frame::aio,
    ipc::Perm,
    msg::{ErrorCode, Hello, Role, Welcome},
    pair,
    text::device_name,
};
use serde::Deserialize;
use tokio::{
    io::AsyncWriteExt,
    net::{TcpListener, TcpStream},
    sync::watch,
    task::JoinSet,
    time::{Instant, MissedTickBehavior, interval, sleep, sleep_until, timeout},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

use crate::{
    Options, control,
    identity::{self, Identity},
    local::Socket,
    network::{self, AddressWatch, Discovery, Interfaces},
    shared::Shared,
    systemd, wire,
};

const HANDSHAKE: Duration = Duration::from_secs(5);
const MAX_PENDING: usize = 16;
const MAX_PENDING_IP: usize = 4;
/// All sockets together, also those that are only being closed. It leaves room below the usual limit of 1024 files.
const MAX_OPEN: usize = 400;
/// After waking up, the network may look the same as before. This is how long until the PC announces itself anyway.
const SUSPEND_CHECK: Duration = Duration::from_secs(15);
/// Addresses arrive one after the other when a network comes up.
const SETTLE: Duration = Duration::from_millis(300);

pub(crate) async fn run(options: Options, shutdown: impl Future<Output = ()>) -> anyhow::Result<()> {
    // The lock in the runtime directory comes first: two daemons must not both create an identity.
    let local = Socket::bind(&options.paths.runtime).await?;
    let config = options.paths.config.clone();
    let identity = tokio::task::spawn_blocking(move || Identity::load(&config)).await??;
    let listener = network::bind(options.port).await.context("Listen for phones")?;
    let addresses = Interfaces::read().unwrap_or_default().addresses();
    let shared = Arc::new(Shared::new(&options, listener.local_addr()?.port(), addresses)?);
    shared.notifications.load_icons().await;
    let mut jobs = JoinSet::new();

    let local_shared = shared.clone();
    jobs.spawn(async move { local.serve(local_shared).await });
    let terms = shared.terms.clone();
    jobs.spawn(async move {
        terms.run().await;
        anyhow::bail!("The terminal observer stopped")
    });
    let gate = shared.pairing.clone();
    jobs.spawn(async move {
        gate.run().await;
        Ok(())
    });
    let notices = shared.clone();
    jobs.spawn(async move {
        let replies = notices.clone();
        let reply = move |key: String, text: String| {
            let shared = replies.clone();
            tokio::spawn(async move {
                if let Err(error) = shared.reply(&key, text).await {
                    shared.notifications.reply_failed(&error.to_string());
                }
            });
        };
        notices.notifications.run(reply).await;
        anyhow::bail!("The notification worker stopped")
    });
    let files = shared.clone();
    jobs.spawn(async move {
        loop {
            if files.files.reap().await.is_err() {
                tracing::warn!("Could not clean up old partial files");
            }
            sleep(Duration::from_secs(3600)).await;
        }
    });
    let saving = shared.registry.clone();
    let (stop, stopped) = watch::channel(false);
    let mut listening = tokio::spawn(listen(listener, options, identity, shared, stopped));
    systemd::notify("READY=1");

    let result = tokio::select! {
        _ = shutdown => Ok(()),
        Some(job) = jobs.join_next() => job.unwrap_or_else(|error| Err(error.into())),
        result = &mut listening => return result?,
    };
    systemd::notify("STOPPING=1");
    // The listener says goodbye on the network. Everything else can simply end.
    let _ = stop.send(true);
    if timeout(Duration::from_secs(2), &mut listening).await.is_err() {
        listening.abort();
    }
    jobs.shutdown().await;
    if saving.is_unsaved() {
        // The last chance to keep a removed phone from being trusted at the next start.
        let _ = timeout(Duration::from_secs(2), tokio::task::spawn_blocking(move || saving.save_again())).await;
    }
    result
}

async fn listen(
    mut listener: TcpListener,
    options: Options,
    identity: Identity,
    shared: Arc<Shared>,
    mut stopped: watch::Receiver<bool>,
) -> anyhow::Result<()> {
    let door = Arc::new(Door {
        tls: TlsAcceptor::from(identity.server.clone()),
        spki: identity.spki,
        allow_loopback: options.allow_loopback,
        shared: shared.clone(),
    });
    let pending = Arc::new(Mutex::new(Pending::default()));
    let mut connections = JoinSet::new();
    let mut announcer = Announcer::new(&options, &identity, shared.clone());
    // Without it, the regular check still finds changes, only later.
    let mut watch = AddressWatch::new().inspect_err(|_| tracing::warn!("Cannot watch the network for changes")).ok();
    let mut settled: Option<Instant> = None;
    let mut revision = shared.changed.subscribe();
    let mut check = interval(SUSPEND_CHECK);
    check.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut clock = Awake::now();
    let mut port = listener.local_addr()?.port();
    loop {
        tokio::select! {
            _ = stopped.changed() => break,
            accepted = listener.accept() => match accepted {
                Ok((socket, address)) => {
                    // Before anything else, so that strangers cannot use up the places for new connections.
                    let ip = address.ip().to_canonical();
                    if !(if ip.is_loopback() { door.allow_loopback } else { network::is_on_link(ip) }) {
                        continue;
                    }
                    if connections.len() >= MAX_OPEN {
                        continue;
                    }
                    let Some(slot) = PendingSlot::enter(pending.clone(), ip) else { continue };
                    let door = door.clone();
                    connections.spawn(async move {
                        let _ = door.handle(socket, address, slot).await;
                    });
                }
                Err(error) => match error.raw_os_error() {
                    // This one connection is gone, or the network under it.
                    Some(
                        libc::EINTR | libc::ECONNABORTED | libc::EPROTO | libc::ENETDOWN | libc::ENETUNREACH
                        | libc::EHOSTDOWN | libc::EHOSTUNREACH | libc::ENONET | libc::ENOPROTOOPT | libc::EOPNOTSUPP,
                    ) => {}
                    // Waiting is all that helps; a new listener would need a descriptor too.
                    Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS | libc::ENOMEM) => {
                        tracing::warn!("Too many open connections or files");
                        sleep(Duration::from_millis(500)).await;
                    }
                    _ => {
                        tracing::warn!("The listener failed: {error}");
                        drop(listener);
                        listener = rebind(port, options.port).await;
                        port = listener.local_addr()?.port();
                        announcer.update(port, true);
                    }
                }
            },
            Some(_) = connections.join_next(), if !connections.is_empty() => {}
            Ok(()) = revision.changed() => announcer.update(port, false),
            changed = async { watch.as_ref()?.changed().await.ok() }, if watch.is_some() => {
                settled = Some(Instant::now() + SETTLE);
                if changed.is_none() {
                    watch = None;
                }
            }
            _ = async { sleep_until(settled?).await; Some(()) }, if settled.is_some() => {
                settled = None;
                announcer.look_around();
                announcer.update(port, false);
            }
            _ = check.tick() => {
                let slept = clock.slept();
                announcer.look_around();
                announcer.update(port, slept);
                if shared.registry.is_unsaved() {
                    let registry = shared.registry.clone();
                    tokio::task::spawn_blocking(move || registry.save_again());
                }
            }
        }
    }
    connections.shutdown().await;
    announcer.close().await;
    Ok(())
}

/// Keeps the announcement on the LAN and the addresses in the app state up to date.
struct Announcer {
    discovery: Option<Discovery>,
    interfaces: Interfaces,
    shared: Arc<Shared>,
    warned: bool,
}

impl Announcer {
    fn new(options: &Options, identity: &Identity, shared: Arc<Shared>) -> Self {
        let discovery = options.discovery.then(|| Discovery::new(&shared.name, identity.spki));
        Self { discovery, interfaces: Interfaces::default(), shared, warned: false }
    }

    fn look_around(&mut self) {
        self.interfaces = Interfaces::read().unwrap_or_default();
    }

    fn update(&mut self, port: u16, again: bool) {
        self.shared.address_change(port, self.interfaces.addresses());
        let Some(discovery) = &mut self.discovery else { return };
        let open = self.shared.pairing.snapshot().open;
        let failed = discovery.update(&self.interfaces, port, open, again).is_err();
        if failed && !self.warned {
            tracing::warn!("Could not announce this PC on the LAN");
        }
        self.warned = failed;
    }

    async fn close(self) {
        if let Some(discovery) = self.discovery {
            discovery.close().await;
        }
    }
}

/// The two clocks drift apart only while the PC sleeps.
struct Awake {
    monotonic: Duration,
    boottime: Duration,
}

impl Awake {
    fn now() -> Self {
        Self { monotonic: crate::read_clock(libc::CLOCK_MONOTONIC), boottime: crate::read_clock(libc::CLOCK_BOOTTIME) }
    }

    /// Whether the PC has slept since the last call.
    fn slept(&mut self) -> bool {
        let last = std::mem::replace(self, Self::now());
        let boottime = self.boottime.saturating_sub(last.boottime);
        boottime.saturating_sub(self.monotonic.saturating_sub(last.monotonic)) > Duration::from_secs(2)
    }
}

/// Listen again, on the same port if possible, because paired phones remember it.
async fn rebind(port: u16, configured: u16) -> TcpListener {
    loop {
        sleep(Duration::from_secs(1)).await;
        for port in [port, configured] {
            if let Ok(listener) = network::bind(port).await {
                return listener;
            }
        }
    }
}

/// What a connection has to pass on its way in.
struct Door {
    tls: TlsAcceptor,
    spki: [u8; 32],
    allow_loopback: bool,
    shared: Arc<Shared>,
}

impl Door {
    async fn handle(&self, socket: TcpStream, address: SocketAddr, pending: PendingSlot) -> anyhow::Result<()> {
        network::configure(&socket)?;
        let mut socket = timeout(HANDSHAKE, self.tls.accept(socket)).await??;
        // rustls refuses a wrong protocol name, but accepts a client that offers none.
        if socket.get_ref().1.alpn_protocol() != Some(ALPN) {
            return Ok(());
        }
        // A connection that is turned away keeps its place until it is closed.
        let mut pending = Some(pending);
        let result = self.session(&mut socket, address, &mut pending).await;
        if let Err(error) = &result {
            wire::report(&mut socket, error).await;
        }
        let _ = timeout(Duration::from_millis(300), socket.shutdown()).await;
        result
    }

    async fn session(
        &self,
        socket: &mut TlsStream<TcpStream>,
        address: SocketAddr,
        pending: &mut Option<PendingSlot>,
    ) -> anyhow::Result<()> {
        let shared = &self.shared;
        let certificate = socket.get_ref().1.peer_certificates().and_then(|chain| chain.first());
        let phone = identity::certificate_spki(certificate.context("The phone sent no certificate")?)?;
        let hello = timeout(HANDSHAKE, aio::read(socket)).await?.map_err(wire::frame_error)?;
        // The version comes first: a newer phone may say things in its hello that make no sense here.
        let Version { v } = hello.parse().map_err(wire::frame_error)?;
        if v != PROTOCOL_VERSION {
            return Err(wire::error(ErrorCode::Version));
        }
        let Hello::Hello { role, name, .. } = hello.parse().map_err(wire::frame_error)?;
        let welcome = Welcome::Welcome { v: PROTOCOL_VERSION, name: shared.name.clone(), app: APP_VERSION.into() };
        if role == Role::Pair {
            let lease = shared.pairing.admit(phone, device_name(&name))?;
            pending.take();
            wire::json(socket, &welcome).await?;
            return lease.serve(socket, self.spki, shared.clone()).await;
        }

        let session = shared.registry.register(pair::hex(&phone), role, address.ip().to_canonical())?;
        pending.take();
        let mut closing = session.close.clone();
        tokio::select! {
            biased;
            _ = control::closed(&mut closing) => return Ok(()),
            result = wire::json(socket, &welcome) => result?,
        }
        match role {
            // It watches for its end itself, because it says goodbye when the phone gets unpaired.
            Role::Control => control::serve(socket, shared, session).await,
            Role::Term => {
                network::watch_peer(socket.get_ref().0)?;
                network::low_latency(socket.get_ref().0)?;
                let fence =
                    |effect: &mut dyn FnMut()| matches!(session.with_permission(Perm::Terminals, effect), Ok(Some(())));
                tokio::select! {
                    biased;
                    _ = control::closed(&mut closing) => Ok(()),
                    result = shared.terms.serve(socket, &fence) => result,
                }
            }
            Role::File => {
                network::watch_peer(socket.get_ref().0)?;
                let grant = session.grant(Perm::Files)?;
                tokio::select! {
                    biased;
                    _ = control::closed(&mut closing) => Ok(()),
                    result = shared.files.serve(socket, &grant) => result,
                }
            }
            Role::Pair => Err(wire::bad_request()),
        }
    }
}

#[derive(Deserialize)]
struct Version {
    v: u32,
}

/// Connections that have not said yet who they are. Strangers can only ever take up these few places.
#[derive(Default)]
struct Pending {
    total: usize,
    by_ip: HashMap<IpAddr, usize>,
}

struct PendingSlot {
    pending: Arc<Mutex<Pending>>,
    address: IpAddr,
}

impl PendingSlot {
    fn enter(pending: Arc<Mutex<Pending>>, address: IpAddr) -> Option<Self> {
        let mut counts = pending.lock().unwrap_or_else(PoisonError::into_inner);
        if counts.total >= MAX_PENDING || counts.by_ip.get(&address).is_some_and(|n| *n >= MAX_PENDING_IP) {
            return None;
        }
        counts.total += 1;
        *counts.by_ip.entry(address).or_default() += 1;
        drop(counts);
        Some(Self { pending, address })
    }
}

impl Drop for PendingSlot {
    fn drop(&mut self) {
        let mut counts = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        counts.total -= 1;
        if let Some(count) = counts.by_ip.get_mut(&self.address) {
            *count -= 1;
            if *count == 0 {
                counts.by_ip.remove(&self.address);
            }
        }
    }
}
