//! The state of the shared terminal, and the bytes that recreate it somewhere else.

mod marks;
mod model;
mod paint;
mod state;
#[cfg(test)]
pub(crate) mod tests;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, TermMode, color};
use alacritty_terminal::vte::ansi::{Processor, Timeout};
#[cfg(any(test, feature = "testing"))]
use alacritty_terminal::{
    grid::Grid,
    index::Line,
    term::cell::{Cell, Flags},
};
use model::Model;
use std::time::Duration;

pub(crate) use paint::Terminal;
pub(crate) use state::State;

/// Lines above the screen that a snapshot carries (PROTOCOL.md 4.2).
const HISTORY_LINES: usize = 2_000;

/// Soft reset, which the parser does not know.
const SOFT_RESET: &[u8] = b"\x1b[!p";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Size {
    cols: usize,
    rows: usize,
}

impl From<crate::Size> for Size {
    fn from(size: crate::Size) -> Self {
        Self { cols: usize::from(size.cols), rows: usize::from(size.rows) }
    }
}

impl Dimensions for Size {
    fn columns(&self) -> usize {
        self.cols
    }
    fn screen_lines(&self) -> usize {
        self.rows
    }
    fn total_lines(&self) -> usize {
        self.rows
    }
}

/// Viewers handle synchronized painting themselves. The model applies everything at once, so that a
/// question asked during an update is answered for the state the program sees.
#[derive(Default)]
struct Immediate;

impl Timeout for Immediate {
    fn set_timeout(&mut self, _: Duration) {}
    fn clear_timeout(&mut self) {}
    fn pending_timeout(&self) -> bool {
        false
    }
}

/// Which lines above the screen a snapshot includes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum History {
    All,
    /// Only those that came after `mark_seen`, and the beginning of the first of them.
    Unseen,
    /// All but the first ones.
    After(usize),
    None,
}

pub(crate) struct Screen {
    parser: Processor<Immediate>,
    model: Model,
}

impl Screen {
    pub(crate) fn new(size: crate::Size) -> Self {
        let config = Config { scrolling_history: HISTORY_LINES, ..Config::default() };
        Self { parser: Processor::new(), model: Model::new(config, size.into()) }
    }

    /// `bytes` must end between two sequences, as everything from the output filter does.
    pub(crate) fn advance(&mut self, mut bytes: &[u8]) {
        while let Some(at) = find_soft_reset(bytes) {
            let (before, after) = bytes.split_at(at);
            self.parser.advance(&mut self.model, before);
            self.model.soft_reset();
            bytes = &after[SOFT_RESET.len()..];
        }
        self.parser.advance(&mut self.model, bytes);
    }

    pub(crate) fn resize(&mut self, size: crate::Size) {
        self.model.resize(size.into());
    }

    pub(crate) fn size(&self) -> crate::Size {
        crate::Size { cols: self.model.term.columns() as u16, rows: self.model.term.screen_lines() as u16 }
    }

    /// Row and column of the cursor from 1, counted from the top of the screen.
    pub(crate) fn cursor(&self) -> (u16, u16) {
        let point = self.model.term.grid().cursor.point;
        (point.line.0.max(0) as u16 + 1, point.column.0 as u16 + 1)
    }

    /// The same as a cursor position report states it.
    pub(crate) fn cursor_report(&self) -> (u16, u16) {
        let (row, column) = self.cursor();
        let top = if self.model.has(TermMode::ORIGIN) { self.model.margins.0 as u16 } else { 1 };
        (row.saturating_sub(top) + 1, column)
    }

    pub(crate) fn palette(&self, index: usize) -> Option<(u8, u8, u8)> {
        let rgb = (index < color::COUNT).then(|| self.model.term.colors()[index])??;
        Some((rgb.r, rgb.g, rgb.b))
    }

    /// The value of a mode report: 0 unknown, 1 set, 2 reset.
    pub(crate) fn private_mode(&self, mode: u16) -> u16 {
        report(self.state().private_mode(mode))
    }

    pub(crate) fn standard_mode(&self, mode: u16) -> u16 {
        report(match mode {
            4 => Some(self.model.has(TermMode::INSERT)),
            20 => Some(self.model.has(TermMode::LINE_FEED_NEW_LINE)),
            _ => None,
        })
    }

    pub(crate) fn status_string(&self, setting: &[u8]) -> Option<Vec<u8>> {
        let text = match setting {
            b"m" => paint::attributes(&self.model.term.grid().cursor.template) + "m",
            b"r" => format!("{};{}r", self.model.margins.0, self.model.margins.1),
            b" q" => format!("{} q", self.model.cursor.number()),
            _ => return None,
        };
        Some(text.into_bytes())
    }

    pub(crate) fn keyboard_flags(&self) -> u8 {
        self.model.keyboard.last().map_or(0, |flags| flags.bits())
    }

