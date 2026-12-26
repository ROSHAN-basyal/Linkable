//! File transfers: what is waiting, running and finished, for all phones (PROTOCOL.md 5).
//!
//! `transport` speaks the protocol on one connection, `pipeline` does the disk and hash work on blocking threads,
//! `disk` keeps every file operation inside the destination folder. This file decides who may do what and when.
//! The state lock is never held during disk work, because every session reads the state. The one exception is the rename
//! that makes a received file appear: it must not happen after the phone has lost its rights or the transfer was
//! cancelled, so it runs under the locks that guard both.

mod disk;
mod pipeline;
mod space;
mod transport;

#[cfg(test)]
mod tests;

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use lk_proto::ipc::{Direction, Transfer, TransferState};
use lk_proto::msg::{BadFile, Control, ErrorCode};
use lk_proto::text;
use ring::digest::{self, SHA256};
use ring::rand::{SecureRandom, SystemRandom};
use tokio::sync::watch;
use tokio::time::timeout;

use crate::{Change, Clock, registry::Grant, wire};

const MAX_PENDING: usize = 1024;
const MAX_PHONE_PENDING: usize = 512;
const MAX_HISTORY: usize = 128;
const MAX_PARTIALS: usize = 20;
/// A phone may not fill the disk to the point where the PC stops working.
const RESERVE: u64 = 1024 * 1024 * 1024;
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);
/// How long a transfer that starts again waits for its previous attempt to let go of the file.
const TAKE_OVER: Duration = Duration::from_secs(5);
const CHECK_FILE_ERROR: &str = "The file did not match its checksum.";
const SIZE_ERROR: &str = "The file did not match its declared size.";
const DISK_ERROR: &str = "Could not save the file.";
const NO_SPACE_ERROR: &str = "Not enough free space on this PC.";
const SOURCE_CHANGED: &str = "The file has changed or cannot be read any more.";
const PHONE_DISK_ERROR: &str = "The phone could not save the file.";

#[derive(Clone)]
pub(crate) struct Files(Arc<Inner>);

struct Inner {
    downloads: PathBuf,
    changed: Change,
    clock: Arc<dyn Clock>,
    received: Received,
    space: Arc<space::Space>,
    state: Mutex<State>,
    /// Told when a transfer has let go of its partial file.
    released: Change,
    /// Orders decisions about partial files. Only blocking threads take it, never while holding `state`.
    partials: Mutex<()>,
}

/// Called with the phone and the path when a file has arrived.
type Received = Arc<dyn Fn(&str, PathBuf) + Send + Sync>;

#[derive(Default)]
struct State {
    entries: HashMap<Key, Entry>,
    /// Cancelled transfers whose partial files are still to be removed, and whether somebody is at it.
    cleanup: HashSet<Key>,
    cleaning: bool,
    /// Counts entries and attempts.
    next: u64,
}

#[derive(Clone, Hash, Eq, PartialEq)]
struct Key {
    phone: String,
    id: String,
}

struct Entry {
    order: u64,
    /// Grows with every attempt. The clock can be set back, so it does not tell what came last.
    latest: u64,
    transfer: Transfer,
    data: TransferData,
    active: Option<Active>,
    hash_failures: u8,
    /// The phone got a file with a wrong checksum. Its next attempt starts from the beginning, later ones may resume.
    restart: bool,
    last_progress: Instant,
    receipt: Option<Receipt>,
}

enum TransferData {
    Incoming(Push),
    Outgoing(pipeline::Source),
}

struct Active {
    number: u64,
    stop: watch::Sender<bool>,
}

#[derive(Clone)]
struct Receipt {
    name: String,
    sha256: String,
    size: u64,
}

enum IncomingAttempt {
    Receive(Lease),
    Acknowledge(Receipt),
}

#[derive(Clone, PartialEq, Eq)]
struct Push {
    name: String,
    size: Option<u64>,
    mime: String,
    mtime: u64,
}

impl Push {
    /// How many bytes are still to come, as far as the phone has said.
    fn remaining(&self, done: u64) -> u64 {
        self.size.unwrap_or(done).saturating_sub(done)
    }

