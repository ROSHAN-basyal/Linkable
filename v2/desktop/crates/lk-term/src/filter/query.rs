//! Finds the sequences that make a terminal answer.

use super::Events;
use super::color::{BACKGROUND, CURSOR, FOREGROUND};
use super::csi::{Csi, decimal};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Query {
    PrimaryAttributes,
    SecondaryAttributes,
    TertiaryAttributes,
    DeviceStatus {
        private: bool,
        code: u16,
    },
    Mode {
        private: bool,
        number: u16,
    },
    Version,
    Keyboard,
    ModifyOtherKeys,
    StatusString(Vec<u8>),
    Termcap(Vec<u8>),
    Resource,
    Color {
        index: u16,
        bell: bool,
    },
    Clipboard {
        selection: Vec<u8>,
        bell: bool,
    },
    Window(u16),
    DisplayExtent,
    Graphics(u16),
    Parameters(u16),
    /// Checksum of an area, with the id the program chose.
    Checksum(u16),
    PresentationState,
    TerminalState,
    Locator,
    /// Rare questions that most terminals ignore, so silence is a valid answer.
    Unsupported,
}

pub(super) fn csi(body: &[u8]) -> Option<Query> {
    let csi = Csi::parse(body)?;
    let numbers = csi.numbers()?;
    let numbers = numbers.as_slice();
    let private = csi.prefix.is_some();
    Some(match (csi.command(), numbers) {
        ((None, b"", b'c'), [] | [0]) => Query::PrimaryAttributes,
        ((Some(b'>'), b"", b'c'), [] | [0]) => Query::SecondaryAttributes,
        ((Some(b'='), b"", b'c'), [] | [0]) => Query::TertiaryAttributes,
        ((None, b"", b'n'), &[code @ (5 | 6)])
        | ((Some(b'?'), b"", b'n'), &[code @ (6 | 15 | 25 | 26 | 53 | 55 | 56 | 62 | 75 | 85 | 996)]) => {
            Query::DeviceStatus { private, code }
        }
        // Printer and other DEC reports carry a second number.
        ((Some(b'?'), b"", b'n'), &[63, _]) => Query::Unsupported,
        ((None | Some(b'?'), b"$", b'p'), &[number]) => Query::Mode { private, number },
        ((Some(b'>'), b"", b'q'), [] | [0]) => Query::Version,
        ((Some(b'?'), b"", b'u'), []) => Query::Keyboard,
        ((Some(b'?'), b"", b'm'), [4]) => Query::ModifyOtherKeys,
        ((Some(b'?'), b"", b'm'), _) => Query::Unsupported,
        ((None, b"", b't'), &[operation @ (11 | 13..=16 | 18..=21)] | &[operation @ (13 | 14), 2]) => {
            Query::Window(operation)
        }
        ((None, b"\"", b'v'), []) => Query::DisplayExtent,
        ((Some(b'?'), b"", b'S'), &[item, ..]) => Query::Graphics(item),
        ((None, b"", b'x'), []) => Query::Parameters(0),
        ((None, b"", b'x'), &[kind @ (0 | 1)]) => Query::Parameters(kind),
        ((None, b"*", b'y'), numbers) => Query::Checksum(numbers.first().copied().unwrap_or(0)),
        ((None, b"$", b'w'), [1 | 2]) => Query::PresentationState,
        ((None, b"$", b'u'), [_, ..]) => Query::TerminalState,
        ((None, b"'", b'|'), _) => Query::Locator,
        ((None, b"&", b'u'), []) | ((None, b"#", b'|' | b'R'), _) => Query::Unsupported,
        _ => return None,
    })
}

pub(super) fn dcs(body: &[u8]) -> Option<Query> {
    if let Some(setting) = body.strip_prefix(b"$q") {
        Some(Query::StatusString(setting.to_vec()))
    } else if let Some(names) = body.strip_prefix(b"+q") {
        Some(Query::Termcap(names.to_vec()))
    } else if body.starts_with(b"+Q") {
        Some(Query::Resource)
    } else {
        None
    }
}

/// Handles an OSC that contains a question. One OSC can set and ask for several colours; the parts
/// that set something are still passed on, in order.
pub(super) fn osc(out: &mut Events, raw: &[u8], body: &[u8]) -> bool {
    let mut fields = body.split(|&byte| byte == b';');
    let Some(code) = fields.next().and_then(decimal) else { return false };
    let fields: Vec<&[u8]> = fields.collect();
    let bell = raw.last() == Some(&0x07);
    let end = &raw[2 + body.len()..];
    let set = |out: &mut Events, parts: &[&[u8]]| out.bytes(&[b"\x1b]", parts.join(&b';').as_slice(), end].concat());

    let asks = fields.contains(&b"?".as_slice());
    match (code, fields.as_slice()) {
        (4 | 5, pairs) if asks && pairs.len().is_multiple_of(2) => {
            for pair in pairs.as_chunks::<2>().0 {
                if pair[1] != b"?" {
                    set(out, &[code.to_string().as_bytes(), pair[0], pair[1]]);
                } else if let Some(index) = decimal(pair[0]).filter(|&index| code == 4 && index < FOREGROUND) {
                    out.query(Query::Color { index, bell });
                } else {
                    out.query(Query::Unsupported);
                }
            }
        }
        (10..=19, colors) if asks => {
            for (code, &color) in (code..=19).zip(colors) {
                let known = [FOREGROUND, BACKGROUND, CURSOR].get(usize::from(code - 10));
                match known {
                    _ if color != b"?" => set(out, &[code.to_string().as_bytes(), color]),
                    Some(&index) => out.query(Query::Color { index, bell }),
                    None => out.query(Query::Unsupported),
                }
            }
        }
        (21, colors) if colors.iter().any(|color| color.ends_with(b"=?")) => out.query(Query::Unsupported),
        (52, &[selection, b"?"]) => {
            let valid = selection.iter().all(|byte| matches!(byte, b'c' | b'p' | b'q' | b's' | b'0'..=b'7'));
            out.query(if valid {
                Query::Clipboard { selection: selection.to_vec(), bell }
            } else {
                Query::Unsupported
            });
        }
        // Kitty: "which notification features do you have?"
        (99, [metadata, ..]) if metadata.split(|&byte| byte == b':').any(|field| field == b"p=?") => {
            out.query(Query::Unsupported);
        }
        _ => return false,
    }
    true
}
