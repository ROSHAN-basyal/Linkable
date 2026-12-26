//! Turns a screen into the bytes that draw it.

use super::model::Model;
use super::state::State;
use super::{History, marks};
use alacritty_terminal::grid::{Charsets, Cursor, Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::vte::ansi::{CharsetIndex, Color, NamedColor, StandardCharset};
use std::fmt::Write as _;
use std::io::Write as _;

/// The most a snapshot may take (PROTOCOL.md 4.2), minus room for titles, colours and tab stops.
const MAX_CONTENT: usize = 8 * 1024 * 1024 - 64 * 1024;

const ATTRIBUTES: &[(Flags, &str)] = &[
    (Flags::BOLD, ";1"),
    (Flags::DIM, ";2"),
    (Flags::ITALIC, ";3"),
    (Flags::UNDERLINE, ";4"),
    (Flags::DOUBLE_UNDERLINE, ";4:2"),
    (Flags::UNDERCURL, ";4:3"),
    // Terminals that do not know these two styles keep the plain line.
    (Flags::DOTTED_UNDERLINE, ";4;4:4"),
    (Flags::DASHED_UNDERLINE, ";4;4:5"),
    (Flags::INVERSE, ";7"),
    (Flags::HIDDEN, ";8"),
    (Flags::STRIKEOUT, ";9"),
];

/// The PC terminal as it is right now.
pub(crate) struct Terminal {
    pub(crate) size: crate::Size,
    pub(crate) state: State,
    /// How many lines of its main screen come before the first one that will be painted. They are
    /// moved to its scrollback. If negative: so many of the first lines are in the scrollback already.
    pub(crate) older: i32,
}

impl Terminal {
    /// Takes away a picture or a full screen program. The terminal puts the cursor back by itself.
    pub(crate) fn show_main(&mut self) -> Vec<u8> {
        if !self.state.alternate {
            return Vec::new();
        }
        let state = self.state.clone().without_alternate();
        let mut out = Vec::new();
        state.keyboard_from(&self.state, true, &mut out);
        out.extend_from_slice(b"\x1b[?6l\x1b[r\x1b[?1049l");
        self.state = state;
        out
    }

    /// Gives the terminal back the way it was before, with the cursor where the program left it.
    pub(crate) fn restore(&self, cursor: (u16, u16)) -> Vec<u8> {
        let usual = State::default();
        let state = &self.state;
        let mut out = Painter::default();
        out.push(b"\x1b[?2026l");
        if state.insert {
            out.push(b"\x1b[4l");
        }
        if state.newline {
            out.push(b"\x1b[20l");
        }
        let moved = state.origin || state.margins.is_some() || state.tabs.is_some();
        if moved {
            out.push(b"\x1b[?6l\x1b[r");
            if state.tabs.is_some() {
                out.tabs((0..usize::from(self.size.cols)).step_by(8));
            }
        }
        if state.alternate {
            usual.keyboard_from(state, true, &mut out.bytes);
            out.push(b"\x1b[?1049l");
        } else if moved {
            out.goto(cursor.0.into(), cursor.1.into());
        }
        out.push(b"\x0f\x1b(B\x1b[0m\x1b]8;;\x1b\\");
        usual.keyboard_from(state, false, &mut out.bytes);
        usual.modes_from(state, &mut out.bytes);
        usual.palette_from(state, &mut out.bytes);
        out.bytes
    }
}

pub(super) fn snapshot(model: &mut Model, history: History) -> Vec<u8> {
    let (state, fresh) = (State::of(model), State::default());
    let mut out = Painter::default();
    for title in &model.title_stack {
        out.title(title.as_deref());
        out.push(b"\x1b[22;2t");
    }
    if state.title.is_some() || !model.title_stack.is_empty() {
        out.title(state.title.as_deref());
    }
    state.palette_from(&fresh, &mut out.bytes);
    out.neutral();
    state.keyboard_from(&fresh, false, &mut out.bytes);
    out.screens(model, &state, history);
    if state.alternate {
        state.keyboard_from(&fresh, true, &mut out.bytes);
    }
    out.setup(model, &state);
    state.modes_from(&fresh, &mut out.bytes);
    if state.synchronized {
        out.push(b"\x1b[?2026h");
    }
    out.bytes
}

/// Makes the terminal, which must have the same size, a copy of this screen.
pub(super) fn repaint(model: &mut Model, terminal: &mut Terminal) -> Vec<u8> {
    let mut before = std::mem::replace(&mut terminal.state, State::of(model));
    let state = &terminal.state;
    let (rows, columns) = (usize::from(terminal.size.rows), usize::from(terminal.size.cols));

    let mut out = Painter::default();
    out.begin(state, &before);
    if state.tabs.is_none() && before.tabs.is_some() {
        out.tabs((0..columns).step_by(8));
    }
    if before.alternate {
        state.keyboard_from(&before, true, &mut out.bytes);
        out.push(b"\x1b[?1049l");
        out.neutral();
    }
    let older = std::mem::take(&mut terminal.older);
    if older > 0 {
        out.goto(rows, 1);
        out.bytes.extend(std::iter::repeat_n(b'\n', rows.min(older.unsigned_abs() as usize)));
    }
    state.keyboard_from(&before, false, &mut out.bytes);
    out.screens(model, state, History::After(older.min(0).unsigned_abs() as usize));
    out.setup(model, state);
    if state.alternate && !before.alternate {
        state.keyboard_from(&before, true, &mut out.bytes);
    }
    out.end(state, &mut before)
}

/// Shows as much of this screen as fits into a terminal of another size. That happens on its alternate
/// screen, so that everything on the main one, and in the scrollback, is still there afterwards.
pub(super) fn picture(model: &Model, terminal: &mut Terminal, hint: &str) -> Vec<u8> {
    let state = State::of(model).into_picture(&terminal.state);
    let mut before = std::mem::replace(&mut terminal.state, state);
    let state = &terminal.state;
    let window = super::Size::from(terminal.size);

    let mut out = Painter::default();
    if !before.alternate {
        // First of all, because it remembers where the cursor is.
        out.push(b"\x1b[?1049h");
    }
    out.begin(state, &before);
    if before.tabs.is_some() {
        out.tabs((0..window.cols).step_by(8));
    }
    state.keyboard_from(&before, true, &mut out.bytes);
    out.excerpt(model.term.grid(), window, hint);
    out.end(state, &mut before)
}

/// The attributes of a cell as parameters for SGR, without the colour of the underline.
pub(super) fn attributes(cell: &Cell) -> String {
    let mut text = String::from("0");
    for (flag, code) in ATTRIBUTES {
        if cell.flags.contains(*flag) {
            text.push_str(code);
        }
    }
    for (color, base) in [(cell.fg, 30), (cell.bg, 40)] {
        let _ = match color {
            Color::Spec(rgb) => write!(text, ";{};2;{};{};{}", base + 8, rgb.r, rgb.g, rgb.b),
            Color::Indexed(index) => write!(text, ";{};5;{index}", base + 8),
            Color::Named(name) if (name as usize) < 8 => write!(text, ";{}", base + name as usize),
            Color::Named(name) if (name as usize) < 16 => write!(text, ";{}", base + 60 + name as usize - 8),
            Color::Named(_) => Ok(()),
        };
    }
    text
}

fn attribute_flags(cell: &Cell) -> Flags {
    ATTRIBUTES.iter().fold(Flags::empty(), |all, (flag, _)| all | *flag) & cell.flags
}

/// The character to print, which is not always the one in the cell: tabs and marks are kept there too,
/// and a program can cut a wide character in half.
fn character(cell: &Cell, whole: bool) -> char {
    match cell.c {
        '\t' | '\0' => ' ',
        _ if cell.flags.contains(Flags::WIDE_CHAR) && !whole => ' ',
        character => character,
    }
}

/// A whole wide character begins in this column.
fn is_wide(row: &[Cell], column: usize) -> bool {
    row[column].flags.contains(Flags::WIDE_CHAR)
        && row.get(column + 1).is_some_and(|next| next.flags.contains(Flags::WIDE_CHAR_SPACER))
}

fn is_blank(cell: &Cell) -> bool {
    const DEFAULT: (Color, Color) = (Color::Named(NamedColor::Foreground), Color::Named(NamedColor::Background));
    character(cell, false) == ' '
        && (cell.fg, cell.bg) == DEFAULT
        && attribute_flags(cell).is_empty()
        && !cell.flags.intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER)
        && cell.extra.is_none()
}

