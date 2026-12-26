//! Cuts a terminal byte stream into plain text and complete control sequences.
//!
//! Only seven-bit introducers count. Viewers run in UTF-8, where the bytes 0x80 to 0x9f are parts of
//! characters or garbage and never start a sequence.

/// Longest sequence that is kept until it is complete, and the longest a phone gets (PROTOCOL.md 4.2).
/// Longer ones, mostly images, are passed on in pieces.
pub(super) const MAX_SEQUENCE: usize = 64 * 1024;

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const ENQ: u8 = 0x05;
const CAN: u8 = 0x18;
const SUB: u8 = 0x1a;
const PASTE_END: &[u8] = b"\x1b[201~";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind {
    Escape,
    Csi,
    Osc,
    Dcs,
    /// APC, PM and SOS strings.
    Text,
    /// Ended by CAN or SUB, so terminals ignore it.
    Cancelled,
    /// The three bytes after `CSI M` on the input side.
    Mouse,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Ground,
    /// After ESC and any intermediate bytes.
    Escape,
    Csi,
    String(Kind),
    StringEscape(Kind),
    Mouse {
        remaining: u8,
        continuation: bool,
    },
    Paste {
        matched: usize,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Token<'a> {
    Text(&'a [u8]),
    Bell,
    /// ENQ asks for the answerback string.
    Enquiry,
    Sequence {
        kind: Kind,
        raw: &'a [u8],
        body: &'a [u8],
    },
    /// Cut short by an ESC. That ESC both ends it and starts the next sequence.
    Unfinished(&'a [u8]),
    /// A piece of a string longer than `MAX_SEQUENCE`.
    Long {
        bytes: &'a [u8],
        first: bool,
    },
}

/// Which direction the bytes flow in: programs write other things than keyboards do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    Output,
    Input,
}

pub(super) struct Scanner {
    state: State,
    pending: Vec<u8>,
    long: bool,
    direction: Direction,
    /// Mouse mode 1005 sends coordinates as UTF-8 characters.
    pub(super) utf8_mouse: bool,
}

impl Scanner {
    pub(super) fn new(direction: Direction) -> Self {
        Self { state: State::Ground, pending: Vec::new(), long: false, direction, utf8_mouse: false }
    }

    pub(super) fn pending_len(&self) -> usize {
        self.pending.len()
    }

    /// Inside a string whose beginning was already passed on.
    pub(super) fn in_long(&self) -> bool {
        self.long
    }

    pub(super) fn take_pending(&mut self) -> Vec<u8> {
        if matches!(self.state, State::StringEscape(_)) {
            self.pending.push(ESC);
        }
        self.state = State::Ground;
        self.long = false;
        std::mem::take(&mut self.pending)
    }

    pub(super) fn advance(&mut self, mut bytes: &[u8], mut emit: impl FnMut(Token<'_>)) {
        while !bytes.is_empty() {
            // Every arm either consumes something or changes the state.
            let used = match self.state {
                State::Ground => self.ground(bytes, &mut emit),
                State::Paste { matched } => self.paste(bytes, matched, &mut emit),
                State::String(kind) => self.string(bytes, kind, &mut emit),
                _ => self.step(bytes[0], &mut emit),
            };
            bytes = &bytes[used..];
        }
    }

    fn ground(&mut self, bytes: &[u8], emit: &mut impl FnMut(Token<'_>)) -> usize {
        let output = self.direction == Direction::Output;
        let special = |byte: &u8| *byte == ESC || (output && matches!(*byte, BEL | ENQ));
        let text = bytes.iter().position(special).unwrap_or(bytes.len());
        if text != 0 {
            emit(Token::Text(&bytes[..text]));
        }
        match bytes.get(text) {
            Some(&ESC) => self.begin(),
            Some(&BEL) => emit(Token::Bell),
            Some(_) => emit(Token::Enquiry),
            None => return text,
        }
        text + 1
    }

    fn begin(&mut self) {
        self.pending.push(ESC);
        self.state = State::Escape;
    }

    fn step(&mut self, byte: u8, emit: &mut impl FnMut(Token<'_>)) -> usize {
        match self.state {
            State::StringEscape(kind) if byte == b'\\' => {
                self.push(b"\x1b\\", emit);
                self.complete(kind, 2, emit);
                return 1;
            }
            State::StringEscape(_) => {
                self.interrupt(emit);
                self.begin();
                return 0;
            }
            State::Mouse { remaining, continuation } => {
                self.pending.push(byte);
                if self.utf8_mouse && !continuation && matches!(byte, 0xc2..=0xdf) {
                    self.state = State::Mouse { remaining, continuation: true };
                } else if remaining == 1 {
                    self.complete(Kind::Mouse, 0, emit);
                } else {
                    self.state = State::Mouse { remaining: remaining - 1, continuation: false };
                }
                return 1;
            }
            _ => {}
        }

        match byte {
            ESC => {
                self.interrupt(emit);
                self.begin();
                return 1;
            }
            CAN | SUB => {
                self.push(&[byte], emit);
                self.complete(Kind::Cancelled, 0, emit);
                return 1;
            }
            // The first byte of a character: the escape was a stray one.
            0x80.. if self.state == State::Escape => {
                self.interrupt(emit);
                self.state = State::Ground;
                return 0;
            }
            _ => {}
        }

        let first = self.pending.len() == 1;
        self.push(&[byte], emit);
        match (self.state, byte) {
            (State::Escape, b'[') if first => self.state = State::Csi,
            (State::Escape, b']') if first => self.state = State::String(Kind::Osc),
            (State::Escape, b'P') if first => self.state = State::String(Kind::Dcs),
            (State::Escape, b'_' | b'^' | b'X') if first => self.state = State::String(Kind::Text),
            // Terminals execute controls inside a sequence and go on with it. From a keyboard
            // they are Alt+Enter and the like.
            (State::Escape, 0x00..=0x1f | 0x7f) if self.direction == Direction::Output => {}
            (State::Escape, 0x20..=0x2f) => {}
            (State::Escape, _) => self.complete(Kind::Escape, 0, emit),
            (State::Csi, 0x40..=0x7e) => self.csi_end(emit),
            _ => {}
        }
        1
    }

    fn csi_end(&mut self, emit: &mut impl FnMut(Token<'_>)) {
        let input = self.direction == Direction::Input;
        let paste = input && self.pending == b"\x1b[200~";
        if input && self.pending == b"\x1b[M" {
            self.state = State::Mouse { remaining: 3, continuation: false };
            return;
        }
        self.complete(Kind::Csi, 0, emit);
        if paste {
            self.state = State::Paste { matched: 0 };
        }
    }

    fn string(&mut self, bytes: &[u8], kind: Kind, emit: &mut impl FnMut(Token<'_>)) -> usize {
        let ends = |byte: &u8| matches!(*byte, ESC | CAN | SUB) || (*byte == BEL && kind == Kind::Osc);
        let text = bytes.iter().position(ends).unwrap_or(bytes.len());
        self.push(&bytes[..text], emit);
        match bytes.get(text) {
            Some(&ESC) => self.state = State::StringEscape(kind),
            Some(&BEL) => {
                self.push(&[BEL], emit);
                self.complete(kind, 1, emit);
            }
            Some(&byte) => {
                self.push(&[byte], emit);
                self.complete(Kind::Cancelled, 0, emit);
            }
            None => return text,
        }
        text + 1
    }

    /// Pasted text is never searched for sequences, only for its end.
    fn paste(&mut self, bytes: &[u8], mut matched: usize, emit: &mut impl FnMut(Token<'_>)) -> usize {
        let mut used = 0;
        for &byte in bytes {
            used += 1;
            matched = if byte == PASTE_END[matched] { matched + 1 } else { usize::from(byte == ESC) };
            if matched == PASTE_END.len() {
                break;
            }
        }
        self.state = if matched == PASTE_END.len() { State::Ground } else { State::Paste { matched } };
        emit(Token::Text(&bytes[..used]));
        used
    }

    fn push(&mut self, bytes: &[u8], emit: &mut impl FnMut(Token<'_>)) {
        if !self.long && self.pending.len() + bytes.len() > MAX_SEQUENCE {
            emit(Token::Long { bytes: &self.pending, first: true });
            self.pending.clear();
            self.long = true;
        }
        if !self.long {
            self.pending.extend_from_slice(bytes);
        } else if !bytes.is_empty() {
            emit(Token::Long { bytes, first: false });
        }
    }

    fn complete(&mut self, kind: Kind, terminator: usize, emit: &mut impl FnMut(Token<'_>)) {
        if !self.long {
            let prefix = if kind == Kind::Escape { 1 } else { 2 };
            let end = self.pending.len().saturating_sub(terminator);
            let body = self.pending.get(prefix..end).unwrap_or_default();
            emit(Token::Sequence { kind, raw: &self.pending, body });
        }
        self.pending.clear();
        self.long = false;
        self.state = State::Ground;
    }

    fn interrupt(&mut self, emit: &mut impl FnMut(Token<'_>)) {
        emit(Token::Unfinished(&self.pending));
        self.pending.clear();
        self.long = false;
    }
}
