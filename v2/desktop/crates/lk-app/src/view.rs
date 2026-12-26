//! From `AppState` to what is on the screen. Pure functions, so every rule here has a test.

use crate::format::{self, Clock};
use crate::rates::Rates;
use crate::strings;
use crate::text::{self, LINE};
use lk_proto::ipc::{AppState, Direction, Phone, Recent, Transfer, TransferState};
use lk_proto::msg::{Perms, TermInfo, TermKind};
use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::PathBuf;

const MAX_FILES: usize = 20;
const MAX_RECENT: usize = 100;

#[derive(Debug, Clone, PartialEq)]
pub struct PhoneItem {
    pub id: String,
    pub name: String,
    pub status: String,
    pub online: bool,
    pub perms: Perms,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TermItem {
    pub id: String,
    pub name: String,
    pub status: &'static str,
    pub needs_you: bool,
    pub can_open: bool,
    /// What the question before ending it says.
    pub end_text: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Bar {
    Part(f64),
    /// The size is not known.
    Moving,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Resend {
    pub phone: String,
    pub path: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileItem {
    pub id: String,
    pub name: String,
    pub incoming: bool,
    pub state: TransferState,
    pub detail: String,
    pub bar: Option<Bar>,
    pub can_cancel: bool,
    pub path: Option<PathBuf>,
    pub opens: bool,
    pub retry: Option<Resend>,
}

#[derive(Clone, PartialEq)]
pub struct RecentItem {
    pub id: String,
    pub key: String,
    pub heading: String,
    pub text: String,
    /// How many lines each paragraph of `text` may take; all together at most three.
    pub lines_each: i32,
    pub when: String,
    pub can_reply: bool,
    pub icon: Option<PathBuf>,
}

pub fn phones(state: &AppState, clock: &Clock) -> Vec<PhoneItem> {
    state
        .phones
        .iter()
        .map(|phone| PhoneItem {
            id: phone.id.clone(),
            name: phone_name(phone),
            status: phone_status(phone, clock),
            online: phone.online,
            perms: phone.perms,
        })
        .collect()
}

pub fn phone_name(phone: &Phone) -> String {
    text::name_or(&phone.name, strings::PHONE)
}

fn phone_status(phone: &Phone, clock: &Clock) -> String {
    match phone.last_seen {
        _ if phone.unsaved => strings::REMOVE_UNSAVED.into(),
        _ if phone.online => strings::CONNECTED.into(),
        Some(seen) if seen > 0 => strings::last_seen(&clock.day_and_moment(seen)),
        _ => strings::NOT_CONNECTED_YET.into(),
    }
}

fn name_of(state: &AppState, id: &str) -> String {
    state.phones.iter().find(|phone| phone.id == id).map_or_else(|| strings::A_PHONE.into(), phone_name)
}

pub fn terms(state: &AppState) -> Vec<TermItem> {
    let mut sorted: Vec<&TermInfo> = state.terms.iter().filter(|term| lk_proto::paths::is_term_id(&term.id)).collect();
    // Oldest first, like the tabs on the phone: a new terminal does not move the others.
    sorted.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
    sorted
        .into_iter()
        .map(|term| TermItem {
            id: term.id.clone(),
            name: term_name(term),
            status: term_status(term),
            needs_you: term.attention,
            can_open: !term.pc_open,
            end_text: end_text(term),
        })
        .collect()
}

fn term_name(term: &TermInfo) -> String {
    text::name_or(&term.title, &term.id)
}

fn term_status(term: &TermInfo) -> &'static str {
    match term.kind {
        _ if term.attention => strings::NEEDS_YOU,
        // A quiet AI tool waits for its next task; any other quiet program still works.
        TermKind::Shell | TermKind::Ai if !term.busy => strings::READY,
        _ => strings::RUNNING,
    }
}

/// `claude in Linkable-v2 will be stopped.` The names are the ones the row shows.
fn end_text(term: &TermInfo) -> String {
    let title = term_name(term);
    if let Some((folder, program)) = title.rsplit_once(" · ") {
        return strings::end_text(program, folder);
    }
    let folder = term.cwd.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    strings::end_text(&text::name_or(&term.program, strings::PROGRAM), &text::name_or(folder, "/"))
}

fn is_running(state: TransferState) -> bool {
    matches!(state, TransferState::Active | TransferState::Waiting)
}

pub fn has_active(state: &AppState) -> bool {
    state.transfers.iter().any(|transfer| transfer.state == TransferState::Active)
}

pub fn has_finished(state: &AppState) -> bool {
    state.transfers.iter().any(|transfer| !is_running(transfer.state))
}

/// Progress of the transfers whose speed should be measured.
pub fn active(state: &AppState) -> impl Iterator<Item = (&str, u64)> {
    state.transfers.iter().filter(|t| t.state == TransferState::Active).map(|t| (t.id.as_str(), t.done))
}

pub fn files(state: &AppState, clock: &Clock, rates: &Rates) -> Vec<FileItem> {
    let mut shown: Vec<&Transfer> = state.transfers.iter().collect();
    // When there are more than fit, what is still moving matters most.
    shown.sort_by_key(|transfer| {
        let rank = match transfer.state {
            TransferState::Active => 0,
            TransferState::Waiting => 1,
            _ => 2,
        };
        (rank, Reverse(transfer.time))
    });
    shown.truncate(MAX_FILES);
    shown.sort_by_key(|transfer| Reverse(transfer.time));
    shown.into_iter().map(|transfer| file(state, transfer, clock, rates)).collect()
}

fn file(state: &AppState, transfer: &Transfer, clock: &Clock, rates: &Rates) -> FileItem {
    let incoming = transfer.dir == Direction::ToPc;
    let running = is_running(transfer.state);
    let detail = match transfer.state {
        TransferState::Active => progress_text(transfer, rates.per_second(&transfer.id)),
        TransferState::Waiting => {
            let online = state.phones.iter().any(|phone| phone.id == transfer.phone && phone.online);
            if online { strings::WAITING.into() } else { strings::CONTINUES.into() }
        }
        TransferState::Done if incoming => {
            strings::from_phone(&name_of(state, &transfer.phone), &clock.moment(transfer.time))
        }
        TransferState::Done => strings::to_phone(&name_of(state, &transfer.phone), &clock.moment(transfer.time)),
        TransferState::Cancelled => strings::CANCELLED.into(),
        TransferState::Failed => {
            let reason = text::sentence(transfer.error.as_deref().unwrap_or_default());
            let fallback = if incoming { strings::COULD_NOT_RECEIVE_FILE } else { strings::COULD_NOT_SEND_FILE };
            if reason.is_empty() { fallback.into() } else { reason }
        }
    };
    let bar =
        (transfer.state == TransferState::Active || (running && transfer.done > 0)).then(|| match transfer.size {
            Some(size) if size > 0 => Bar::Part((transfer.done as f64 / size as f64).clamp(0.0, 1.0)),
            Some(_) => Bar::Part(1.0),
            None => Bar::Moving,
        });
    let path = transfer.path.as_ref().filter(|path| path.starts_with('/'));
    let received = path.filter(|_| incoming && transfer.state == TransferState::Done);
    FileItem {
        id: transfer.id.clone(),
        name: text::name_or(&transfer.name, "file"),
        incoming,
        state: transfer.state,
        detail,
        bar,
        can_cancel: running,
        path: received.map(PathBuf::from),
        opens: received.is_some() && transfer.opens,
        retry: path
            .filter(|_| !incoming && transfer.state == TransferState::Failed)
            .map(|path| Resend { phone: transfer.phone.clone(), path: path.clone() }),
    }
}

/// `12 of 48 MB · 11 MB/s · 4 s left`
fn progress_text(transfer: &Transfer, rate: Option<u64>) -> String {
    let mut text = match transfer.size {
        Some(size) => format::part_of(transfer.done, size),
        None => format::size(transfer.done),
    };
    if let Some(rate) = rate {
        text.push_str(&format!(" · {}/s", format::size(rate)));
        if let Some(size) = transfer.size.filter(|size| *size > transfer.done) {
            text.push_str(&format!(" · {}", format::time_left((size - transfer.done).div_ceil(rate))));
        }
    }
    text
}

pub fn recent(state: &AppState, clock: &Clock) -> Vec<RecentItem> {
    let mut shown: Vec<&Recent> = state.recent.iter().collect();
    shown.sort_by_key(|item| Reverse(item.time));
    shown.truncate(MAX_RECENT);
    // The contract does not say that a key is there only once, so the time belongs to the id. Counting the rest
    // from the oldest keeps ids stable when a new one arrives.
    let mut seen: HashMap<(u64, &str), usize> = HashMap::new();
    let mut items: Vec<RecentItem> = shown
        .into_iter()
        .rev()
        .map(|item| {
            let count = seen.entry((item.time, &item.key)).or_default();
            *count += 1;
            let (text, lines_each) = preview(&item.text);
            RecentItem {
                id: format!("{}:{count}:{}", item.time, item.key),
                key: item.key.clone(),
                heading: text::heading(&item.app, &item.title),
                text,
                lines_each,
                when: when(item, clock),
                can_reply: item.can_reply,
                icon: item.icon_path.as_ref().filter(|path| path.starts_with('/')).map(PathBuf::from),
            }
        })
        .collect();
    items.reverse();
    items
}

/// The message in at most three lines. Several messages arrive as several paragraphs; the beginning of each says more
/// than all of the first one.
fn preview(raw: &str) -> (String, i32) {
    let clean = text::block(raw, text::PREVIEW);
    let mut paragraphs = clean.lines().map(str::trim).filter(|line| !line.is_empty());
    let shown: Vec<&str> = paragraphs.by_ref().take(3).collect();
    let mut text = shown.join("\n");
    if paragraphs.next().is_some() {
        text.push_str(" …");
    }
    (text, if shown.len() > 1 { 1 } else { 3 })
}

fn when(item: &Recent, clock: &Clock) -> String {
    let moment = clock.moment(item.time);
    if item.missed {
        return format!("{} · {moment}", strings::MISSED);
    }
    let mut chars = moment.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// Who gets files when the user did not say so.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    NoPhone,
    /// Files is switched off for the only phone.
    Off(String),
    One(PhoneItem),
    Ask(Vec<PhoneItem>),
}

pub fn target(state: &AppState, clock: &Clock) -> Target {
    let all = phones(state, clock);
    let mut allowed: Vec<PhoneItem> = all.iter().filter(|phone| phone.perms.files).cloned().collect();
    match (all.first(), allowed.len()) {
        (None, _) => Target::NoPhone,
        (Some(first), 0) => Target::Off(first.name.clone()),
        (_, 1) => Target::One(allowed.remove(0)),
        _ => Target::Ask(allowed),
    }
}

/// What a screen reader says when something happens that nobody is looking at.
pub fn announcements(old: &AppState, new: &AppState) -> Vec<String> {
    let before: HashMap<&str, &TermInfo> = old.terms.iter().map(|term| (term.id.as_str(), term)).collect();
    new.terms
        .iter()
        .filter_map(|term| match before.get(term.id.as_str()) {
            Some(known) if term.attention && !known.attention => Some(strings::terminal_needs_you(&term_name(term))),
            Some(_) => None,
            None => Some(strings::terminal_shared(&term_name(term))),
        })
        .collect()
}

/// The PC's own name as other devices see it.
pub fn pc_name(state: &AppState) -> String {
    text::line(&state.name, LINE)
}

#[cfg(test)]
#[path = "view_tests.rs"]
mod tests;