/// Characters that take the same room in every terminal. For others, such as emoji, terminals follow
/// different versions of Unicode, and the cursor must be put in place after them.
fn has_certain_width(character: char) -> bool {
    matches!(character,
        ' '..='~' | '\u{a1}'..='\u{ac}' | '\u{ae}'..='\u{2ff}' | '\u{370}'..='\u{482}' | '\u{48a}'..='\u{58f}'
        | '\u{2010}'..='\u{2027}' | '\u{2190}'..='\u{2193}' | '\u{2500}'..='\u{259f}' | '\u{2800}'..='\u{28ff}'
        | '\u{3041}'..='\u{3096}' | '\u{30a0}'..='\u{30ff}' | '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}'
        | '\u{ac00}'..='\u{d7a3}' | '\u{ff01}'..='\u{ff60}')
}

/// At least as many bytes as painting this line takes.
fn cost(row: &[Cell]) -> usize {
    let color = |color| match color {
        Color::Spec(_) => 17,
        Color::Indexed(_) => 9,
        Color::Named(_) => 4,
    };
    let end = row.iter().rposition(|cell| !is_blank(cell)).map_or(0, |last| last + 1);
    let mut total = 16;
    let mut before: Option<&Cell> = None;
    for cell in &row[..end] {
        let marks = cell.zerowidth().unwrap_or_default();
        total += 10 + 4 * marks.len();
        if !before.is_some_and(|before| same_pen(before, cell)) {
            let link = cell.hyperlink().map_or(8, |link| link.uri().len() + link.id().len() + 12);
            total += 40 + color(cell.fg) + color(cell.bg) + cell.underline_color().map_or(0, |_| 24) + link;
        }
        before = Some(cell);
    }
    total
}

