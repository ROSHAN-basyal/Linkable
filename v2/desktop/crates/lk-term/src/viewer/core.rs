//! Everything a local viewer does, except for input and output.

use super::End;
use super::window::Window;
use crate::Size;
use crate::filter::{ColorReply, Colors, InputEvent, InputFilter, Reply};
use crate::sys::Settings;
use crate::wire::{self, Local, LocalAttach, LocalResize, LocalSize, PC_ONLY, QUEUE_LIMIT, Queue, TerminalFacts, With};
use base64::{Engine, engine::general_purpose::STANDARD};
use lk_proto::msg::{FromHost, ToHost, ViewerKind};
use lk_proto::{Frame, kind};
use std::collections::VecDeque;
use std::io;
use std::time::{Duration, Instant};

/// Terminals that have answered before get more time than at the start: they may be busy or far away.
const ANSWER_TIMEOUT: Duration = Duration::from_millis(500);
/// Pictures of a screen of another size are painted at most this often.
const PAINT_INTERVAL: Duration = Duration::from_millis(33);
/// Little enough waits here that Ctrl+C stops a flood of output at once.
const DISPLAY_LIMIT: usize = 64 * 1024;

/// Why the terminal was asked for the position of its cursor.
enum Asked {
    Window,
    Resize { seen: u64 },
}

/// What the terminal said about itself before the viewer started.
#[derive(Default)]
pub(crate) struct Probe {
    row: Option<u16>,
    facts: TerminalFacts,
    early: Vec<InputEvent>,
    pub(crate) complete: bool,
}

impl Probe {
    /// Every terminal answers the last question, so its reply means that no other will come.
    pub(crate) fn questions(keys: &mut InputFilter) -> Vec<u8> {
        keys.expect_cursor();
        [b"\x1b[6n".as_slice(), &Colors::probe(), b"\x1b[?u\x1b[c"].concat()
    }

    pub(crate) fn add(&mut self, events: Vec<InputEvent>) {
        for event in events {
            match event {
                InputEvent::Color(reply) => self.facts.add(reply),
                InputEvent::Reply(Reply::Cursor { row, .. }) => self.row = Some(row),
                InputEvent::Reply(Reply::Keyboard) => self.facts.kitty_keyboard = true,
                InputEvent::Reply(Reply::Attributes) => self.complete = true,
                typed => self.early.push(typed),
            }
        }
    }
}

pub(crate) struct Core {
    /// For the terminal.
    pub(crate) display: Queue,
    /// For the host.
    pub(crate) outgoing: Queue,
    keys: InputFilter,
    window: Window,
    size: Size,
    painted: Option<Instant>,
    /// When the beginning of a sequence from the keyboard counts as keys.
    flush_keys: Option<Instant>,
    /// Open questions. The terminal answers in the same order.
    asked: VecDeque<Asked>,
    answer_by: Option<Instant>,
    /// How many bytes of output the host has sent.
    seen: u64,
    /// Belongs to the snapshot that comes next.
    announced: LocalSize,
    ended: Option<End>,
}

impl Core {
    /// `fresh`: the terminal was just created and starts in this window.
    pub(crate) fn new(
        size: Size,
        probe: Probe,
        keys: InputFilter,
        settings: Option<Settings>,
        fresh: bool,
        hint: &str,
    ) -> io::Result<Self> {
        let row = probe.row.filter(|row| (1..=size.rows).contains(row));
        let mut core = Self {
            display: Queue::default(),
            outgoing: Queue::default(),
            keys,
            window: Window::new(size, row, fresh, hint.to_owned()),
            size,
            painted: None,
            flush_keys: None,
            asked: VecDeque::new(),
            answer_by: None,
            seen: 0,
            announced: LocalSize::default(),
            ended: None,
        };
        core.keys.forget_cursors();
        let local =
            LocalAttach { settings, facts: probe.facts, start_below: fresh.then(|| row.map_or(0, |row| row - 1)) };
        let message = ToHost::Attach { viewer: ViewerKind::Pc, cols: size.cols, rows: size.rows };
        core.outgoing.push(wire::json(&With { message, local })?);
        if !fresh {
            // Whoever opens a window for a terminal wants to use it there.
            core.outgoing.push(wire::json(&ToHost::Take)?);
        }
        // Keys that were pressed before the terminal answered.
        core.input(probe.early)?;
        Ok(core)
    }

