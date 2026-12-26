use super::*;
use crate::fixtures::{self, NOW};
use std::time::{Duration, Instant};

fn clock() -> Clock {
    Clock::utc(NOW)
}

#[test]
fn phone_states() {
    let mut state = fixtures::state();
    state.phones.push(fixtures::phone("b", "Old\nphone\u{202e}", false));
    state.phones.push(Phone { last_seen: None, ..fixtures::phone("c", "", false) });
    state.phones.push(Phone { unsaved: true, ..fixtures::phone("d", "Removed phone", false) });
    let shown: Vec<_> = phones(&state, &clock()).into_iter().map(|p| (p.name, p.status)).collect();
    let expected = [
        ("Pixel 8", "Connected"),
        ("Old phone", "Last seen today 09:12"),
        ("Phone", "Not connected yet"),
        ("Removed phone", "Couldn't be removed yet. Trying again."),
    ];
    assert_eq!(shown, expected.map(|(a, b)| (a.to_owned(), b.to_owned())));
}

#[test]
fn terminal_states() {
    let mut state = fixtures::state();
    let base = fixtures::term("aaaa", "api · cargo", TermKind::Program);
    state.terms = vec![
        TermInfo { id: "new1".into(), created: NOW, pc_open: true, kind: TermKind::Shell, ..base.clone() },
        TermInfo { attention: true, busy: true, ..base.clone() },
        TermInfo { id: "bbbb".into(), ..base.clone() },
        TermInfo { id: "cccc".into(), kind: TermKind::Ai, ..base.clone() },
        TermInfo { id: "dddd".into(), kind: TermKind::Ai, busy: true, ..base.clone() },
        TermInfo { id: "../../x".into(), ..base },
    ];
    let shown: Vec<_> = terms(&state).into_iter().map(|t| (t.id, t.status, t.needs_you, t.can_open)).collect();
    let expected = [
        ("aaaa", "Needs you", true, true),
        ("bbbb", "Running", false, true),
        ("cccc", "Ready", false, true),
        ("dddd", "Running", false, true),
        ("new1", "Ready", false, false),
    ];
    assert_eq!(shown, expected.map(|(id, status, dot, open)| (id.to_owned(), status, dot, open)));
}

#[test]
fn ending_names_program_and_folder() {
    let claude = fixtures::term("aaaa", "Linkable-v2 · claude", TermKind::Ai);
    assert_eq!(end_text(&claude), "claude in Linkable-v2 will be stopped.");
    let plain = TermInfo { title: "notes".into(), cwd: "/home/me/notes/".into(), program: "vim".into(), ..claude };
    assert_eq!(end_text(&plain), "vim in notes will be stopped.");
    let odd = TermInfo { title: String::new(), cwd: "/".into(), program: "\n".into(), ..plain };
    assert_eq!(end_text(&odd), "The program in / will be stopped.");
}

fn one_file(transfer: Transfer) -> FileItem {
    let mut state = fixtures::state();
    state.transfers = vec![transfer];
    files(&state, &clock(), &Rates::default()).remove(0)
}

#[test]
fn finished_files() {
    let received = one_file(fixtures::transfer("1", "a.jpg", Direction::ToPc, TransferState::Done));
    assert_eq!(received.detail, "From Pixel 8 · 14:02");
    assert_eq!(received.path.as_deref().and_then(|p| p.to_str()), Some("/home/me/Downloads/Linkable/a.jpg"));
    assert!(received.opens);
    assert!(received.bar.is_none() && !received.can_cancel && received.retry.is_none());

    let sent = one_file(fixtures::transfer("1", "a.jpg", Direction::ToPhone, TransferState::Done));
    assert_eq!((sent.detail.as_str(), sent.path, sent.opens), ("To Pixel 8 · 14:02", None, false));
}

#[test]
fn failed_files_can_be_sent_again() {
    let base = fixtures::transfer("1", "a.jpg", Direction::ToPhone, TransferState::Failed);
    let failed = one_file(Transfer { error: Some("Not enough space on Pixel 8".into()), ..base.clone() });
    assert_eq!(failed.detail, "Not enough space on Pixel 8.");
    assert_eq!(failed.retry.map(|r| r.phone), Some("a".repeat(64)));
    let without_path = one_file(Transfer { path: None, ..base.clone() });
    assert_eq!((without_path.detail.as_str(), without_path.retry), ("Couldn't send this file.", None));
    let incoming = one_file(Transfer { dir: Direction::ToPc, ..base });
    assert_eq!((incoming.detail.as_str(), incoming.retry), ("Couldn't receive this file.", None));
}