fn same_pen(a: &Cell, b: &Cell) -> bool {
    let same_extra = match (&a.extra, &b.extra) {
        (None, None) => true,
        _ => a.underline_color() == b.underline_color() && a.hyperlink() == b.hyperlink(),
    };
    a.fg == b.fg && a.bg == b.bg && attribute_flags(a) == attribute_flags(b) && same_extra
}

fn visible_cost(grid: &Grid<Cell>) -> usize {
    (0..grid.screen_lines()).map(|line| cost(&grid[Line(line as i32)][..])).sum()
}

#[derive(Default)]
struct Painter {
    bytes: Vec<u8>,
    /// What the terminal prints with right now.
    pen: Cell,
    /// Leave out everything but the text.
    plain: bool,
}

impl Painter {
    /// The start of a repaint. The terminal shows nothing before the end.
    fn begin(&mut self, state: &State, before: &State) {
        self.push(b"\x1b[?2026h");
        if state.title != before.title {
            self.title(state.title.as_deref());
        }
        state.palette_from(before, &mut self.bytes);
        self.neutral();
    }

    fn end(mut self, state: &State, before: &mut State) -> Vec<u8> {
        // `neutral` switched autowrap on.
        before.set_autowrap();
        state.modes_from(before, &mut self.bytes);
        if !state.synchronized {
            self.push(b"\x1b[?2026l");
        }
        self.bytes
    }

    fn push(&mut self, bytes: &[u8]) {
        self.bytes.extend_from_slice(bytes);
    }

    fn goto(&mut self, row: usize, column: usize) {
        let _ = write!(self.bytes, "\x1b[{row};{column}H");
    }

    fn title(&mut self, title: Option<&str>) {
        let _ = write!(self.bytes, "\x1b]2;{}\x1b\\", title.unwrap_or_default());
    }

    /// Everything that would get in the way of painting.
    fn neutral(&mut self) {
        self.push(b"\x1b[?6l\x1b[?7h\x1b[4l\x1b[20l\x1b[r\x0f\x1b(B\x1b[0m\x1b]8;;\x1b\\");
        self.pen = Cell::default();
    }

    /// The main screen with its history and, when that is active, the alternate screen on top.
    fn screens(&mut self, model: &mut Model, state: &State, history: History) {
        let mut budget = MAX_CONTENT;
        if state.alternate {
            let visible = visible_cost(model.term.grid());
            let plain = visible > budget;
            budget = budget.saturating_sub(visible);
            model.on_main(|grid| {
                self.main(grid, history, budget);
                self.cursor(grid, &grid.cursor, 0);
            });
            self.push(b"\x1b[?1049h");
            self.neutral();
            self.lines(model.term.grid(), Line(0), plain);
        } else {
            self.main(model.term.grid(), history, budget);
        }
    }

