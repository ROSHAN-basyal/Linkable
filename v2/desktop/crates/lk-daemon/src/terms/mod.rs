//! The shared terminals: which exist, what they want to tell the user, and the bridge to the phones.
//!
//! Every terminal is a host process of its own with a socket in the `terms` directory. The daemon keeps one observer
//! connection to each, separate from the connections of the phones that look at it.

mod bridge;

use crate::{Change, Clock, registry::Grant};
use anyhow::{Context, Result, bail};
use lk_proto::{
    Frame,
    frame::aio,
    kind,
    msg::{Control, FromHost, TermInfo, ToHost, ViewerKind},
    paths::is_term_id,
};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::Duration,
};
use tokio::{
    net::UnixStream,
    sync::{Notify, mpsc},
    task::JoinSet,
    time::{self, Instant},
};

const HOST_TIMEOUT: Duration = Duration::from_secs(5);
/// New hosts announce themselves. This only finds one whose announcement got lost.
const RESCAN: Duration = Duration::from_secs(30);
const ALERT_TTL: Duration = Duration::from_secs(10 * 60);
const MAX_TERMS: usize = 256;

/// Runs an effect on a terminal and returns true, or returns false without running it when the right to it is gone.
pub(crate) type Fence<'a> = &'a (dyn Fn(&mut dyn FnMut()) -> bool + Send + Sync);

#[derive(Clone)]
pub(crate) struct Terms {
    inner: Arc<Inner>,
}

struct Inner {
    dir: PathBuf,
    changed: Change,
    clock: Arc<dyn Clock>,
    state: Mutex<State>,
    /// Terminals that announced themselves since the last scan.
    added: Mutex<Vec<String>>,
    scan: Notify,
    ends: mpsc::Sender<(String, Grant)>,
    end_receiver: Mutex<Option<mpsc::Receiver<(String, Grant)>>>,
}

#[derive(Default)]
struct State {
    terms: BTreeMap<String, Host>,
    /// Terminals whose alert is still on a phone's screen, as far as we know. It outlives the connection, so that
    /// an alert that is settled while the phone is away can be withdrawn when it comes back.
    showing: HashMap<String, HashSet<String>>,
}

#[derive(Default)]
struct Host {
    info: Option<TermInfo>,
    alert: Option<Alert>,
}

struct Alert {
    id: String,
    message: Control,
    expires: Instant,
    acknowledged: HashSet<String>,
}