    pub(crate) fn can_receive(&self) -> bool {
        self.ended.is_none() && self.display.len() < DISPLAY_LIMIT && !self.window.is_waiting()
    }

    pub(crate) fn can_type(&self) -> bool {
        self.outgoing.len() < QUEUE_LIMIT
    }

    /// The host will not send anything more.
    pub(crate) fn end(&mut self, end: End) {
        self.ended = Some(end);
    }

    pub(crate) fn has_ended(&self) -> bool {
        self.ended.is_some()
    }

    /// The end, as soon as everything before it is on the terminal.
    pub(crate) fn finished(&self) -> Option<End> {
        self.ended.filter(|_| self.display.is_empty() && !self.window.is_outdated() && !self.window.is_waiting())
    }

    /// Whether the window can be painted. A slow terminal gets the next picture when it has the last.
    fn can_paint(&self) -> bool {
        self.window.is_outdated() && self.display.is_empty()
    }

    pub(crate) fn deadline(&self) -> Option<Instant> {
        let paint = self.painted.filter(|_| self.can_paint()).map(|at| at + PAINT_INTERVAL);
        [paint, self.flush_keys, self.answer_by].into_iter().flatten().min()
    }

    /// Does what is due. Call it before every wait.
    pub(crate) fn due(&mut self, now: Instant) -> io::Result<()> {
        if self.flush_keys.is_some_and(|at| at <= now) {
            self.flush_keys = None;
            let events = self.keys.flush();
            self.input(events)?;
        }
        if self.answer_by.is_some_and(|at| at <= now) {
            self.keys.forget_cursors();
            for asked in std::mem::take(&mut self.asked) {
                self.located(asked, None)?;
            }
            self.answer_by = None;
        }
        if let Some(question) = self.window.question() {
            self.ask(&question, Asked::Window, now);
        }
        let soon = self.painted.is_some_and(|at| at + PAINT_INTERVAL > now);
        if self.can_paint() && (!soon || self.window.is_waiting() || self.has_ended()) {
            let bytes = self.window.repaint();
            self.display.push(bytes);
            self.confirm()?;
            // Only pictures come one after another. A direct window is painted once.
            self.painted = (!self.window.is_direct()).then_some(now);
        }
        Ok(())
    }

    fn confirm(&mut self) -> io::Result<()> {
        if let Some(snapshot) = self.window.has_followed() {
            self.outgoing.push(wire::json(&Local::PcFollows { snapshot })?);
        }
        Ok(())
    }

    fn ask(&mut self, question: &[u8], asked: Asked, now: Instant) {
        self.display.push(question.to_vec());
        self.keys.expect_cursor();
        self.asked.push_back(asked);
        self.answer_by = Some(now + ANSWER_TIMEOUT);
    }

    /// The terminal has said where its cursor is. `None`: it has not, for too long.
    fn located(&mut self, asked: Asked, cursor: Option<(u16, u16)>) -> io::Result<()> {
        let cursor = cursor.map(|(row, column)| (self.window.absolute(row), column));
        match asked {
            Asked::Window => self.window.located(cursor),
            Asked::Resize { seen } => self.announce_size(cursor.map(|(row, _)| row), seen)?,
        }
        Ok(())
    }

    pub(crate) fn resized(&mut self, size: Size, now: Instant) -> io::Result<()> {
        if size == self.size {
            return Ok(());
        }
        self.size = size;
        self.window.resized(size);
        if self.window.has_position() {
            self.ask(b"\x1b[6n", Asked::Resize { seen: self.seen }, now);
            return Ok(());
        }
        self.announce_size(None, self.seen)
    }