    fn main(&mut self, grid: &Grid<Cell>, history: History, budget: usize) {
        let start = match history {
            History::All => grid.topmost_line(),
            History::Unseen => marks::begin_with(grid, marks::first_unseen(grid)),
            // Exactly these: the terminal has the others in its scrollback.
            History::After(count) => (grid.topmost_line() + count).min(Line(0)),
            History::None => marks::begin_with(grid, Line(0)),
        };
        let start = start.max(marks::first_own(grid));
        let visible = visible_cost(grid);
        let mut left = budget.saturating_sub(visible);
        let mut first = Line(0);
        while first > start {
            let next = cost(&grid[first - 1i32][..]);
            if next > left {
                break;
            }
            left -= next;
            first -= 1i32;
        }
        self.lines(grid, first, visible > budget);
    }

    /// Prints lines one after another, so that the terminal moves those above the screen into its
    /// history and knows which lines belong together. `plain` is for a screen so full of colours and
    /// links that it would not fit into a snapshot.
    fn lines(&mut self, grid: &Grid<Cell>, first: Line, plain: bool) {
        self.plain = plain;
        self.push(b"\x1b[H\x1b[J");
        let columns = grid.columns();
        let last_line = grid.bottommost_line();
        let default = Cell::default();
        let mut continued = false;
        let mut line = first;
        while line <= last_line {
            let row = &grid[line][..];
            let wraps = line < last_line && row[columns - 1].flags.contains(Flags::WRAPLINE);
            // A wide character that did not fit leaves the last column empty by itself.
            let left_empty = wraps
                && row[columns - 1].flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
                && is_wide(&grid[line + 1i32][..], 0);
            let end = if left_empty {
                columns - 1
            } else if wraps || (continued && row[0].bg != default.bg) {
                // After a wrap the terminal may fill the new line with the current background.
                columns
            } else {
                row.iter().rposition(|cell| !is_blank(cell)).map_or(0, |last| last + 1)
            };
            // Without a character a wrapped line would not begin at all.
            self.cells(row, end.max(usize::from(continued)));
            if !wraps && line < last_line {
                if self.pen.bg != default.bg {
                    self.pen(&default);
                }
                self.push(b"\r\n");
            }
            continued = wraps;
            line += 1i32;
        }
        self.plain = false;
    }

    /// Prints a line up to `end`, beginning at the left edge of the terminal.
    fn cells(&mut self, row: &[Cell], end: usize) {
        let mut column = 0;
        while column < end {
            let cell = &row[column];
            let wide = column + 1 < end && is_wide(row, column);
            let certain = self.cell(cell, wide);
            column += if wide { 2 } else { 1 };
            if !certain && column < end {
                let _ = write!(self.bytes, "\x1b[{}G", column + 1);
            }
        }
    }

