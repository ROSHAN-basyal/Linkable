//! The phones' notifications: the recent list, and which popups the desktop should show (PROTOCOL.md 3.3).
//!
//! Nothing here waits for the desktop. A post is noted under a short lock and acknowledged; `desktop` then brings the
//! screen in line with the wanted popups at its own pace. The text is only ever kept in memory.

mod desktop;
mod icons;
mod launch;

use crate::{Change, opens_safely, read_clock, wire};
use anyhow::{Result, bail};
use lk_proto::{
    ipc::Recent,
    msg::{Control, NotifPost, Secret},
};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use tokio::sync::{Notify, mpsc};

const RECENT_LIMIT: usize = 100;
const HANDLED_LIMIT: usize = 500;
const POPUP_LIMIT: usize = 64;
const FILES_LIMIT: usize = 500;
const TEXT_LIMIT: usize = 2048;
const KEY_LIMIT: usize = 4096;
/// A popup that could not be shown for this long is old news. It stays in the recent list, marked as missed.
const POPUP_TTL: Duration = Duration::from_secs(60);
/// Files that arrive in quick succession share one popup, which waits a moment for the next one.
const FILES_SETTLE: Duration = Duration::from_millis(600);
const FILES_WAIT: Duration = Duration::from_secs(3);
const FILES_BATCH: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub(crate) struct Notifications {
    inner: Arc<Inner>,
}

struct Inner {
    /// Different in every run. A window that is still open from before a restart must not name an item of today.
    run: String,
    /// Turns a conversation into its opaque name.
    chats: hmac::Key,
    state: Mutex<State>,
    changed: Change,
    wake: Notify,
    cache: PathBuf,
    icon_jobs: mpsc::Sender<icons::Icon>,
    icon_receiver: Mutex<Option<mpsc::Receiver<icons::Icon>>>,
}

#[derive(Default)]
struct State {
    recent: VecDeque<Entry>,
    /// What the desktop should show. A popup leaves when the user has dealt with it.
    popups: BTreeMap<PopupKey, Popup>,
    icons: icons::Known,
    pending_icons: HashSet<String>,
    /// The last content of each notification, newest first.
    handled: VecDeque<(PhoneKey, [u8; 32])>,
    next_id: u64,
    next_reply: u64,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct PhoneKey {
    phone: String,
    key: String,
}

struct Entry {
    recent: Recent,
    source: PhoneKey,
    action: Option<String>,
    icon: Option<String>,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum PopupKey {
    Phone(PhoneKey),
    Files { phone: String, first: u64 },
    Notice(u64),
}

#[derive(Clone)]
struct Popup {
    /// Changes with the content.
    id: u64,
    created: Instant,
    received: Instant,
    /// The same moment on a clock that goes on while the PC sleeps. What came before that is old news afterwards.
    received_at: Duration,
    /// Not to be shown before this.
    due: Instant,
    summary: String,
    body: String,
    icon: Option<String>,
    action: PopupAction,
}

#[derive(Clone)]
enum PopupAction {
    Notification {
        local_key: String,
        can_reply: bool,
    },
    /// `opens`: there is one file, and it is of a kind that may be opened with one click.
    Files {
        paths: Vec<PathBuf>,
        opens: bool,
    },
    Notice,
}

impl Popup {
    fn new(id: u64, summary: String, body: String, action: PopupAction) -> Self {
        let now = Instant::now();
        let received_at = read_clock(libc::CLOCK_BOOTTIME);
        Self { id, created: now, received: now, received_at, due: now, summary, body, icon: None, action }
    }
}

impl Notifications {
    pub(crate) fn new(cache: PathBuf, changed: Change) -> Result<Self> {
        let (icon_jobs, icon_receiver) = mpsc::channel(32);
        let random = SystemRandom::new();
        let no_random = |_| anyhow::anyhow!("The system gives no random numbers");
        let mut run = [0; 16];
        random.fill(&mut run).map_err(no_random)?;
        let chats = hmac::Key::generate(hmac::HMAC_SHA256, &random).map_err(no_random)?;
        Ok(Self {
            inner: Arc::new(Inner {
                run: lk_proto::pair::hex(&run),
                chats,
                state: Mutex::default(),
                changed,
                wake: Notify::new(),
                cache: cache.join("icons"),
                icon_jobs,
                icon_receiver: Mutex::new(Some(icon_receiver)),
            }),
        })
    }