    fn announce_size(&mut self, row: Option<u16>, seen: u64) -> io::Result<()> {
        let message = ToHost::Resize { cols: self.size.cols, rows: self.size.rows };
        let local = LocalResize { row, seen };
        self.outgoing.push(wire::json(&With { message, local })?);
        Ok(())
    }

    /// Bytes from the terminal.
    pub(crate) fn typed(&mut self, bytes: &[u8], now: Instant) -> io::Result<()> {
        let events = self.keys.advance(bytes);
        self.flush_keys = self.keys.wait().map(|wait| now + wait);
        self.input(events)
    }

    fn input(&mut self, events: Vec<InputEvent>) -> io::Result<()> {
        let mut late = TerminalFacts::default();
        for event in events {
            match event {
                InputEvent::Typed(bytes) => self.outgoing.push(wire::frame(kind::INPUT, bytes)?),
                InputEvent::Mouse { bytes, active: true } if self.window.is_direct() => {
                    self.outgoing.push(wire::frame(kind::INPUT, bytes)?);
                }
                // The program thinks of another place than the user who clicked on a picture.
                InputEvent::Mouse { active: true, .. } => self.outgoing.push(wire::json(&ToHost::Take)?),
                InputEvent::Mouse { .. } if !self.window.is_direct() => (),
                InputEvent::Mouse { bytes, .. } | InputEvent::Report(bytes) => {
                    self.outgoing.push(wire::json(&Local::PcReport { bytes: STANDARD.encode(bytes) })?);
                }
                InputEvent::Color(reply) => late.add(reply),
                InputEvent::Reply(Reply::Keyboard) => late.kitty_keyboard = true,
                InputEvent::Reply(Reply::Attributes) => (),
                InputEvent::Reply(Reply::Cursor { row, column }) => {
                    if let Some(asked) = self.asked.pop_front() {
                        self.located(asked, Some((row, column)))?;
                    }
                    if self.asked.is_empty() {
                        self.answer_by = None;
                    }
                }
            }
        }
        if late.kitty_keyboard || !late.colors.is_empty() {
            self.outgoing.push(wire::json(&Local::PcTerminal(late))?);
        }
        Ok(())
    }

    pub(crate) fn received(&mut self, frame: Frame) -> io::Result<()> {
        match frame.kind {
            kind::OUTPUT => {
                self.seen += frame.payload.len() as u64;
                if self.window.output(&frame.payload) {
                    self.display.push(frame.payload);
                }
                self.keys.set_utf8_mouse(self.window.has_utf8_mouse());
            }
            PC_ONLY if self.window.is_direct() => self.display.push(frame.payload),
            kind::SNAPSHOT => {
                let Some(([a, b, c, d], bytes)) = frame.payload.split_first_chunk() else {
                    return Err(io::ErrorKind::InvalidData.into());
                };
                let (cols, rows) = (u16::from_be_bytes([*a, *b]), u16::from_be_bytes([*c, *d]));
                let (size, more) = (Size { cols: cols & 0x7fff, rows }.clamped(), cols & 0x8000 != 0);
                self.window.snapshot(size, bytes, more, self.announced);
                self.confirm()?;
                self.keys.set_utf8_mouse(self.window.has_utf8_mouse());
            }
            kind::JSON => match frame.parse().map_err(io::Error::other)? {
                FromHost::Size { owner, .. } => {
                    self.announced = frame.parse().map_err(io::Error::other)?;
                    self.window.set_owner(owner);
                }
                FromHost::Exit { code } => self.end(End::Exited(code)),
                _ => (),
            },
            _ => (),
        }
        Ok(())
    }

    /// What gives the terminal back to the shell that was there before.
    pub(crate) fn restore(self) -> Vec<u8> {
        self.window.restore()
    }
}

impl TerminalFacts {
    fn add(&mut self, reply: ColorReply) {
        let (r, g, b) = reply.rgb;
        self.colors.push((reply.index, r, g, b));
    }
}
