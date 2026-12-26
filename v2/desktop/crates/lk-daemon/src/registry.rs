//! Which phones are trusted, what each may do, and the connections they have open.
//!
//! Every effect a phone has on this PC runs inside [`Session::with_permission`] or [`Grant::run`]. Both hold the lock
//! that changes of trust take, so an effect happens either before such a change or not at all (PROTOCOL.md 1.2).
//!
//! Lock order: `writer`, then `state`, then the locks of files, notifications and terminals. Never the other way.

use std::{
    collections::HashMap,
    fs::{self, OpenOptions},
    io::{self, Read},
    net::IpAddr,
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

use anyhow::{Context, bail};
use lk_proto::{
    ipc::{Perm, Phone},
    msg::{Control, ErrorCode, Perms, Role},
    text::device_name,
};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, watch};

use crate::{Change, Clock, identity, wire};

const MAX_PHONES: usize = 64;
const MAX_DATABASE: u64 = 128 * 1024;
const MAX_CONNECTIONS: usize = 24;
const MAX_FILE_CONNECTIONS: usize = 3;
const CONTROL_QUEUE: usize = 16;

#[derive(Clone, Serialize, Deserialize)]
struct SavedPhone {
    id: String,
    name: String,
    perms: Perms,
}

struct Entry {
    saved: SavedPhone,
    /// One number per permission. A new number ends everything that was allowed under the old one. They are separate
    /// so that switching off notifications does not break off a file.
    generations: [u64; 3],
    address: Option<IpAddr>,
    last_seen: Option<u64>,
}

impl Entry {
    fn new(saved: SavedPhone) -> Self {
        Self { saved, generations: [0; 3], address: None, last_seen: None }
    }
}

