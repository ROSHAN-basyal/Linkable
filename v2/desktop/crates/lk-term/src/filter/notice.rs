//! Bells and the desktop notifications that programs send through the terminal.

use super::csi::decimal;
use base64::{Engine, engine::general_purpose::STANDARD};

/// Longer texts are cut; a phone notification shows far less.
const MAX_TEXT: usize = 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Notice {
    Bell,
    /// Text written by the program. Untrusted: clean it before showing it.
    Message(String),
}

/// OSC 99 can spread one notification over several sequences.
#[derive(Default)]
pub(super) struct Notices {
    title: String,
    body: String,
}

impl Notices {
    pub(super) fn osc(&mut self, body: &[u8]) -> Option<Notice> {
        let (code, rest) = split(body)?;
        match code {
            b"9" => {
                // `OSC 9 ; number ; …` are ConEmu commands, above all the progress bar (9;4).
                let command = split(rest).map_or(rest, |(command, _)| command);
                let is_command = !command.is_empty() && decimal(command).is_some_and(|number| number <= 12);
                (!is_command).then(|| Notice::Message(text(rest)))
            }
            b"777" => {
                let (_, rest) = split(rest).filter(|(kind, _)| *kind == b"notify")?;
                let (title, body) = split(rest).unwrap_or((rest, b""));
                Some(Notice::Message(join(&text(title), &text(body))))
            }
            b"99" => self.kitty(rest),
            _ => None,
        }
    }

    fn kitty(&mut self, rest: &[u8]) -> Option<Notice> {
        let (metadata, payload) = split(rest)?;
        let (mut part, mut done, mut encoded) = (b"title".as_slice(), true, false);
        for field in metadata.split(|&byte| byte == b':') {
            match field.split_at_checked(2) {
                Some((b"p=", value)) => part = value,
                Some((b"d=", value)) => done = value != b"0",
                Some((b"e=", value)) => encoded = value == b"1",
                _ => {}
            }
        }
        let target = match part {
            b"title" => &mut self.title,
            b"body" => &mut self.body,
            _ => return None,
        };
        let decoded = encoded.then(|| STANDARD.decode(payload).unwrap_or_default());
        let addition = text(decoded.as_deref().unwrap_or(payload));
        if target.len() + addition.len() <= MAX_TEXT {
            target.push_str(&addition);
        }
        done.then(|| Notice::Message(join(&std::mem::take(&mut self.title), &std::mem::take(&mut self.body))))
    }
}

fn split(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let end = bytes.iter().position(|&byte| byte == b';')?;
    Some((&bytes[..end], &bytes[end + 1..]))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&bytes[..bytes.len().min(MAX_TEXT)]).into_owned()
}

fn join(title: &str, body: &str) -> String {
    match (title.trim(), body.trim()) {
        (title, "") => title.to_owned(),
        ("", body) => body.to_owned(),
        (title, body) => format!("{title}: {body}"),
    }
}
