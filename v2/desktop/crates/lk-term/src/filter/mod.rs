//! What may pass between a program, its viewers and their terminals.
//!
//! A terminal answers some sequences by "typing" a reply. With several viewers that would produce
//! several replies, or none when no window is open, so the host answers from its own model and no
//! viewer ever sees the question.

mod answer;
mod color;
mod csi;
mod input;
mod notice;
mod query;
mod scanner;
#[cfg(test)]
mod tests;

pub(crate) use color::{ColorReply, Colors};
pub(crate) use input::{InputEvent, InputFilter, Reply};
pub(crate) use notice::Notice;
pub(crate) use query::Query;

use notice::Notices;
use scanner::{Direction, Kind, Scanner, Token};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum OutputEvent {
    /// For the model and every viewer. Always ends between two characters or sequences.
    Bytes(Vec<u8>),
    /// Only for the PC terminal: a clipboard write, or a piece of a sequence that is too long for the
    /// others, such as an image. `first` starts a new one.
    PcOnly {
        bytes: Vec<u8>,
        first: bool,
    },
    Query(Query),
    Notice(Notice),
}

pub(crate) struct OutputFilter {
    scanner: Scanner,
    notices: Notices,
    /// The beginning of a character whose last bytes have not been read yet.
    partial: Vec<u8>,
    /// The last bytes passed on were an unfinished sequence, which the next ESC was going to end.
    unfinished: bool,
}

impl Default for OutputFilter {
    fn default() -> Self {
        Self {
            scanner: Scanner::new(Direction::Output),
            notices: Notices::default(),
            partial: Vec::new(),
            unfinished: false,
        }
    }
}

impl OutputFilter {
    pub(crate) fn advance(&mut self, bytes: &[u8]) -> Vec<OutputEvent> {
        let joined;
        let mut input = bytes;
        if !self.partial.is_empty() {
            joined = [self.partial.as_slice(), bytes].concat();
            self.partial.clear();
            input = &joined;
        }
        let (input, partial) = input.split_at(input.len() - incomplete_character(input));
        self.partial.extend_from_slice(partial);

        let mut out = Events { list: Vec::new(), unfinished: self.unfinished };
        let notices = &mut self.notices;
        self.scanner.advance(input, |token| match token {
            Token::Text(bytes) => out.bytes(bytes),
            Token::Bell => {
                out.bytes(b"\x07");
                out.list.push(OutputEvent::Notice(Notice::Bell));
            }
            Token::Enquiry => {}
            Token::Long { bytes, first } => out.pc_only(bytes, first),
            Token::Unfinished(bytes) => {
                out.bytes(bytes);
                out.unfinished = true;
            }
            Token::Sequence { kind, raw, body } => sequence(&mut out, notices, kind, raw, body),
        });
        self.unfinished = out.unfinished;
        out.list
    }

    /// The program is gone: pass on what it left unfinished.
    pub(crate) fn finish(&mut self) -> Vec<OutputEvent> {
        let mut pending = self.scanner.take_pending();
        pending.append(&mut self.partial);
        if pending.is_empty() { Vec::new() } else { vec![OutputEvent::Bytes(pending)] }
    }

    /// Between the pieces of a long sequence. A viewer that starts here must skip the rest of it.
    pub(crate) fn is_inside_sequence(&self) -> bool {
        self.scanner.in_long()
    }
}

fn sequence(out: &mut Events, notices: &mut Notices, kind: Kind, raw: &[u8], body: &[u8]) {
    if kind == Kind::Osc {
        if let Some(notice) = notices.osc(body) {
            out.bytes(raw);
            out.list.push(OutputEvent::Notice(notice));
            return;
        }
        if query::osc(out, raw, body) {
            return;
        }
        if body.starts_with(b"52;") || body.starts_with(b"5522;") {
            return out.pc_only(raw, true);
        }
    }
    let query = match kind {
        Kind::Escape if body == b"Z" => Some(Query::PrimaryAttributes),
        Kind::Csi => query::csi(body),
        Kind::Dcs => query::dcs(body),
        _ => None,
    };
    let Some(query) = query else { return out.bytes(raw) };
    if kind == Kind::Csi {
        // Controls inside a sequence are executed before it, so they are not part of the question.
        let controls: Vec<u8> = body.iter().copied().filter(|&byte| byte < 0x20).collect();
        out.bytes(&controls);
    }
    out.query(query);
}

struct Events {
    list: Vec<OutputEvent>,
    unfinished: bool,
}

impl Events {
    fn bytes(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        self.unfinished = false;
        if let Some(OutputEvent::Bytes(last)) = self.list.last_mut() {
            last.extend_from_slice(bytes);
        } else {
            self.list.push(OutputEvent::Bytes(bytes.to_vec()));
        }
    }

    fn pc_only(&mut self, bytes: &[u8], starts: bool) {
        self.unfinished = false;
        match self.list.last_mut() {
            Some(OutputEvent::PcOnly { bytes: last, .. }) if !starts => last.extend_from_slice(bytes),
            _ => self.list.push(OutputEvent::PcOnly { bytes: bytes.to_vec(), first: starts }),
        }
    }

    /// Something was left out here that would have ended an unfinished sequence. CAN ends it too.
    fn removed(&mut self) {
        if std::mem::take(&mut self.unfinished) {
            self.bytes(b"\x18");
        }
    }

    fn query(&mut self, query: Query) {
        self.removed();
        self.list.push(OutputEvent::Query(query));
    }
}

/// How many bytes at the end begin a UTF-8 character that continues in the next read.
fn incomplete_character(bytes: &[u8]) -> usize {
    for back in 1..=bytes.len().min(3) {
        let needed = match bytes[bytes.len() - back] {
            0x80..=0xbf => continue,
            0xc2..=0xdf => 2,
            0xe0..=0xef => 3,
            0xf0..=0xf4 => 4,
            _ => 0,
        };
        return if needed > back { back } else { 0 };
    }
    0
}