    /// The same for all items of one conversation, and says nothing about it to others.
    fn chat(&self, source: &PhoneKey) -> String {
        let mut name = hmac::Context::with_key(&self.inner.chats);
        name.update(&(source.phone.len() as u64).to_be_bytes());
        name.update(source.phone.as_bytes());
        name.update(source.key.as_bytes());
        lk_proto::pair::hex(&name.sign().as_ref()[..16])
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.inner.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    #[cfg(test)]
    pub(crate) fn waiting_popups(&self) -> usize {
        self.state().popups.len()
    }

    fn publish(&self) {
        self.inner.wake.notify_one();
        self.inner.changed.notify();
    }

    /// `on_reply` gets the key in the recent list and the text of a reply typed right into a popup.
    pub(crate) async fn run(&self, on_reply: impl Fn(String, String) + Send + Sync) {
        let receiver = self.inner.icon_receiver.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(receiver) = receiver {
            tokio::join!(self.cache_icons(receiver), self.desktop_worker(on_reply));
        }
    }

    pub(crate) fn snapshot(&self) -> Vec<Recent> {
        let state = self.state();
        let with_icon = |entry: &Entry| {
            let path = entry.icon.as_ref().and_then(|hash| state.icons.path(hash));
            Recent { icon_path: path.map(|path| path.to_string_lossy().into_owned()), ..entry.recent.clone() }
        };
        state.recent.iter().map(with_icon).collect()
    }

    pub(crate) fn icons(&self) -> Vec<String> {
        self.state().icons.hashes()
    }

    pub(crate) fn post(&self, phone: &str, post: NotifPost) -> Result<()> {
        if post.key.is_empty() || post.key.len() > KEY_LIMIT {
            return Err(wire::bad_request());
        }
        let source = PhoneKey { phone: phone.into(), key: post.key };
        let app = limited_text(&post.app, 128, false);
        let title = limited_text(&post.title, 256, false);
        let text = limited_text(&post.text, TEXT_LIMIT, true);
        let mut state = self.state();
        // The phone sends a post again when it did not hear that the PC has it.
        if !state.is_new(&source, &title, &text) {
            return Ok(());
        }

        let icon = post.icon.filter(|hash| icons::valid_hash(hash));
        if let Some(hash) = &icon
            && !state.icons.touch(hash)
            && let Some(encoded) = post.icon_png
            && encoded.len() <= icons::MAX_ENCODED
            && !state.pending_icons.contains(hash)
            && self.inner.icon_jobs.try_send(icons::Icon { hash: hash.clone(), encoded }).is_ok()
        {
            state.pending_icons.insert(hash.clone());
        }

        let action = post.reply.filter(|action| !action.is_empty() && action.len() <= KEY_LIMIT);
        let can_reply = action.is_some();
        state.end_replies(|entry| entry.source == source);
        let id = state.next_id();
        let local_key = format!("{}-{id}", self.inner.run);
        let recent = Recent {
            key: local_key.clone(),
            chat: self.chat(&source),
            app: app.clone(),
            title: title.clone(),
            text: text.clone(),
            time: post.time,
            missed: !post.popup,
            can_reply,
            icon_path: None,
            phone: phone.into(),
        };
        state.recent.push_front(Entry { recent, source: source.clone(), action, icon: icon.clone() });
        state.recent.truncate(RECENT_LIMIT);

        let key = PopupKey::Phone(source);
        if post.popup {
            // In a group, the title names the sender too. The text does that already, line by line.
            let conversation = post.conversation.map(|name| limited_text(&name, 256, false));
            let from = conversation.filter(|name| !name.is_empty()).unwrap_or(title);
            let summary = match (app.is_empty(), from.is_empty()) {
                (true, _) => from,
                (_, true) => app,
                _ => format!("{app} · {from}"),
            };
            let popup = Popup::new(id, summary, text, PopupAction::Notification { local_key, can_reply });
            state.show(key, Popup { icon, ..popup });
        } else {
            state.popups.remove(&key);
        }
        drop(state);
        self.publish();
        Ok(())
    }

    /// The user has dealt with it on the phone.
    pub(crate) fn remove(&self, phone: &str, key: &str) {
        let source = PhoneKey { phone: phone.into(), key: key.into() };
        let mut state = self.state();
        state.end_replies(|entry| entry.source == source);
        // The same words after this are a new message.
        state.handled.retain(|(handled, _)| *handled != source);
        state.popups.remove(&PopupKey::Phone(source));
        drop(state);
        self.publish();
    }

    /// This phone may not show notifications any more, or was paired again. Popups that wait or are on the screen go;
    /// `desktop` also closes one that the desktop shows only after this. The recent list keeps what the phone has sent.
    pub(crate) fn revoke(&self, phone: &str) {
        let mut state = self.state();
        state.popups.retain(|key, _| !matches!(key, PopupKey::Phone(source) if source.phone == phone));
        state.end_replies(|entry| entry.source.phone == phone);
        drop(state);
        self.publish();
    }

    pub(crate) fn forget_phone(&self, phone: &str) {
        self.state().handled.retain(|(source, _)| source.phone != phone);
        self.revoke(phone);
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state();
        state.recent.clear();
        state.popups.retain(|key, _| !matches!(key, PopupKey::Phone(_)));
        drop(state);
        self.publish();
    }

    pub(crate) fn reply(&self, key: &str, text: String) -> Result<(String, Control)> {
        if text.trim().is_empty() || text.len() > TEXT_LIMIT {
            bail!("Enter a reply of up to {TEXT_LIMIT} bytes.");
        }
        let mut state = self.state();
        let Some(entry) = state.recent.iter().find(|entry| entry.recent.key == key) else {
            bail!("That notification is no longer available.");
        };
        let Some(action) = entry.action.clone() else {
            bail!("That notification can no longer be replied to.");
        };
        let PhoneKey { phone, key } = entry.source.clone();
        state.next_reply = state.next_reply.wrapping_add(1);
        Ok((phone, Control::NotifReply { req: state.next_reply, key, action, text: Secret(text) }))
    }

    /// Tell the user that a reply typed into a popup did not go out. There is no window that could show it.
    pub(crate) fn reply_failed(&self, reason: &str) {
        let mut state = self.state();
        let id = state.next_id();
        state.show(PopupKey::Notice(id), Popup::new(id, "Reply not sent".into(), reason.into(), PopupAction::Notice));
        drop(state);
        self.inner.wake.notify_one();
    }

    /// A file from this phone has arrived. Blocking.
    pub(crate) fn file(&self, phone: &str, phone_name: &str, path: PathBuf) {
        let opens = opens_safely(&path);
        let mut state = self.state();
        let id = state.next_id();
        let batch = state.popups.iter().rev().find_map(|(key, popup)| match (key, &popup.action) {
            (PopupKey::Files { phone: owner, .. }, PopupAction::Files { paths, .. })
                if owner == phone && popup.received.elapsed() < FILES_BATCH && paths.len() < FILES_LIMIT =>
            {
                Some((key.clone(), popup.created, paths.clone()))
            }
            _ => None,
        });
        let (key, created, mut paths) =
            batch.unwrap_or_else(|| (PopupKey::Files { phone: phone.into(), first: id }, Instant::now(), Vec::new()));
        paths.push(path);
        let body = format!("Saved in {}", folder_name(paths.last().and_then(|path| path.parent())));
        let summary = match paths.as_slice() {
            [path] => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                format!("{} from {phone_name}", limited_text(&name, 256, false))
            }
            _ => format!("{} files from {phone_name}", paths.len()),
        };
        let opens = opens && paths.len() == 1;
        let popup = Popup::new(id, summary, body, PopupAction::Files { paths, opens });
        let due = (popup.received + FILES_SETTLE).min(popup.received.max(created + FILES_WAIT));
        state.show(key, Popup { created, due, ..popup });
        drop(state);
        self.inner.wake.notify_one();
    }
}

impl State {
    fn next_id(&mut self) -> u64 {
        self.next_id = self.next_id.wrapping_add(1);
        self.next_id
    }

