//! Sorts what the PC terminal sends: what the user typed, what it reports by itself, and its replies.
//!
//! Only typing may take the size away from the phone, so reports and replies must be told apart from it.

use super::color::{ColorReply, FOREGROUND, parse_rgb};
use super::csi::{Csi, decimal};
use super::scanner::{Direction, Kind, Scanner, Token};
use std::time::Duration;

/// How long an ESC may be the start of something longer before it counts as the Esc key.
const KEY_WAIT: Duration = Duration::from_millis(20);
/// Terminals send a sequence in one piece, but a slow network can cut it anywhere.
const SEQUENCE_WAIT: Duration = Duration::from_secs(1);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InputEvent {
    Typed(Vec<u8>),
    /// For the program, but not typed by anybody: focus and colour scheme changes.
    Report(Vec<u8>),
    /// `active`: a click or the wheel, not just movement.
    Mouse {
        bytes: Vec<u8>,
        active: bool,
    },
    Color(ColorReply),
    Reply(Reply),
}

/// Replies to our own questions. All others are dropped: the host has already answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Attributes,
    Cursor { row: u16, column: u16 },
    Keyboard,
}

pub(crate) struct InputFilter {
    scanner: Scanner,
    /// A cursor report looks exactly like a modified F3 key, so it counts only while one is due.
    cursors_due: usize,
}

impl Default for InputFilter {
    fn default() -> Self {
        Self { scanner: Scanner::new(Direction::Input), cursors_due: 0 }
    }
}

impl InputFilter {
    /// The terminal was asked for the position of its cursor.
    pub(crate) fn expect_cursor(&mut self) {
        self.cursors_due += 1;
    }

    /// It took too long.
    pub(crate) fn forget_cursors(&mut self) {
        self.cursors_due = 0;
    }

    pub(crate) fn advance(&mut self, bytes: &[u8]) -> Vec<InputEvent> {
        let mut events = Vec::new();
        let utf8_mouse = self.scanner.utf8_mouse;
        let cursors_due = &mut self.cursors_due;
        self.scanner.advance(bytes, |token| match token {
            Token::Text(bytes) => typed(&mut events, bytes),
            Token::Unfinished(raw) if !is_reply_start(raw) => typed(&mut events, raw),
            Token::Sequence { kind: Kind::Csi, raw, body } => csi(&mut events, raw, body, cursors_due),
            Token::Sequence { kind: Kind::Osc, body, .. } => osc(&mut events, body),
            Token::Sequence { kind: Kind::Mouse, raw, body } => mouse(&mut events, raw, &body[1..], utf8_mouse),
            Token::Sequence { kind: Kind::Escape, raw, .. } => typed(&mut events, raw),
            Token::Sequence { kind: Kind::Cancelled, raw, .. } if !is_reply_start(raw) => typed(&mut events, raw),
            _ => {}
        });
        events
    }

    /// How long to wait for the rest of an unfinished sequence before calling `flush`.
    pub(crate) fn wait(&self) -> Option<Duration> {
        match self.scanner.pending_len() {
            0 => None,
            1 | 2 => Some(KEY_WAIT),
            _ => Some(SEQUENCE_WAIT),
        }
    }

    /// Nothing more came: take what is there as keys.
    pub(crate) fn flush(&mut self) -> Vec<InputEvent> {
        let raw = self.scanner.take_pending();
        if raw.is_empty() || is_reply_start(&raw) { Vec::new() } else { vec![InputEvent::Typed(raw)] }
    }

    pub(crate) fn set_utf8_mouse(&mut self, enabled: bool) {
        self.scanner.utf8_mouse = enabled;
    }
}

fn typed(events: &mut Vec<InputEvent>, bytes: &[u8]) {
    if bytes.is_empty() {
        return;
    }
    if let Some(InputEvent::Typed(last)) = events.last_mut() {
        last.extend_from_slice(bytes);
    } else {
        events.push(InputEvent::Typed(bytes.to_vec()));
    }
}

/// Alt with `]`, `P`, `_`, `^` or `X` starts like a reply but is only two bytes long.
fn is_reply_start(raw: &[u8]) -> bool {
    matches!(raw, [0x1b, b']' | b'P' | b'_' | b'^' | b'X', _, ..]) || raw.starts_with(b"\x1b[M")
}

