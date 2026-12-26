//! Made-up states for tests and for the demo mode.

use lk_proto::ipc::{AppState, Direction, Pairing, Phone, Recent, Transfer, TransferState};
use lk_proto::msg::{Perms, TermInfo, TermKind};

/// 2026-12-26 14:02:00 UTC
pub const NOW: u64 = 1_798_293_720_000;
const MINUTE: u64 = 60_000;

pub fn state() -> AppState {
    AppState {
        name: "my-laptop".into(),
        version: lk_proto::APP_VERSION.into(),
        port: lk_proto::DEFAULT_PORT,
        addresses: vec!["192.168.1.5".into()],
        phones: vec![phone("a", "Pixel 8", true)],
        pairing: Pairing::default(),
        ..AppState::default()
    }
}

pub fn phone(id: &str, name: &str, online: bool) -> Phone {
    Phone {
        id: id.repeat(64),
        name: name.into(),
        online,
        unsaved: false,
        last_seen: Some(NOW - 290 * MINUTE),
        address: Some("192.168.1.20".into()),
        perms: Perms::default(),
    }
}

pub fn term(id: &str, title: &str, kind: TermKind) -> TermInfo {
    let (folder, program) = title.split_once(" · ").unwrap_or((title, "bash"));
    TermInfo {
        id: id.into(),
        title: title.into(),
        cwd: format!("/home/me/{folder}"),
        program: program.into(),
        kind,
        created: NOW - 60 * MINUTE,
        cols: 160,
        rows: 45,
        pc_open: false,
        busy: false,
        attention: false,
        dark: Some(true),
    }
}

pub fn transfer(id: &str, name: &str, dir: Direction, state: TransferState) -> Transfer {
    Transfer {
        id: id.into(),
        phone: "a".repeat(64),
        dir,
        name: name.into(),
        size: Some(48_000_000),
        done: if state == TransferState::Done { 48_000_000 } else { 0 },
        state,
        error: None,
        path: Some(format!("/home/me/Downloads/Linkable/{name}")),
        opens: dir == Direction::ToPc && state == TransferState::Done,
        time: NOW,
    }
}

pub fn recent(key: &str, app: &str, title: &str, text: &str) -> Recent {
    Recent {
        key: key.into(),
        chat: format!("{app}/{title}"),
        app: app.into(),
        title: title.into(),
        text: text.into(),
        time: NOW,
        missed: false,
        can_reply: true,
        icon_path: None,
        phone: "a".repeat(64),
    }
}