fn index(perm: Perm) -> usize {
    match perm {
        Perm::Notifications => 0,
        Perm::Files => 1,
        Perm::Terminals => 2,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Close {
    Replaced,
    Unpair,
    Revoked,
    Overflow,
}

/// A message for a phone's control connection.
pub(crate) struct Outgoing {
    message: Control,
    /// Set by whoever comes first: the connection that sends the message, or the caller who has given up on it.
    settled: Arc<AtomicBool>,
    pub(crate) result: Option<oneshot::Sender<bool>>,
}

/// Lets the caller take a message back.
pub(crate) struct Recall(Arc<AtomicBool>);

impl Outgoing {
    pub(crate) fn new(message: Control, result: Option<oneshot::Sender<bool>>) -> (Self, Recall) {
        let settled = Arc::new(AtomicBool::new(false));
        (Self { message, settled: settled.clone(), result }, Recall(settled))
    }

    /// The message to write now, unless it has been taken back.
    pub(crate) fn claim(&self) -> Option<&Control> {
        (!self.settled.swap(true, Ordering::AcqRel)).then_some(&self.message)
    }
}

impl Recall {
    /// True when the message was not sent and never will be.
    pub(crate) fn take_back(self) -> bool {
        !self.0.swap(true, Ordering::AcqRel)
    }
}

struct Connection {
    phone: String,
    role: Role,
    close: watch::Sender<Option<Close>>,
    outgoing: Option<mpsc::Sender<Outgoing>>,
    agent_ready: bool,
}

struct State {
    phones: HashMap<String, Entry>,
    /// Removed, but still in the file. They have no rights any more; a restart would give them back.
    removing: HashMap<String, SavedPhone>,
    sessions: HashMap<u64, Connection>,
    next: u64,
    /// The last change could not be written, so the file still says something else.
    unsaved: bool,
}

pub(crate) struct Registry {
    path: PathBuf,
    changed: Change,
    clock: Arc<dyn Clock>,
    /// Every connection asks this for its permissions, so it is never held during disk work.
    state: Mutex<State>,
    /// Orders the changes that are saved. Only blocking threads take it.
    writer: Mutex<()>,
}

/// The right to do one kind of thing for one phone. It outlives the connection it came from, but not an unpairing, a new
/// pairing or a change of that permission.
#[derive(Clone)]
pub(crate) struct Grant {
    registry: Arc<Registry>,
    phone: String,
    perm: Perm,
    generation: u64,
}

/// Names one connection. It is worth nothing once that connection is closed or replaced.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token(u64);

pub(crate) struct Session {
    registry: Arc<Registry>,
    token: Token,
    pub(crate) phone: String,
    pub(crate) close: watch::Receiver<Option<Close>>,
    pub(crate) outgoing: Option<mpsc::Receiver<Outgoing>>,
}

/// The stored phones, or `None` when the file exists but cannot be trusted.
fn load(path: &Path) -> anyhow::Result<Option<HashMap<String, Entry>>> {
    let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Some(HashMap::new())),
        Err(err) if err.raw_os_error() == Some(libc::ELOOP) => return Ok(None),
        // The file may be fine. Carrying on without it would overwrite it at the next pairing.
        Err(err) => return Err(err).with_context(|| format!("Open {}", path.display())),
    };
    let metadata = file.metadata()?;
    // Anybody who can write this file can add a trusted phone.
    if !metadata.is_file() || metadata.uid() != nix::unistd::geteuid().as_raw() || metadata.mode() & 0o022 != 0 {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MAX_DATABASE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_DATABASE {
        return Ok(None);
    }
    let Ok(phones) = serde_json::from_slice::<Vec<SavedPhone>>(&bytes) else { return Ok(None) };
    if phones.len() > MAX_PHONES {
        return Ok(None);
    }
    let mut results = HashMap::new();
    for saved in phones {
        if saved.id.len() != 64
            || !saved.id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            || device_name(&saved.name) != saved.name
            || results.insert(saved.id.clone(), Entry::new(saved)).is_some()
        {
            return Ok(None);
        }
    }
    Ok(Some(results))
}

pub(crate) fn permitted(perms: Perms, perm: Perm) -> bool {
    match perm {
        Perm::Notifications => perms.notifications,
        Perm::Files => perms.files,
        Perm::Terminals => perms.terminals,
    }
}

impl Registry {
    pub(crate) fn load(path: PathBuf, changed: Change, clock: Arc<dyn Clock>) -> anyhow::Result<Self> {
        let phones = match load(&path)? {
            Some(phones) => phones,
            None => {
                // Trust nobody, keep the evidence, and let the user pair again.
                let aside = path.with_extension("json.damaged");
                fs::rename(&path, &aside).with_context(|| format!("Set aside the damaged {}", path.display()))?;
                tracing::warn!(
                    "The list of paired phones was damaged. It is now {}. Pair your phones again.",
                    aside.display()
                );
                HashMap::new()
            }
        };
        let state =
            Mutex::new(State { phones, removing: HashMap::new(), sessions: HashMap::new(), next: 1, unsaved: false });
        Ok(Self { path, changed, clock, state, writer: Mutex::new(()) })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Write the list. An error means that the old file is still in place.
    fn persist(&self, entries: &[SavedPhone]) -> anyhow::Result<()> {
        let saved = identity::atomic_write(&self.path, &serde_json::to_vec(entries)?);
        {
            let mut state = self.lock();
            state.unsaved = saved.is_err();
            if saved.is_ok() {
                state.removing.clear();
            }
        }
        if let identity::Replaced::Uncertain(error) = saved.context("Save the list of paired phones")? {
            // The new file is what the next start will read, so what runs now has to agree with it.
            tracing::warn!("The list of paired phones was saved, but a power cut could still undo that: {error}");
        }
        Ok(())
    }

    fn change(&self) -> MutexGuard<'_, ()> {
        self.writer.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Try again to save what could not be saved before. Blocking. Does nothing when all is saved.
    pub(crate) fn save_again(&self) {
        let _writer = self.change();
        let entries = {
            let state = self.lock();
            if !state.unsaved {
                return;
            }
            state.saved_except("")
        };
        if self.persist(&entries).is_ok() {
            tracing::info!("The list of paired phones could be saved now");
            self.changed.notify();
        }
    }

    /// Whether the file still says something else than what is in force.
    pub(crate) fn is_unsaved(&self) -> bool {
        self.lock().unsaved
    }

    /// Trust a phone. Blocking. It is saved first: a phone that shows "paired" must stay paired.
    ///
    /// `cleanup` ends what was allowed under an earlier pairing. It runs before the phone can use the new one, with the
    /// state locked, so it has to be short.
    pub(crate) fn pair(&self, phone: String, name: String, cleanup: impl FnOnce()) -> anyhow::Result<()> {
        let _writer = self.change();
        let (saved, entries) = {
            let state = self.lock();
            let known = state.phones.get(&phone);
            if known.is_none() && state.phones.len() >= MAX_PHONES {
                return Err(wire::error(ErrorCode::Busy));
            }
            // What the user switched off stays off. Only removing the phone starts over.
            let perms = known.map(|entry| entry.saved.perms).unwrap_or_default();
            let saved = SavedPhone { id: phone.clone(), name, perms };
            let mut entries = state.saved_except(&phone);
            entries.push(saved.clone());
            (saved, entries)
        };
        self.persist(&entries)?;
        let mut state = self.lock();
        state.close_where(Close::Replaced, |session| session.phone == phone);
        let generations = [state.number(), state.number(), state.number()];
        let entry = state.phones.entry(phone).or_insert_with(|| Entry::new(saved.clone()));
        entry.saved = saved;
        entry.generations = generations;
        cleanup();
        drop(state);
        self.changed.notify();
        Ok(())
    }

    /// Forget a phone. Blocking. It takes effect before it is saved, so a full disk cannot keep a phone trusted.
    ///
    /// With `by`, the phone asked for it on that connection, and nothing happens if the connection is not current any
    /// more. `cleanup` runs when the phone has lost all its rights, and before it can be paired again.
    ///
    /// When it cannot be saved, the phone stays in the list without any rights, so that the user can ask again.
    pub(crate) fn unpair(&self, phone: &str, by: Option<Token>, cleanup: impl FnOnce()) -> anyhow::Result<()> {
        let _writer = self.change();
        let entries = {
            let mut state = self.lock();
            if by.is_some_and(|token| !state.is_open(token)) {
                return Ok(());
            }
            if let Some(entry) = state.phones.remove(phone) {
                state.removing.insert(phone.into(), entry.saved);
            } else if !state.removing.contains_key(phone) {
                return Err(wire::error(ErrorCode::NotFound));
            }
            state.close_where(Close::Revoked, |s| s.phone == phone && s.role != Role::Control);
            state.close_where(if by.is_none() { Close::Unpair } else { Close::Revoked }, |s| s.phone == phone);
            state.saved_except(phone)
        };
        cleanup();
        self.changed.notify();
        let saved = self.persist(&entries);
        self.changed.notify();
        saved.context("The phone is disconnected, but this could not be saved for the next start")
    }

    /// Change a permission. Blocking. Taking one away works at once; giving one waits until it is saved.
    /// `cleanup` runs when a permission has been taken away.
    pub(crate) fn set_perm(&self, phone: &str, perm: Perm, on: bool, cleanup: impl FnOnce()) -> anyhow::Result<()> {
        let _writer = self.change();
        let (saved, entries) = {
            let mut state = self.lock();
            let (number, unsaved) = (state.number(), state.unsaved);
            let entry = state.phones.get_mut(phone).ok_or_else(|| wire::error(ErrorCode::NotFound))?;
            let mut saved = entry.saved.clone();
            if permitted(saved.perms, perm) == on && !unsaved {
                return Ok(());
            }
            match perm {
                Perm::Notifications => saved.perms.notifications = on,
                Perm::Files => saved.perms.files = on,
                Perm::Terminals => saved.perms.terminals = on,
            }
            if !on {
                entry.saved = saved.clone();
                entry.generations[index(perm)] = number;
                state.close_where(Close::Revoked, |s| s.phone == phone && role_permission(s.role) == Some(perm));
            }
            let mut entries = state.saved_except(phone);
            entries.push(saved.clone());
            (saved, entries)
        };
        if !on {
            cleanup();
            self.changed.notify();
        }
        self.persist(&entries)?;
        if on && let Some(entry) = self.lock().phones.get_mut(phone) {
            entry.saved = saved;
        }
        self.changed.notify();
        Ok(())
    }

    /// The right to act on what the user has just decided on this PC.
    pub(crate) fn grant(self: &Arc<Self>, phone: &str, perm: Perm) -> anyhow::Result<Grant> {
        let state = self.lock();
        let entry = state.phones.get(phone).ok_or_else(|| wire::error(ErrorCode::NotPaired))?;
        if !permitted(entry.saved.perms, perm) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        let generation = entry.generations[index(perm)];
        Ok(Grant { registry: self.clone(), phone: phone.into(), perm, generation })
    }

    pub(crate) fn register(self: &Arc<Self>, phone: String, role: Role, addr: IpAddr) -> anyhow::Result<Session> {
        let mut state = self.lock();
        let perms = state.phones.get(&phone).ok_or_else(|| wire::error(ErrorCode::NotPaired))?.saved.perms;
        if role_permission(role).is_some_and(|perm| !permitted(perms, perm)) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        // A phone that lost its Wi-Fi comes back before its old connections have timed out here. The phone keeps
        // to the limits itself, so whatever is over them is a leftover, and the oldest one goes.
        if role == Role::Control {
            state.close_where(Close::Replaced, |s| s.phone == phone && s.role == Role::Control);
        }
        if role == Role::File {
            state.close_oldest(MAX_FILE_CONNECTIONS, |s| s.phone == phone && s.role == Role::File);
        }
        if role != Role::Control {
            // One place stays reserved for the control connection.
            state.close_oldest(MAX_CONNECTIONS - 1, |s| s.phone == phone && s.role != Role::Control);
        }
        let token = state.number();
        let (close_tx, close) = watch::channel(None);
        let (tx, outgoing) = mpsc::channel(CONTROL_QUEUE);
        state.sessions.insert(
            token,
            Connection {
                phone: phone.clone(),
                role,
                close: close_tx,
                outgoing: (role == Role::Control).then_some(tx),
                agent_ready: false,
            },
        );
        if let Some(entry) = state.phones.get_mut(&phone) {
            entry.address = Some(addr);
            entry.last_seen = Some(self.clock.now_ms());
        }
        self.changed.notify();
        Ok(Session { registry: self.clone(), token: Token(token), phone, close, outgoing: Some(outgoing) })
    }

    pub(crate) fn name(&self, phone: &str) -> Option<String> {
        self.lock().phones.get(phone).map(|e| e.saved.name.clone())
    }

    pub(crate) fn snapshot(&self) -> Vec<Phone> {
        let state = self.lock();
        let mut phones: Vec<_> = state
            .phones
            .values()
            .map(|entry| Phone {
                id: entry.saved.id.clone(),
                name: entry.saved.name.clone(),
                online: state
                    .sessions
                    .values()
                    .any(|s| s.phone == entry.saved.id && s.role == Role::Control && s.close.borrow().is_none()),
                last_seen: entry.last_seen,
                address: entry.address.map(|addr| addr.to_string()),
                perms: entry.saved.perms,
                unsaved: false,
            })
            .collect();
        phones.extend(state.removing.values().map(|saved| Phone {
            id: saved.id.clone(),
            name: saved.name.clone(),
            online: false,
            unsaved: state.unsaved,
            last_seen: None,
            address: None,
            perms: Perms { notifications: false, files: false, terminals: false },
        }));
        phones.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        phones
    }

    pub(crate) fn deliver(&self, phone: &str, perm: Perm, message: Outgoing) -> anyhow::Result<()> {
        let state = self.lock();
        let entry = state.phones.get(phone).ok_or_else(|| wire::error(ErrorCode::NotPaired))?;
        if !permitted(entry.saved.perms, perm) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        let session =
            state.sessions.values().find(|s| s.phone == phone && s.role == Role::Control && s.close.borrow().is_none());
        let Some((session, tx)) = session.and_then(|s| s.outgoing.as_ref().map(|tx| (s, tx))) else {
            bail!("The phone is not connected.");
        };
        if tx.try_send(message).is_err() {
            session.close.send_replace(Some(Close::Overflow));
            self.changed.notify();
            return Err(wire::error(ErrorCode::Busy));
        }
        Ok(())
    }

    pub(crate) fn agent_targets(&self) -> Vec<Token> {
        let state = self.lock();
        state.sessions.keys().copied().map(Token).filter(|token| state.agent_connection(*token).is_some()).collect()
    }

    pub(crate) fn agent_available(&self, token: Token) -> bool {
        self.lock().agent_connection(token).is_some()
    }

    pub(crate) fn control_token(&self, phone: &str) -> Option<Token> {
        self.lock().sessions.iter().find_map(|(&id, session)| {
            (session.phone == phone && session.role == Role::Control && session.close.borrow().is_none())
                .then_some(Token(id))
        })
    }

    pub(crate) fn deliver_agent(&self, token: Token, message: Control) -> anyhow::Result<()> {
        let state = self.lock();
        let connection = if matches!(message, Control::AgentQuestionClear { .. }) {
            state.sessions.get(&token.0).filter(|session| session.close.borrow().is_none())
        } else {
            state.agent_connection(token)
        };
        let tx = connection
            .and_then(|session| session.outgoing.as_ref())
            .ok_or_else(|| anyhow::anyhow!("The phone is no longer available for agent messages."))?;
        tx.try_send(Outgoing::new(message, None).0).map_err(|_| wire::error(ErrorCode::Busy))
    }
}

impl State {
    fn agent_connection(&self, token: Token) -> Option<&Connection> {
        let session = self.sessions.get(&token.0)?;
        let phone = self.phones.get(&session.phone)?;
        (session.agent_ready && session.close.borrow().is_none() && phone.saved.perms.terminals).then_some(session)
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn is_open(&self, token: Token) -> bool {
        self.sessions.get(&token.0).is_some_and(|session| session.close.borrow().is_none())
    }

    fn saved_except(&self, phone: &str) -> Vec<SavedPhone> {
        let mut entries: Vec<_> =
            self.phones.values().filter(|e| e.saved.id != phone).map(|e| e.saved.clone()).collect();
        entries.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        entries
    }

    /// Make room for one more connection.
    fn close_oldest(&self, limit: usize, matches: impl Fn(&Connection) -> bool) {
        let mut open: Vec<_> = self
            .sessions
            .iter()
            .filter(|(_, s)| s.close.borrow().is_none() && matches(s))
            .map(|(token, _)| *token)
            .collect();
        if open.len() >= limit {
            open.sort_unstable();
            for token in &open[..=open.len() - limit] {
                if let Some(connection) = self.sessions.get(token) {
                    connection.close.send_replace(Some(Close::Replaced));
                }
            }
        }
    }

    fn close_where(&self, reason: Close, matches: impl Fn(&Connection) -> bool) {
        for connection in self.sessions.values().filter(|s| matches(s)) {
            // Keep a pending unpair if it races with another reason for closure.
            connection.close.send_if_modified(|close| {
                if close.is_some() && reason != Close::Unpair {
                    return false;
                }
                *close = Some(reason);
                true
            });
        }
    }
}

pub(crate) fn role_permission(role: Role) -> Option<Perm> {
    match role {
        Role::Term => Some(Perm::Terminals),
        Role::File => Some(Perm::Files),
        _ => None,
    }
}

impl Grant {
    pub(crate) fn phone(&self) -> &str {
        &self.phone
    }

    /// Run `effect` if the grant is still good, else return `None`. Nobody can take it away while `effect` runs, and
    /// everybody else waits for it, so it has to be short.
    pub(crate) fn run<T>(&self, effect: impl FnOnce() -> T) -> Option<T> {
        let state = self.registry.lock();
        let good = state.phones.get(&self.phone).is_some_and(|entry| {
            permitted(entry.saved.perms, self.perm) && entry.generations[index(self.perm)] == self.generation
        });
        good.then(effect)
    }
}

impl Session {
    pub(crate) fn token(&self) -> Token {
        self.token
    }

    pub(crate) fn agent_ready(&self) {
        if let Some(connection) = self.registry.lock().sessions.get_mut(&self.token.0)
            && connection.role == Role::Control
            && connection.close.borrow().is_none()
        {
            connection.agent_ready = true;
        }
    }

    pub(crate) fn permissions(&self) -> anyhow::Result<Perms> {
        let state = self.registry.lock();
        if !state.is_open(self.token) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        state.phones.get(&self.phone).map(|e| e.saved.perms).ok_or_else(|| wire::error(ErrorCode::NotPaired))
    }

    pub(crate) fn require(&self, perm: Perm) -> anyhow::Result<()> {
        if !permitted(self.permissions()?, perm) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        Ok(())
    }

    /// For work that may outlive this connection.
    pub(crate) fn grant(&self, perm: Perm) -> anyhow::Result<Grant> {
        let grant = self.registry.grant(&self.phone, perm)?;
        // In this order: if the connection was still open after the grant was made, the grant is no newer than it.
        self.require(perm)?;
        Ok(grant)
    }

    /// Run `effect` only while the permission is on, so that switching it off waits for it and nothing slips in after.
    /// `None` means it is off, which is no reason to end the connection: the phone may not have heard yet.
    pub(crate) fn with_permission<T>(&self, perm: Perm, effect: impl FnOnce() -> T) -> anyhow::Result<Option<T>> {
        let state = self.registry.lock();
        if !state.is_open(self.token) {
            return Err(wire::error(ErrorCode::NotAllowed));
        }
        let allowed = state.phones.get(&self.phone).is_some_and(|e| permitted(e.saved.perms, perm));
        Ok(allowed.then(effect))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let mut state = self.registry.lock();
        if let Some(session) = state.sessions.remove(&self.token.0)
            && session.close.borrow().is_none()
            && let Some(entry) = state.phones.get_mut(&self.phone)
        {
            entry.last_seen = Some(self.registry.clock.now_ms());
        }
        drop(state);
        self.registry.changed.notify();
    }
}

#[cfg(test)]
pub(crate) mod tests;