    /// Whether this content differs from the last one with the same key. It is remembered either way.
    fn is_new(&mut self, source: &PhoneKey, title: &str, text: &str) -> bool {
        let mut hash = Sha256::new();
        hash.update((title.len() as u64).to_be_bytes());
        hash.update(title);
        hash.update(text);
        let content = hash.finalize().into();
        if let Some(position) = self.handled.iter().position(|(handled, _)| handled == source)
            && let Some((_, last)) = self.handled.remove(position)
            && last == content
        {
            self.handled.push_front((source.clone(), content));
            return false;
        }
        self.handled.push_front((source.clone(), content));
        self.handled.truncate(HANDLED_LIMIT);
        true
    }

    fn end_replies(&mut self, matches: impl Fn(&Entry) -> bool) {
        for entry in self.recent.iter_mut().filter(|entry| matches(entry)) {
            entry.recent.can_reply = false;
            entry.action = None;
        }
    }

    fn show(&mut self, key: PopupKey, popup: Popup) {
        self.popups.insert(key, popup);
        // Nobody reads this many. The oldest are in the recent list.
        while self.popups.len() > POPUP_LIMIT {
            let oldest = self.popups.iter().min_by_key(|(_, popup)| popup.id).map(|(key, _)| key.clone());
            let Some(oldest) = oldest else { return };
            self.popups.remove(&oldest);
        }
    }

    fn mark_missed(&mut self, popup: &Popup) {
        if let PopupAction::Notification { local_key, .. } = &popup.action
            && let Some(entry) = self.recent.iter_mut().find(|entry| entry.recent.key == *local_key)
        {
            entry.recent.missed = true;
        }
    }
}

/// The end of the path is enough to find it: `Downloads/Linkable`.
fn folder_name(folder: Option<&Path>) -> String {
    let parts: Vec<_> = folder.into_iter().flat_map(Path::components).map(|part| part.as_os_str()).collect();
    let end: PathBuf = parts[parts.len().saturating_sub(2)..].iter().collect();
    end.to_string_lossy().into_owned()
}

fn limited_text(input: &str, bytes: usize, multiline: bool) -> String {
    let mut text = String::new();
    for ch in input.chars() {
        if ch.is_control() && !(multiline && matches!(ch, '\n' | '\t')) {
            continue;
        }
        if text.len() + ch.len_utf8() > bytes {
            break;
        }
        text.push(ch);
    }
    text
}

#[cfg(test)]
mod tests;