    /// Prints one cell and tells whether the cursor is certainly where it should be.
    fn cell(&mut self, cell: &Cell, whole: bool) -> bool {
        self.pen(cell);
        let character = character(cell, whole);
        let _ = write!(self.bytes, "{character}");
        let marks = cell.zerowidth().unwrap_or_default();
        let half = cell.flags.intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER) && !whole;
        if marks.is_empty() || half || self.plain {
            return has_certain_width(character);
        }
        for mark in marks {
            let _ = write!(self.bytes, "{mark}");
        }
        false
    }

    fn pen(&mut self, cell: &Cell) {
        if self.plain || same_pen(&self.pen, cell) {
            return;
        }
        let underline = cell.underline_color();
        if (self.pen.fg, self.pen.bg, attribute_flags(&self.pen), self.pen.underline_color())
            != (cell.fg, cell.bg, attribute_flags(cell), underline)
        {
            let _ = write!(self.bytes, "\x1b[{}m", attributes(cell));
            // On its own and with colons, so that terminals that do not know it can skip it.
            let _ = match underline {
                Some(Color::Spec(rgb)) => write!(self.bytes, "\x1b[58:2::{}:{}:{}m", rgb.r, rgb.g, rgb.b),
                Some(Color::Indexed(index)) => write!(self.bytes, "\x1b[58:5:{index}m"),
                Some(Color::Named(_)) | None => Ok(()),
            };
        }
        let link = cell.hyperlink();
        if self.pen.hyperlink() != link {
            let _ = match &link {
                Some(link) => write!(self.bytes, "\x1b]8;id={};{}\x1b\\", link.id(), link.uri()),
                None => write!(self.bytes, "\x1b]8;;\x1b\\"),
            };
        }
        self.pen = cell.clone();
    }

    /// Puts the cursor in place, with everything that belongs to it. `top` is the number of lines above
    /// the one that counts as the first.
    fn cursor(&mut self, grid: &Grid<Cell>, cursor: &Cursor<Cell>, top: usize) {
        let row = (cursor.point.line.0.max(0) as usize).saturating_sub(top) + 1;
        let column = cursor.point.column.0;
        let line = &grid[cursor.point.line][..];
        let last = line.len() - 1;
        if cursor.input_needs_wrap && column == last && !line[last].flags.contains(Flags::WRAPLINE) {
            // The next character goes to a new line. Only printing in the last column does that.
            let wide = is_wide(line, last - 1);
            let start = if wide { last - 1 } else { last };
            self.goto(row, start + 1);
            self.cell(&line[start], wide);
        } else {
            self.goto(row, column + 1);
        }
        self.pen(&cursor.template);
        self.charsets(&cursor.charsets);
    }

    fn charsets(&mut self, charsets: &Charsets) {
        for (index, slot) in
            [(CharsetIndex::G0, '('), (CharsetIndex::G1, ')'), (CharsetIndex::G2, '*'), (CharsetIndex::G3, '+')]
        {
            let set = match charsets[index] {
                StandardCharset::Ascii => 'B',
                StandardCharset::SpecialCharacterAndLineDrawing => '0',
            };
            let _ = write!(self.bytes, "\x1b{slot}{set}");
        }
    }

    fn tabs(&mut self, columns: impl Iterator<Item = usize>) {
        self.push(b"\x1b[3g");
        for column in columns {
            let _ = write!(self.bytes, "\x1b[1;{}H\x1bH", column + 1);
        }
    }

    /// Tab stops, saved cursor, scroll region and cursor, in an order where none disturbs another.
    fn setup(&mut self, model: &Model, state: &State) {
        let grid = model.term.grid();
        if let Some(tabs) = &state.tabs {
            self.tabs((0..tabs.len()).filter(|&column| tabs[column]));
        }
        // Some terminals keep only one saved cursor, and the alternate screen needs it to go back.
        if !state.alternate || model.alternate_saved {
            self.cursor(grid, &grid.saved_cursor, 0);
            self.push(b"\x1b7\x1b(B");
        }
        if let Some((top, bottom)) = state.margins {
            let _ = write!(self.bytes, "\x1b[{top};{bottom}r");
        }
        if state.origin {
            self.push(b"\x1b[?6h");
        }
        self.cursor(grid, &grid.cursor, if state.origin { model.margins.0 - 1 } else { 0 });
        self.push(match model.charset {
            CharsetIndex::G0 => b"\x0f",
            CharsetIndex::G1 => b"\x0e",
            CharsetIndex::G2 => b"\x1bn",
            CharsetIndex::G3 => b"\x1bo",
        });
        if state.insert {
            self.push(b"\x1b[4h");
        }
        if state.newline {
            self.push(b"\x1b[20h");
        }
    }

    /// The part around the cursor, for a window of another size.
    fn excerpt(&mut self, grid: &Grid<Cell>, window: super::Size, hint: &str) {
        let cursor = grid.cursor.point;
        let rows = window.rows.min(grid.screen_lines());
        let columns = window.cols.min(grid.columns());
        let top = (cursor.line.0.max(0) as usize + 1).saturating_sub(rows);
        let left = (cursor.column.0 + 1).saturating_sub(columns);
        for row in 0..rows {
            let cells = &grid[Line((top + row) as i32)][Column(left)..Column(left + columns)];
            let end = cells.iter().rposition(|cell| !is_blank(cell)).map_or(0, |last| last + 1);
            self.goto(row + 1, 1);
            self.cells(cells, end);
            if end < window.cols {
                self.pen(&Cell::default());
                self.push(b"\x1b[K");
            }
        }
        self.pen(&Cell::default());
        if rows < window.rows {
            self.goto(rows + 1, 1);
            self.push(b"\x1b[J");
            self.goto(window.rows, 1);
            let hint: String = hint.chars().take(window.cols - 1).collect();
            let _ = write!(self.bytes, "\x1b[2m{hint}\x1b[0m");
        }
        self.goto(cursor.line.0.max(0) as usize - top + 1, cursor.column.0 - left + 1);
    }
}