impl Terms {
    pub(crate) fn new(dir: PathBuf, changed: Change, clock: Arc<dyn Clock>) -> Self {
        let (ends, end_receiver) = mpsc::channel(16);
        Self {
            inner: Arc::new(Inner {
                dir,
                changed,
                clock,
                state: Mutex::default(),
                added: Mutex::default(),
                scan: Notify::new(),
                ends,
                end_receiver: Mutex::new(Some(end_receiver)),
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn added(&self) -> MutexGuard<'_, Vec<String>> {
        self.inner.added.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A new host says that it is ready.
    pub(crate) fn add(&self, id: &str) -> Result<()> {
        check_socket(&self.socket(id)?).context("That terminal is not available.")?;
        let mut added = self.added();
        if added.len() < MAX_TERMS {
            added.push(id.to_owned());
        }
        drop(added);
        self.inner.scan.notify_one();
        Ok(())
    }

    /// All terminals, oldest first, so that the tabs on the phone keep their places.
    pub(crate) fn snapshot(&self) -> Vec<TermInfo> {
        let mut list: Vec<_> = self.state().terms.values().filter_map(|host| host.info.clone()).collect();
        list.sort_by(|a, b| a.created.cmp(&b.created).then_with(|| a.id.cmp(&b.id)));
        list
    }

    /// The alert messages this phone needs now. `sent` holds what its present connection has sent already.
    pub(crate) fn alert_messages(&self, phone: &str, sent: &mut HashMap<String, String>) -> Vec<Control> {
        let now = self.inner.clock.now();
        let mut state = self.state();
        let State { terms, showing } = &mut *state;
        let mut messages = Vec::new();
        let mut on_screen = showing.remove(phone).unwrap_or_default();
        on_screen.retain(|term| {
            let open = terms.get(term).is_some_and(|host| host.alert.is_some());
            if !open {
                messages.push(Control::TermAlertClear { term: term.clone() });
                sent.remove(term);
            }
            open
        });
        for (term, host) in terms.iter() {
            let Some(alert) = &host.alert else { continue };
            if alert.expires > now && !alert.acknowledged.contains(phone) && sent.get(term) != Some(&alert.id) {
                messages.push(alert.message.clone());
                sent.insert(term.clone(), alert.id.clone());
                on_screen.insert(term.clone());
            }
        }
        if !on_screen.is_empty() {
            showing.insert(phone.to_owned(), on_screen);
        }
        messages
    }

    pub(crate) fn ack(&self, phone: &str, id: &str) {
        let mut state = self.state();
        let alert = state.terms.values_mut().filter_map(|host| host.alert.as_mut()).find(|alert| alert.id == id);
        if let Some(alert) = alert {
            alert.acknowledged.insert(phone.to_owned());
        }
    }

    pub(crate) fn forget_phone(&self, phone: &str) {
        let mut state = self.state();
        state.showing.remove(phone);
        for alert in state.terms.values_mut().filter_map(|host| host.alert.as_mut()) {
            alert.acknowledged.remove(phone);
        }
    }

    pub(crate) async fn run(&self) {
        let Some(mut ends) = self.inner.end_receiver.lock().unwrap_or_else(PoisonError::into_inner).take() else {
            return;
        };
        let mut observers = JoinSet::new();
        let mut ending = JoinSet::new();
        let mut active = HashSet::new();
        // A socket without a host behind it is tried again ever more rarely.
        let mut failed: HashMap<String, (u32, Instant)> = HashMap::new();
        let mut next_scan = Instant::now();
        loop {
            tokio::select! {
                _ = time::sleep_until(next_scan) => {}
                _ = self.inner.scan.notified() => {
                    for id in self.added().drain(..) {
                        failed.remove(&id);
                    }
                }
                Some((id, grant)) = ends.recv(), if ending.len() < 8 => {
                    let this = self.clone();
                    ending.spawn(async move {
                        if this.end_if(&id, true, &|effect| grant.run(effect).is_some()).await.is_err() {
                            tracing::warn!("A shared terminal did not end when asked to");
                        }
                    });
                    continue;
                }
                Some(_) = ending.join_next(), if !ending.is_empty() => continue,
                Some(done) = observers.join_next(), if !observers.is_empty() => {
                    // Observers never panic, so there is always an id to go with the result.
                    let Ok((id, seen)) = done else { continue };
                    active.remove(&id);
                    if self.state().terms.remove(&id).is_some() {
                        self.inner.changed.notify();
                    }
                    let tries = if seen { 0 } else { failed.get(&id).map_or(0, |(tries, _)| tries.saturating_add(1)) };
                    let retry = Instant::now() + Duration::from_secs(1 << tries.min(5));
                    failed.insert(id, (tries, retry));
                    next_scan = next_scan.min(retry);
                    continue;
                }
            }

            let now = Instant::now();
            next_scan = now + RESCAN;
            let present = self.sockets().await;
            failed.retain(|id, _| present.contains(id));
            for id in present {
                if active.contains(&id) || active.len() >= MAX_TERMS {
                    continue;
                }
                if let Some((_, retry)) = failed.get(&id)
                    && *retry > now
                {
                    next_scan = next_scan.min(*retry);
                    continue;
                }
                active.insert(id.clone());
                let this = self.clone();
                observers.spawn(async move {
                    let mut seen = false;
                    let _ = this.observe(&id, &mut seen).await;
                    (id, seen)
                });
            }
        }
    }

    async fn sockets(&self) -> Vec<String> {
        let mut found = Vec::new();
        let Ok(mut dir) = tokio::fs::read_dir(&self.inner.dir).await else { return found };
        while let Ok(Some(entry)) = dir.next_entry().await {
            let name = entry.file_name();
            if let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".sock")).filter(|id| is_term_id(id)) {
                found.push(id.to_owned());
            }
        }
        found
    }

    fn socket(&self, id: &str) -> Result<PathBuf> {
        if !is_term_id(id) {
            bail!("That is not the id of a terminal.");
        }
        Ok(self.inner.dir.join(format!("{id}.sock")))
    }

    async fn connect(&self, id: &str) -> Result<UnixStream> {
        let path = self.socket(id)?;
        check_socket(&path)?;
        let stream = time::timeout(HOST_TIMEOUT, UnixStream::connect(path)).await??;
        if stream.peer_cred()?.uid() != nix::unistd::geteuid().as_raw() {
            bail!("The terminal belongs to another user.");
        }
        Ok(stream)
    }

    pub(crate) async fn is_shared(&self, id: &str) -> Result<bool> {
        let mut stream = self.connect(id).await?;
        time::timeout(HOST_TIMEOUT, async {
            attach_observer(&mut stream).await?;
            let frame = aio::read(&mut stream).await?;
            match frame.parse::<FromHost>()? {
                FromHost::Meta { info, private, .. } if info.id == id => Ok(!private),
                _ => bail!("The terminal did not report its sharing state."),
            }
        })
        .await?
    }

    /// Ending takes up to three seconds, so it happens elsewhere. Asking to end what is gone is not an error.
    pub(crate) fn request_end(&self, id: String, grant: Grant) {
        if is_term_id(&id) {
            let _ = self.inner.ends.try_send((id, grant));
        }
    }

    pub(crate) async fn end(&self, id: &str) -> Result<()> {
        self.end_if(id, false, &|effect| {
            effect();
            true
        })
        .await
    }

    async fn end_if(&self, id: &str, shared_only: bool, fence: Fence<'_>) -> Result<()> {
        let mut stream = self.connect(id).await.context("That terminal is not available.")?;
        let ended = async {
            attach_observer(&mut stream).await?;
            if !bridge::write_fenced(&stream, &Frame::json(&ToHost::End { shared_only })?, fence).await? {
                return Ok(());
            }
            loop {
                let frame = match aio::read(&mut stream).await {
                    // The host went away without a last word. The terminal is gone all the same.
                    Err(lk_proto::FrameError::Io(_)) => return Ok(()),
                    frame => frame?,
                };
                if frame.kind == kind::JSON && matches!(frame.parse::<FromHost>()?, FromHost::Exit { .. }) {
                    return Ok(());
                }
            }
        };
        time::timeout(HOST_TIMEOUT, ended).await.context("The terminal did not end.")?
    }

    /// Follow one host until it goes away. `seen` tells whether it ever answered properly.
    async fn observe(&self, id: &str, seen: &mut bool) -> Result<()> {
        let mut stream = self.connect(id).await?;
        let deadline = Instant::now() + HOST_TIMEOUT;
        attach_observer(&mut stream).await?;
        loop {
            let frame = if *seen {
                aio::read(&mut stream).await?
            } else {
                time::timeout_at(deadline, aio::read(&mut stream)).await??
            };
            // An observer is not sent screen contents. Should a newer host do it, that is no reason to lose it.
            if frame.kind != kind::JSON {
                continue;
            }
            match frame.parse::<FromHost>()? {
                FromHost::Meta { mut info, private, .. } if info.id == id => {
                    clean_text(&mut info.title, 192);
                    clean_text(&mut info.cwd, 512);
                    clean_text(&mut info.program, 96);
                    *seen = true;
                    let mut state = self.state();
                    let host = state.terms.entry(id.into()).or_default();
                    let info = (!private).then_some(info);
                    if host.info != info {
                        if private {
                            host.alert = None;
                        }
                        host.info = info;
                        self.inner.changed.notify();
                    }
                }
                FromHost::Alert { kind, mut title, mut body, time } => {
                    clean_text(&mut title, 192);
                    clean_text(&mut body, 512);
                    // The host repeats its open alert after a restart of the daemon. The same id lets the phone see
                    // that it knows this one.
                    let alert = format!("{id}-{time:x}");
                    let age = Duration::from_millis(self.inner.clock.now_ms().saturating_sub(time));
                    let mut state = self.state();
                    let Some(host) = state.terms.get_mut(id).filter(|host| host.info.is_some()) else { continue };
                    host.alert = Some(Alert {
                        id: alert.clone(),
                        message: Control::TermAlert { id: alert, term: id.into(), kind, title, body, time },
                        expires: self.inner.clock.now() + ALERT_TTL.saturating_sub(age),
                        acknowledged: HashSet::new(),
                    });
                    self.inner.changed.notify();
                }
                FromHost::AlertClear => {
                    if self.state().terms.get_mut(id).and_then(|host| host.alert.take()).is_some() {
                        self.inner.changed.notify();
                    }
                }
                FromHost::Exit { .. } | FromHost::Error { .. } => return Ok(()),
                _ => {}
            }
        }
    }
}

/// Titles come from programs, possibly on another machine. They end up in lists and notifications.
fn clean_text(text: &mut String, max: usize) {
    text.retain(|c| !c.is_control());
    text.truncate(text.floor_char_boundary(max));
}

fn check_socket(path: &Path) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    if !metadata.file_type().is_socket() || metadata.uid() != nix::unistd::geteuid().as_raw() {
        bail!("Not a socket of this user");
    }
    Ok(())
}

async fn attach_observer(stream: &mut UnixStream) -> Result<()> {
    let frame = Frame::json(&ToHost::Attach { viewer: ViewerKind::Observer, cols: 80, rows: 24 })?;
    time::timeout(HOST_TIMEOUT, aio::write(stream, &frame)).await??;
    Ok(())
}

#[cfg(test)]
mod tests;
