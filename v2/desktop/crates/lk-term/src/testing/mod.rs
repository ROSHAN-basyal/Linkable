//! For tests only: this crate's own, and those that run the real program.

#[cfg(test)]
mod random;

#[cfg(test)]
pub(crate) use random::{Random, check_random};

use crate::Size;
use crate::filter::{ColorReply, Colors, OutputEvent, OutputFilter};
use crate::screen::{Screen, State};
use lk_proto::msg::{FromHost, Owner};
use lk_proto::{Frame, kind};

/// A terminal that understands everything the screen model does, and answers questions. Its scrollback
/// and what it does with lines when the window changes are its own.
pub struct Terminal {
    pub(crate) screen: Screen,
    filter: OutputFilter,
    colors: Colors,
    replies: Vec<u8>,
    /// Everything that is not for phones.
    pub pc_only: Vec<u8>,
}

impl Terminal {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            screen: Screen::new(Size { cols, rows }),
            filter: OutputFilter::default(),
            colors: Colors::default(),
            replies: Vec::new(),
            pc_only: Vec::new(),
        }
    }

    pub fn set_background(&mut self, red: u8, green: u8, blue: u8) {
        let [r, g, b] = [red, green, blue].map(|part| u16::from(part) * 257);
        self.colors.set(ColorReply { index: 257, rgb: (r, g, b) });
    }

    pub fn print(&mut self, bytes: &[u8]) {
        for event in self.filter.advance(bytes) {
            match event {
                OutputEvent::Bytes(bytes) => self.screen.advance(&bytes),
                OutputEvent::PcOnly { bytes, .. } => self.pc_only.extend(bytes),
                OutputEvent::Query(query) => self.replies.extend(query.answer(&self.screen, &self.colors)),
                OutputEvent::Notice(_) => (),
            }
        }
    }

    /// The answers to what was printed.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.screen.resize(Size { cols, rows });
    }

    /// The lines on the screen, without blanks at their ends.
    pub fn text(&self) -> Vec<String> {
        self.screen.text()
    }

    /// The lines above the main screen and on it.
    pub fn all_text(&mut self) -> Vec<String> {
        self.screen.main_text()
    }

    pub fn is_alternate(&self) -> bool {
        self.screen.is_alternate()
    }

    pub fn cursor(&self) -> (u16, u16) {
        self.screen.cursor()
    }

    /// No program has left anything behind: modes, colours, scroll region and so on.
    pub fn is_as_usual(&self) -> bool {
        self.screen.state() == State::default()
    }
}

/// The screen of a phone, as PROTOCOL.md 4 describes it.
#[derive(Default)]
pub struct Phone {
    pub(crate) screen: Option<Screen>,
    incoming: Option<Screen>,
    pub owner: Option<Owner>,
    pub size: Option<(u16, u16)>,
    pub snapshots: usize,
    pub exit: Option<i32>,
}

impl Phone {
    /// # Panics
    /// When the host breaks a rule of the protocol.
    #[allow(clippy::panic)]
    pub fn receive(&mut self, frame: &Frame) {
        match frame.kind {
            kind::OUTPUT => match &mut self.screen {
                Some(screen) => screen.advance(&frame.payload),
                None => panic!("output before the first snapshot"),
            },
            kind::SNAPSHOT => {
                let Some(([a, b, c, d], bytes)) = frame.payload.split_first_chunk() else { panic!("short snapshot") };
                let cols = u16::from_be_bytes([*a, *b]);
                let size = (cols & 0x7fff, u16::from_be_bytes([*c, *d]));
                assert_eq!(Some(size), self.size, "a snapshot has the size announced before it");
                let new = || Screen::new(Size { cols: size.0, rows: size.1 });
                let mut screen = self.incoming.take().unwrap_or_else(new);
                screen.advance(bytes);
                if cols & 0x8000 == 0 {
                    self.screen = Some(screen);
                    self.snapshots += 1;
                } else {
                    self.incoming = Some(screen);
                }
            }
            kind::JSON => match frame.parse() {
                Ok(FromHost::Size { cols, rows, owner }) => {
                    (self.size, self.owner) = (Some((cols, rows)), Some(owner));
                }
                Ok(FromHost::Meta { info, .. }) => {
                    assert_eq!(self.size, Some((info.cols, info.rows)), "the information fits the screen");
                }
                Ok(FromHost::Exit { code }) => self.exit = Some(code),
                other => panic!("not for phones: {other:?}"),
            },
            other => panic!("not for phones: frame {other:#x}"),
        }
    }

    pub fn text(&self) -> Vec<String> {
        self.screen.as_ref().map(Screen::text).unwrap_or_default()
    }

    pub fn all_text(&mut self) -> Vec<String> {
        self.screen.as_mut().map(Screen::main_text).unwrap_or_default()
    }
}