#[test]
fn running_files() {
    let base = fixtures::transfer("1", "a.jpg", Direction::ToPhone, TransferState::Active);
    let mut state = fixtures::state();
    state.transfers = vec![Transfer { done: 12_000_000, ..base.clone() }];
    let mut rates = Rates::default();
    let start = Instant::now();
    rates.observe([("1", 1_000_000)].into_iter(), start);
    rates.observe([("1", 12_000_000)].into_iter(), start + Duration::from_secs(1));
    let item = files(&state, &clock(), &rates).remove(0);
    assert_eq!(item.detail, "12 of 48 MB · 11 MB/s · 4 s left");
    assert_eq!(item.bar, Some(Bar::Part(0.25)));
    assert!(item.can_cancel);

    let unknown = one_file(Transfer { size: None, done: 5_000_000, ..base.clone() });
    assert_eq!((unknown.detail.as_str(), unknown.bar), ("5 MB", Some(Bar::Moving)));
    let empty = one_file(Transfer { size: Some(0), ..base.clone() });
    assert_eq!(empty.bar, Some(Bar::Part(1.0)));
    let queued = one_file(Transfer { state: TransferState::Waiting, ..base.clone() });
    assert_eq!((queued.detail.as_str(), queued.bar), ("Waiting", None));
    let orphan = one_file(Transfer { state: TransferState::Waiting, phone: "gone".into(), done: 1, ..base });
    assert_eq!(orphan.detail, "Continues when connected");
    assert!(orphan.bar.is_some());
}

#[test]
fn at_most_twenty_files_and_running_ones_stay_visible() {
    let mut state = fixtures::state();
    state.transfers = (0..50)
        .map(|n| Transfer {
            id: n.to_string(),
            time: NOW + n,
            ..fixtures::transfer("", "a", Direction::ToPc, TransferState::Done)
        })
        .collect();
    state.transfers[0].state = TransferState::Active;
    let shown = files(&state, &clock(), &Rates::default());
    assert_eq!(shown.len(), 20);
    assert_eq!((shown[0].id.as_str(), shown[19].id.as_str()), ("49", "0"));
    assert!(has_active(&state) && has_finished(&state));
}

#[test]
fn recent_is_newest_first_with_stable_ids() {
    let mut state = fixtures::state();
    let base = fixtures::recent("k", "WhatsApp", "Mom", "Are you home?");
    state.recent = vec![Recent { time: NOW - 1000, missed: true, ..base.clone() }, base.clone()];
    let before = recent(&state, &clock());
    assert_eq!(before[0].when, "14:02");
    assert_eq!(before[1].when, "Missed · 14:01");
    state.recent.push(Recent { time: NOW + 1000, ..base.clone() });
    let after = recent(&state, &clock());
    assert_eq!(after[1..].iter().map(|i| &i.id).collect::<Vec<_>>(), before.iter().map(|i| &i.id).collect::<Vec<_>>());
    state.recent = vec![Recent { time: NOW - 86_400_000, ..base }];
    assert_eq!(recent(&state, &clock())[0].when, "Yesterday 14:02");
}

#[test]
fn notification_text_is_bounded_and_not_in_debug_output() {
    let mut state = fixtures::state();
    state.recent = vec![fixtures::recent("k", &"A".repeat(5000), "<b>x</b>\n", &"é".repeat(100_000))];
    let item = recent(&state, &clock()).remove(0);
    assert!(item.heading.chars().count() < 260 && item.heading.ends_with(" · <b>x</b>"));
    assert_eq!(item.text.chars().count(), text::PREVIEW + 1);
}

#[test]
fn a_message_takes_three_lines_at_most() {
    assert_eq!(preview("one long message"), ("one long message".into(), 3));
    assert_eq!(preview("Anna: hi\n\nBob: hello\n"), ("Anna: hi\nBob: hello".into(), 1));
    assert_eq!(preview("a\nb\nc\nd"), ("a\nb\nc …".into(), 1));
    assert_eq!(preview("\u{202e}"), (String::new(), 3));
}

#[test]
fn who_gets_files() {
    let mut state = fixtures::state();
    assert!(matches!(target(&state, &clock()), Target::One(phone) if phone.name == "Pixel 8"));
    state.phones.push(fixtures::phone("b", "Old phone", false));
    assert!(matches!(target(&state, &clock()), Target::Ask(phones) if phones.len() == 2));
    state.phones[0].perms.files = false;
    assert!(matches!(target(&state, &clock()), Target::One(phone) if phone.name == "Old phone"));
    state.phones[1].perms.files = false;
    assert_eq!(target(&state, &clock()), Target::Off("Pixel 8".into()));
    state.phones.clear();
    assert_eq!(target(&state, &clock()), Target::NoPhone);
}

#[test]
fn only_news_is_announced() {
    let mut old = fixtures::state();
    old.terms = vec![fixtures::term("aaaa", "api · cargo", TermKind::Program)];
    let mut new = old.clone();
    assert!(announcements(&old, &new).is_empty());
    new.terms[0].attention = true;
    new.terms.push(fixtures::term("bbbb", "docs · bash", TermKind::Shell));
    assert_eq!(announcements(&old, &new), ["api · cargo needs you", "docs · bash is shared"]);
    assert!(announcements(&new, &new).is_empty());
}