fn csi(events: &mut Vec<InputEvent>, raw: &[u8], body: &[u8], cursors_due: &mut usize) {
    let Some(csi) = Csi::parse(body) else { return typed(events, raw) };
    let numbers = csi.numbers();
    let Some(numbers) = numbers.as_deref() else {
        // Keys of the kitty protocol have sub-parameters.
        return typed(events, raw);
    };
    let pointer = |button: u16, release: bool| InputEvent::Mouse {
        bytes: raw.to_vec(),
        active: !release && is_active(u32::from(button)),
    };
    match (csi.command(), numbers) {
        ((None, b"", b'I' | b'O'), []) | ((Some(b'?'), b"", b'n'), [997, _]) => {
            events.push(InputEvent::Report(raw.to_vec()));
        }
        ((Some(b'<'), b"", kind @ (b'M' | b'm')), &[button, _, _]) => events.push(pointer(button, kind == b'm')),
        ((None, b"", b'M'), &[button, _, _]) if button >= 32 => events.push(pointer(button - 32, false)),

        ((None, b"", b'R'), &[row, column]) if *cursors_due > 0 => {
            *cursors_due -= 1;
            events.push(InputEvent::Reply(Reply::Cursor { row, column }));
        }
        ((None, b"", b'R'), [1, 2..=16]) => typed(events, raw),
        ((Some(b'?'), b"", b'c'), [_, ..]) => events.push(InputEvent::Reply(Reply::Attributes)),
        ((Some(b'?'), b"", b'u'), [_]) => events.push(InputEvent::Reply(Reply::Keyboard)),
        (command, numbers) if is_reply(command, numbers) => {}
        _ => typed(events, raw),
    }
}

fn is_reply(command: (Option<u8>, &[u8], u8), numbers: &[u16]) -> bool {
    matches!(
        (command, numbers),
        ((None, b"", b'R'), [_, _])
            | ((Some(b'?'), b"", b'R'), [_, _] | [_, _, _])
            | ((Some(b'>'), b"", b'c'), [_, ..])
            | ((None | Some(b'?'), b"", b'n'), [_, ..])
            | ((None | Some(b'?'), b"$", b'y'), [_, _])
            | ((Some(b'>'), b"", b'm'), [_, _])
            | ((None, b"", b't'), [1 | 2] | [3..=6 | 8 | 9, _, _])
            | ((None, b"", b'x'), [2 | 3, ..])
            | ((None, b"\"", b'w'), [_, _, _, _, _])
            | ((None, b"*", b'{'), [_])
            | ((None, b"&", b'w'), _)
            | ((Some(b'?'), b"", b'S'), [_, _, ..])
    )
}

/// `CSI M` and three characters: button, column, row, each plus 32.
fn mouse(events: &mut Vec<InputEvent>, raw: &[u8], coordinates: &[u8], utf8: bool) {
    let button = if utf8 {
        String::from_utf8_lossy(coordinates).chars().next().map(u32::from)
    } else {
        coordinates.first().copied().map(u32::from)
    };
    if let Some(button) = button.and_then(|button| button.checked_sub(32)) {
        events.push(InputEvent::Mouse { bytes: raw.to_vec(), active: is_active(button) });
    }
}

/// Bit 5 means movement. Button 3 is "released", unless a higher bit makes it a wheel or extra button.
fn is_active(button: u32) -> bool {
    let movement = button & 32 != 0;
    let release = button & 3 == 3 && button & (64 | 128) == 0;
    !movement && !release
}

fn osc(events: &mut Vec<InputEvent>, body: &[u8]) {
    let mut fields = body.split(|&byte| byte == b';');
    let Some(code) = fields.next().and_then(decimal) else { return };
    let mut color = |index: u16, value: &[u8]| {
        if let Some(rgb) = parse_rgb(value) {
            events.push(InputEvent::Color(ColorReply { index, rgb }));
        }
    };
    match code {
        4 => {
            while let (Some(index), Some(value)) = (fields.next(), fields.next()) {
                if let Some(index) = decimal(index).filter(|&index| index < FOREGROUND) {
                    color(index, value);
                }
            }
        }
        10..=12 => {
            for (code, value) in (code..=12).zip(fields) {
                color(code - 10 + FOREGROUND, value);
            }
        }
        _ => {}
    }
}