    pub(crate) fn modify_other_keys(&self) -> u8 {
        self.model.modify_other_keys
    }

    pub(crate) fn is_alternate(&self) -> bool {
        self.model.has(TermMode::ALT_SCREEN)
    }

    /// The lines on the screen.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn text(&self) -> Vec<String> {
        text(self.model.term.grid(), 0)
    }

    /// The lines on the main screen and above it.
    #[cfg(any(test, feature = "testing"))]
    pub(crate) fn main_text(&mut self) -> Vec<String> {
        self.model.on_main(|grid| text(grid, grid.topmost_line().0))
    }

    pub(crate) fn state(&self) -> State {
        State::of(&self.model)
    }

    /// Everything a fresh terminal of the same size needs to become an exact copy.
    pub(crate) fn snapshot(&mut self, history: History) -> Vec<u8> {
        paint::snapshot(&mut self.model, history)
    }

    /// Makes a terminal of the same size, which already shows something, a copy of this screen. The
    /// lines above the screen are added to its scrollback, which is left alone otherwise.
    pub(crate) fn repaint(&mut self, terminal: &mut Terminal) -> Vec<u8> {
        paint::repaint(&mut self.model, terminal)
    }

    /// Paints as much of this screen as fits into a terminal of any size, with `hint` below it.
    pub(crate) fn picture(&self, terminal: &mut Terminal, hint: &str) -> Vec<u8> {
        paint::picture(&self.model, terminal, hint)
    }

    // Where this screen is in the PC window. All of this is about the main screen, also while a full
    // screen program is on top of it.

    /// The program starts `rows` lines below the top of the PC window. Blank lines stand in for what
    /// is there, so that both agree about positions.
    pub(crate) fn begin_below(&mut self, rows: u16) {
        self.model.on_main(|grid| marks::begin_below(grid, rows.into()));
    }

    /// How many of those lines are still at the top of the screen.
    pub(crate) fn older_rows(&mut self) -> u16 {
        self.model.on_main(|grid| marks::older_rows(grid)) as u16
    }

    /// The first `rows` lines are such lines.
    pub(crate) fn mark_older(&mut self, rows: u16) {
        self.model.on_main(|grid| marks::mark_older(grid, rows.into()));
    }

    /// Forgets those lines, on the screen and above it.
    pub(crate) fn drop_older(&mut self) {
        self.model.on_main(marks::drop_older);
    }

    /// Puts the cursor in the row where the PC terminal has it after a resize.
    pub(crate) fn align(&mut self, row: u16) {
        self.model.on_main(|grid| marks::align(grid, usize::from(row).saturating_sub(1)));
    }

    /// Row and column of the cursor on the main screen.
    pub(crate) fn main_cursor(&mut self) -> (u16, u16) {
        let point = self.model.on_main(|grid| grid.cursor.point);
        (point.line.0.max(0) as u16 + 1, point.column.0 as u16 + 1)
    }

    /// Remembers that the PC terminal has everything above the screen in its own scrollback.
    pub(crate) fn mark_seen(&mut self) {
        self.model.on_main(marks::mark_seen);
    }

    /// How many rows at the beginning of a snapshot with `History::Unseen` it had there already.
    pub(crate) fn seen_rows(&mut self) -> u16 {
        self.model.on_main(|grid| {
            let first = marks::first_unseen(grid).min(grid.bottommost_line());
            (first.0 - marks::begin_with(grid, first).0).max(0) as u16
        })
    }

    /// How many lines there are from the first one after `mark_seen` to the cursor.
    pub(crate) fn unseen_to_cursor(&mut self) -> usize {
        self.model.on_main(|grid| marks::unseen_to_cursor(grid))
    }
}

#[cfg(any(test, feature = "testing"))]
fn text(grid: &Grid<Cell>, first: i32) -> Vec<String> {
    let line = |line: i32| {
        let cells = grid[Line(line)][..].iter().filter(|cell| !cell.flags.contains(Flags::WIDE_CHAR_SPACER));
        let text: String = cells.map(|cell| if cell.c < ' ' { ' ' } else { cell.c }).collect();
        text.trim_end().to_owned()
    };
    (first..=grid.bottommost_line().0).map(line).collect()
}

fn report(mode: Option<bool>) -> u16 {
    mode.map_or(0, |on| if on { 1 } else { 2 })
}

fn find_soft_reset(bytes: &[u8]) -> Option<usize> {
    // `!` is rare in terminal output, which makes it the thing to look for.
    let mut from = 0;
    while let Some(at) = bytes[from..].iter().position(|&byte| byte == b'!') {
        let start = (from + at).checked_sub(2).filter(|&start| bytes[start..].starts_with(SOFT_RESET));
        if start.is_some() {
            return start;
        }
        from += at + 1;
    }
    None
}