    /// Unfinished files are found again by their name: first whose they are, then which transfer, then which contents.
    fn partial_name(&self, key: &Key) -> String {
        let size = self.size.unwrap_or(u64::MAX).to_be_bytes();
        let contents = digest(&[self.name.as_bytes(), &size, self.mime.as_bytes(), &self.mtime.to_be_bytes()]);
        format!("{}{contents}{}", key.partial_prefix(), disk::PARTIAL_SUFFIX)
    }
}

impl Key {
    fn new(phone: &str, id: &str) -> Self {
        Self { phone: phone.into(), id: id.into() }
    }

    fn partial_prefix(&self) -> String {
        format!("{}{}-", phone_prefix(&self.phone), digest(&[self.id.as_bytes()]))
    }
}

fn phone_prefix(phone: &str) -> String {
    format!("{}{}-", disk::PARTIAL_PREFIX, digest(&[phone.as_bytes()]))
}

fn digest(parts: &[&[u8]]) -> String {
    let mut hash = digest::Context::new(&SHA256);
    for part in parts {
        hash.update(&(part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    hex(&hash.finish().as_ref()[..disk::PARTIAL_HASH / 2])
}

impl Files {
    pub(crate) fn new(downloads: PathBuf, changed: Change, clock: Arc<dyn Clock>, received: Received) -> Self {
        Self::with_space(downloads, changed, clock, received, space::Space::new(RESERVE))
    }

    fn with_space(
        downloads: PathBuf,
        changed: Change,
        clock: Arc<dyn Clock>,
        received: Received,
        space: space::Space,
    ) -> Self {
        Self(Arc::new(Inner {
            downloads,
            changed,
            clock,
            received,
            space: Arc::new(space),
            state: Mutex::default(),
            released: Change::new(),
            partials: Mutex::default(),
        }))
    }

    pub(crate) fn snapshot(&self) -> Vec<Transfer> {
        let state = self.state();
        let mut entries: Vec<_> = state.entries.values().collect();
        entries.sort_unstable_by_key(|entry| Reverse(entry.latest));
        entries.into_iter().map(|entry| entry.transfer.clone()).collect()
    }

    /// In the order in which the user chose them.
    pub(crate) fn offers(&self, phone: &str) -> Vec<Control> {
        let state = self.state();
        let mut offers: Vec<_> = state
            .entries
            .iter()
            .filter_map(|(key, entry)| match &entry.data {
                TransferData::Outgoing(source) if key.phone == phone && pending(entry.transfer.state) => {
                    Some((entry.order, source.offer(key.id.clone())))
                }
                _ => None,
            })
            .collect();
        offers.sort_unstable_by_key(|(order, _)| *order);
        offers.into_iter().map(|(_, offer)| offer).collect()
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state();
        let State { cleanup, entries, .. } = &mut *state;
        entries.retain(|key, entry| cleanup.contains(key) || entry.active.is_some() || pending(entry.transfer.state));
        drop(state);
        self.0.changed.notify();
    }

    /// Stop everything that runs for this phone. It waits, and can continue once the phone may use files again.
    pub(crate) fn revoke(&self, phone: &str) {
        let state = self.state();
        for (key, entry) in &state.entries {
            if key.phone == phone
                && let Some(active) = &entry.active
            {
                active.stop.send_replace(true);
            }
        }
    }

    /// The phone is not trusted any more. Its transfers end, also those that only wait, and leave nothing behind. Blocking.
    pub(crate) fn forget_phone(&self, phone: &str) {
        {
            let mut state = self.state();
            for (_, entry) in state.entries.iter_mut().filter(|(key, _)| key.phone == phone) {
                if let Some(active) = &entry.active {
                    active.stop.send_replace(true);
                }
                if pending(entry.transfer.state) {
                    entry.transfer.state = TransferState::Cancelled;
                    entry.transfer.error = None;
                }
            }
            state.trim_history();
        }
        self.0.changed.notify();
        if self.remove_partials(&phone_prefix(phone)).is_err() {
            tracing::warn!("Could not remove the unfinished files of a forgotten phone");
        }
    }

    pub(crate) async fn send_files(&self, grant: &Grant, paths: Vec<String>) -> Result<()> {
        if paths.is_empty() || paths.len() > MAX_PHONE_PENDING {
            bail!("Select between 1 and {MAX_PHONE_PENDING} files.");
        }
        let sources = tokio::task::spawn_blocking(move || {
            paths.into_iter().map(|path| pipeline::Source::inspect(PathBuf::from(path))).collect::<Result<Vec<_>>>()
        })
        .await??;
        let ids = (0..sources.len()).map(|_| random_id()).collect::<Result<Vec<_>>>()?;
        grant.run(|| self.enqueue(grant.phone(), ids, sources)).unwrap_or_else(|| Err(not_allowed()))?;
        self.0.changed.notify();
        Ok(())
    }

    fn enqueue(&self, phone: &str, ids: Vec<String>, sources: Vec<pipeline::Source>) -> Result<()> {
        let mut state = self.state();
        if state.reserve(phone, sources.len()).is_err() {
            bail!("Too many files are waiting already.");
        }
        for (id, source) in ids.into_iter().zip(sources) {
            let key = Key::new(phone, &id);
            let transfer = Transfer {
                id,
                phone: phone.into(),
                dir: Direction::ToPhone,
                name: source.name.clone(),
                size: Some(source.size),
                done: 0,
                state: TransferState::Waiting,
                error: None,
                path: None,
                opens: false,
                time: self.0.clock.now_ms(),
            };
            let entry = Entry::new(state.number(), transfer, TransferData::Outgoing(source));
            state.entries.insert(key, entry);
        }
        Ok(())
    }

    /// With a phone, `id` is the one used on the wire; without, the one shown in the app state.
    /// Returns the phone and wire id when there was something to cancel. The transfer is over at once; its partial file
    /// goes in the background.
    pub(crate) fn cancel(&self, id: &str, phone: Option<&str>) -> Result<Option<(String, String)>> {
        if !valid_id(id) {
            return Err(wire::bad_request());
        }
        let mut state = self.state();
        let key = match phone {
            Some(phone) => Key::new(phone, id),
            None => {
                let found = state.entries.iter().find(|(_, entry)| entry.transfer.id == id);
                found.map(|(key, _)| key.clone()).ok_or_else(|| wire::error(ErrorCode::NotFound))?
            }
        };
        let mut incoming = true;
        if let Some(entry) = state.entries.get_mut(&key) {
            if entry.transfer.state == TransferState::Done {
                return Ok(None);
            }
            if let Some(active) = &entry.active {
                active.stop.send_replace(true);
            }
            entry.transfer.state = TransferState::Cancelled;
            entry.transfer.error = None;
            incoming = matches!(entry.data, TransferData::Incoming(_));
        }
        // An unknown id can still have a partial file from before a restart.
        if incoming && state.cleanup.len() < MAX_PENDING {
            state.cleanup.insert(key.clone());
            if !std::mem::replace(&mut state.cleaning, true) {
                let files = self.clone();
                tokio::task::spawn_blocking(move || files.clean());
            }
        }
        drop(state);
        self.0.changed.notify();
        Ok(Some((key.phone, key.id)))
    }

    fn clean(&self) {
        loop {
            let key = {
                let mut state = self.state();
                let Some(key) = state.cleanup.iter().next().cloned() else {
                    state.cleaning = false;
                    return;
                };
                key
            };
            if self.remove_partials(&key.partial_prefix()).is_err() {
                tracing::warn!("Could not remove the unfinished file of a cancelled transfer");
            }
            self.state().cleanup.remove(&key);
            self.0.released.notify();
        }
    }

    fn remove_partials(&self, prefix: &str) -> io::Result<()> {
        let _partials = self.partials();
        match disk::Destination::open(&self.0.downloads, false) {
            Ok(destination) => destination.remove_matching(prefix),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn reap(&self) -> Result<()> {
        let files = self.clone();
        tokio::task::spawn_blocking(move || files.reap_partials()).await??;
        Ok(())
    }

    fn reap_partials(&self) -> io::Result<()> {
        let destination = match disk::Destination::open(&self.0.downloads, false) {
            Ok(destination) => destination,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error),
        };
        for name in destination.expired_names(self.0.clock.now_ms())? {
            // Under this lock no transfer can start using the file between the checks and the removal.
            let _partials = self.partials();
            if !self.give_up(&name, "The unfinished file has expired.") {
                continue;
            }
            if destination.is_expired(&name, self.0.clock.now_ms())? {
                destination.remove_partial(&name)?;
            }
        }
        Ok(())
    }

    /// Make room for the partial file `name`. The caller holds the `partials` lock.
    fn limit_partials(&self, destination: &disk::Destination, phone: &str, name: &str) -> io::Result<()> {
        let mut others = destination.oldest_first(&phone_prefix(phone))?;
        others.retain(|other| other != name);
        let mut surplus = (others.len() + 1).saturating_sub(MAX_PARTIALS);
        for other in others {
            if surplus == 0 {
                break;
            }
            // A waiting transfer that loses its partial file starts from the beginning.
            if !self.is_in_use(&other) {
                destination.remove_partial(&other)?;
                surplus -= 1;
            }
        }
        Ok(())
    }

    fn is_in_use(&self, partial: &str) -> bool {
        self.state().entries.iter().any(|(key, entry)| {
            entry.active.is_some()
                && matches!(&entry.data, TransferData::Incoming(push) if push.partial_name(key) == partial)
        })
    }

    /// Mark the transfer of an expired partial file as failed. Returns false when it is in use.
    fn give_up(&self, partial: &str, reason: &str) -> bool {
        let mut state = self.state();
        let entry = state.entries.iter_mut().find(
            |(key, entry)| matches!(&entry.data, TransferData::Incoming(push) if push.partial_name(key) == partial),
        );
        let Some((_, entry)) = entry else { return true };
        if entry.active.is_some() {
            return false;
        }
        if entry.transfer.state == TransferState::Waiting {
            entry.transfer.state = TransferState::Failed;
            entry.transfer.error = Some(reason.into());
            self.0.changed.notify();
        }
        true
    }

    /// Run `start` once nothing else works on this transfer.
    ///
    /// A phone that lost its Wi-Fi continues on a new connection while the old one still looks alive here. The new
    /// one wins: the old attempt is stopped, and this waits until its worker has let go of the file.
    async fn take_over<T>(
        &self,
        grant: &Grant,
        key: &Key,
        start: impl Fn(&mut State) -> Result<T> + Send + Sync,
    ) -> Result<T> {
        let mut released = self.0.released.subscribe();
        let try_now = || {
            let mut state = self.state();
            if let Some(active) = state.entries.get(key).and_then(|entry| entry.active.as_ref()) {
                active.stop.send_replace(true);
                return None;
            }
            if state.cleanup.contains(key) { None } else { Some(start(&mut state)) }
        };
        let attempt = async {
            loop {
                released.borrow_and_update();
                match grant.run(try_now) {
                    None => return Err(not_allowed()),
                    Some(Some(started)) => return started,
                    Some(None) => released.changed().await?,
                }
            }
        };
        timeout(TAKE_OVER, attempt).await.unwrap_or_else(|_| Err(wire::error(ErrorCode::Busy)))
    }

    async fn begin_push(&self, grant: &Grant, id: &str, push: Push) -> Result<IncomingAttempt> {
        let key = Key::new(grant.phone(), id);
        let attempt = self.take_over(grant, &key, |state| {
            let mut id = None;
            if let Some(entry) = state.entries.get_mut(&key) {
                let TransferData::Incoming(old) = &entry.data else { return Err(wire::error(ErrorCode::NotFound)) };
                if entry.transfer.state == TransferState::Cancelled {
                    return Err(wire::error(ErrorCode::NotFound));
                }
                // A finished one without a receipt turned out to be another file, although it looks the same.
                let another = entry.transfer.state == TransferState::Done && entry.receipt.is_none();
                if *old == push && !another {
                    if let Some(receipt) = &entry.receipt {
                        return Ok(IncomingAttempt::Acknowledge(receipt.clone()));
                    }
                    if entry.transfer.state == TransferState::Failed {
                        entry.hash_failures = 0;
                    }
                } else {
                    // The file changed on the phone. What has arrived of the old one is of no use.
                    id = Some(entry.transfer.id.clone());
                    if !another {
                        let (files, partial) = (self.clone(), old.partial_name(&key));
                        tokio::task::spawn_blocking(move || files.remove_partials(&partial));
                    }
                }
                if !pending(entry.transfer.state) {
                    state.reserve(&key.phone, 1)?;
                }
            } else {
                state.reserve(&key.phone, 1)?;
                // Two phones can pick the same id. The one in the app state has to be unique.
                let taken = state.entries.values().any(|entry| entry.transfer.id == key.id);
                id = Some(if taken { random_id()? } else { key.id.clone() });
            }
            if let Some(id) = id {
                let transfer = Transfer {
                    id,
                    phone: key.phone.clone(),
                    dir: Direction::ToPc,
                    name: push.name.clone(),
                    size: push.size,
                    done: 0,
                    state: TransferState::Waiting,
                    error: None,
                    path: None,
                    opens: false,
                    time: self.0.clock.now_ms(),
                };
                let entry = Entry::new(state.number(), transfer, TransferData::Incoming(push.clone()));
                state.entries.insert(key.clone(), entry);
            }
            Ok(IncomingAttempt::Receive(state.activate(self.clone(), grant.clone(), key.clone())?))
        });
        let attempt = attempt.await?;
        self.0.changed.notify();
        Ok(attempt)
    }

    /// The next attempt sends the whole file. The one that has arrived before stays where it is.
    fn forget_receipt(&self, grant: &Grant, id: &str) {
        grant.run(|| {
            if let Some(entry) = self.state().entries.get_mut(&Key::new(grant.phone(), id)) {
                entry.receipt = None;
            }
        });
    }

    async fn begin_pull(&self, grant: &Grant, id: &str) -> Result<(Lease, pipeline::Source, bool)> {
        let key = Key::new(grant.phone(), id);
        let attempt = self.take_over(grant, &key, |state| {
            let entry = state.entries.get(&key).filter(|entry| pending(entry.transfer.state));
            let Some(Entry { data: TransferData::Outgoing(source), restart, .. }) = entry else {
                return Err(wire::error(ErrorCode::NotFound));
            };
            let (source, restart) = (source.clone(), *restart);
            Ok((state.activate(self.clone(), grant.clone(), key.clone())?, source, restart))
        });
        let attempt = attempt.await?;
        self.0.changed.notify();
        Ok(attempt)
    }

    fn is_cancelled(&self, key: &Key) -> bool {
        self.state().entries.get(key).is_none_or(|entry| entry.transfer.state == TransferState::Cancelled)
    }

    fn partials(&self) -> MutexGuard<'_, ()> {
        self.0.partials.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

impl State {
    fn reserve(&self, phone: &str, count: usize) -> Result<()> {
        let mut total = 0;
        let mut for_phone = 0;
        for (key, entry) in &self.entries {
            if pending(entry.transfer.state) {
                total += 1;
                for_phone += usize::from(key.phone == phone);
            }
        }
        if total + count > MAX_PENDING || for_phone + count > MAX_PHONE_PENDING {
            return Err(wire::error(ErrorCode::Busy));
        }
        Ok(())
    }

    fn number(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn activate(&mut self, files: Files, grant: Grant, key: Key) -> Result<Lease> {
        let number = self.number();
        let entry = self.entries.get_mut(&key).ok_or_else(|| wire::error(ErrorCode::Internal))?;
        let (stop, stopped) = watch::channel(false);
        entry.active = Some(Active { number, stop });
        entry.latest = number;
        entry.transfer.state = TransferState::Active;
        entry.transfer.error = None;
        entry.transfer.time = files.0.clock.now_ms();
        Ok(Lease { files, grant, key, number, stopped })
    }

    fn trim_history(&mut self) {
        let mut finished: Vec<_> = self
            .entries
            .iter()
            .filter(|(key, entry)| {
                !pending(entry.transfer.state) && entry.active.is_none() && !self.cleanup.contains(*key)
            })
            .map(|(key, entry)| (entry.latest, key.clone()))
            .collect();
        if finished.len() > MAX_HISTORY {
            let drop_count = finished.len() - MAX_HISTORY;
            finished.sort_unstable_by_key(|(latest, _)| *latest);
            for (_, key) in finished.into_iter().take(drop_count) {
                self.entries.remove(&key);
            }
        }
    }
}

impl Entry {
    fn new(order: u64, transfer: Transfer, data: TransferData) -> Self {
        Self {
            order,
            latest: order,
            transfer,
            data,
            active: None,
            hash_failures: 0,
            restart: false,
            last_progress: Instant::now(),
            receipt: None,
        }
    }
}

/// The receive worker owns this guard until the final disk operation has finished.
struct Lease {
    files: Files,
    /// What the phone was allowed to do when this attempt started. It is asked again before the file appears.
    grant: Grant,
    key: Key,
    number: u64,
    stopped: watch::Receiver<bool>,
}

impl Lease {
    fn usable<'a>(&self, state: &'a mut State) -> Option<&'a mut Entry> {
        let entry = state.entries.get_mut(&self.key)?;
        let active = entry.active.as_ref()?;
        (active.number == self.number && !*active.stop.borrow()).then_some(entry)
    }

    fn progress(&self, done: u64) {
        let mut state = self.files.state();
        if let Some(entry) = self.usable(&mut state) {
            entry.transfer.done = done;
            if entry.last_progress.elapsed() >= PROGRESS_INTERVAL {
                entry.last_progress = Instant::now();
                self.files.0.changed.notify();
            }
        }
    }

    /// The transfer ended with a file that is of no use. A wrong checksum is tried once more by the sender.
    fn bad(&self, reason: BadFile, message: &str) {
        let mut state = self.files.state();
        if let Some(entry) = self.usable(&mut state) {
            entry.transfer.error = Some(message.into());
            if reason == BadFile::Hash {
                entry.hash_failures += 1;
                entry.restart = true;
                entry.transfer.done = 0;
            }
            entry.transfer.state = if reason == BadFile::Hash && entry.hash_failures == 1 {
                TransferState::Waiting
            } else {
                TransferState::Failed
            };
        }
    }

    /// The phone has been told where this attempt starts.
    fn started(&self) {
        let mut state = self.files.state();
        if let Some(entry) = self.usable(&mut state) {
            entry.restart = false;
        }
    }

    fn fail(&self, message: &str) {
        let mut state = self.files.state();
        if let Some(entry) = self.usable(&mut state) {
            entry.transfer.state = TransferState::Failed;
            entry.transfer.error = Some(message.into());
        }
    }

    fn sent(&self) {
        let mut state = self.files.state();
        if let Some(entry) = self.usable(&mut state) {
            entry.transfer.state = TransferState::Done;
        }
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        let mut state = self.files.state();
        if let Some(entry) = state.entries.get_mut(&self.key)
            && entry.active.as_ref().is_some_and(|active| active.number == self.number)
        {
            entry.active = None;
            if entry.transfer.state == TransferState::Active {
                entry.transfer.state = TransferState::Waiting;
            }
            state.trim_history();
            self.files.0.changed.notify();
        }
        drop(state);
        self.files.0.released.notify();
    }
}

fn bad_file(reason: BadFile) -> &'static str {
    match reason {
        BadFile::Hash => CHECK_FILE_ERROR,
        BadFile::Size => SIZE_ERROR,
        BadFile::Disk => DISK_ERROR,
    }
}

/// File managers also hide names that end with `~`. Clean the suffix again if shortening or trimming exposed one.
fn safe_name(raw: &str) -> String {
    let mut name = text::file_name(raw);
    while name.ends_with(|c: char| matches!(c, '.' | '~') || c.is_whitespace()) {
        name = text::file_name(name.trim_end_matches('~'));
    }
    name
}

fn not_allowed() -> anyhow::Error {
    wire::error(ErrorCode::NotAllowed)
}

fn pending(state: TransferState) -> bool {
    matches!(state, TransferState::Waiting | TransferState::Active)
}

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn hex(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

fn random_id() -> Result<String> {
    let mut bytes = [0_u8; 16];
    SystemRandom::new().fill(&mut bytes).map_err(|_| wire::error(ErrorCode::Internal))?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let chars = hex(&bytes);
    Ok(format!("{}-{}-{}-{}-{}", &chars[..8], &chars[8..12], &chars[12..16], &chars[16..20], &chars[20..]))
}
