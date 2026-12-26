//! Alacritty's terminal, plus the state it keeps private or does not track, and corrections where it
//! differs from xterm, VTE and libvterm.

use super::Size;
use super::state::Cursor;
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::{Cell, CellExtra, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{
    Attr, CharsetIndex, ClearMode, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, LineClearMode, Mode, ModifyOtherKeys, NamedMode, NamedPrivateMode, PrivateMode, Rgb,
    StandardCharset, TabulationClearMode,
};
use std::collections::BTreeMap;
use std::sync::Arc;

const MAX_TITLE_BYTES: usize = 1024;
const MAX_TITLE_STACK: usize = 16;
const MAX_KEYBOARD_STACK: usize = 32;
/// Combining characters in one cell. Without a limit a program could grow a cell for ever.
const MAX_MARKS: usize = 16;
const MAX_OTHER_MODES: usize = 64;

pub(super) type Title = Option<Arc<str>>;

pub(super) struct Model {
    pub(super) term: Term<VoidListener>,
    pub(super) tabs: Vec<bool>,
    /// First and last line of the scroll region, counted from 1.
    pub(super) margins: (usize, usize),
    pub(super) title: Title,
    pub(super) title_stack: Vec<Title>,
    pub(super) charset: CharsetIndex,
    /// Kitty keyboard flags: the stack of the current screen, and that of the other one.
    pub(super) keyboard: Vec<KeyboardModes>,
    pub(super) other_keyboard: Vec<KeyboardModes>,
    pub(super) modify_other_keys: u8,
    pub(super) cursor: Cursor,
    pub(super) mouse_encoding: Option<u16>,
    pub(super) synchronized: bool,
    /// The program saved a cursor since it entered the alternate screen.
    pub(super) alternate_saved: bool,
    /// Private modes the program set that Alacritty ignores but another terminal may not.
    pub(super) other_modes: BTreeMap<u16, bool>,
}

/// Removes what no other terminal has after its lines were moved.
pub(super) fn tidy(grid: &mut Grid<Cell>) {
    let (bottom, last) = (grid.bottommost_line(), grid.last_column());
    // The cursor in the middle of a line with a line break due.
    for cursor in [&mut grid.cursor, &mut grid.saved_cursor] {
        cursor.input_needs_wrap &= cursor.point.column == last;
    }
    // A line that goes on below the screen.
    grid[bottom][last].flags.remove(Flags::WRAPLINE);
}

impl Model {
    pub(super) fn new(config: Config, size: Size) -> Self {
        Self {
            term: Term::new(config, &size, VoidListener),
            tabs: default_tabs(size.cols),
            margins: (1, size.rows),
            title: None,
            title_stack: Vec::new(),
            charset: CharsetIndex::G0,
            keyboard: Vec::new(),
            other_keyboard: Vec::new(),
            modify_other_keys: 0,
            cursor: Cursor::default(),
            mouse_encoding: None,
            synchronized: false,
            alternate_saved: false,
            other_modes: BTreeMap::new(),
        }
    }

    pub(super) fn has(&self, mode: TermMode) -> bool {
        self.term.mode().contains(mode)
    }

    pub(super) fn size(&self) -> Size {
        Size { cols: self.term.columns(), rows: self.term.screen_lines() }
    }

    pub(super) fn resize(&mut self, size: Size) {
        if self.size() == size {
            return;
        }
        self.term.resize(size);
        tidy(self.term.grid_mut());
        self.on_main(tidy);
        self.tabs.truncate(size.cols);
        let known = self.tabs.len();
        self.tabs.extend(default_tabs(size.cols).into_iter().skip(known));
        self.margins = (1, size.rows);
    }

    /// Runs `act` on the main screen, also while the alternate one is active. Alacritty does not give
    /// access to the hidden screen, so it is swapped in for a moment.
    pub(super) fn on_main<T>(&mut self, act: impl FnOnce(&mut Grid<Cell>) -> T) -> T {
        if !self.has(TermMode::ALT_SCREEN) {
            return act(self.term.grid_mut());
        }
        // Swapping back clears the alternate screen, so keep a copy. It is small: it has no history.
        // It also saves the cursor of the main screen, which was done before when the program switched.
        let alternate = self.term.grid().clone();
        self.term.swap_alt();
        let result = act(self.term.grid_mut());
        self.term.swap_alt();
        *self.term.grid_mut() = alternate;
        result
    }

    fn set_alternate(&mut self, on: bool) {
        if on != self.has(TermMode::ALT_SCREEN) {
            self.term.swap_alt();
            self.alternate_saved = false;
            std::mem::swap(&mut self.keyboard, &mut self.other_keyboard);
            self.enter_region();
        }
    }

    /// In origin mode the cursor cannot be outside of the scroll region.
    fn enter_region(&mut self) {
        let line = self.term.grid().cursor.point.line.0 + 1;
        if self.has(TermMode::ORIGIN) && !(self.margins.0 as i32..=self.margins.1 as i32).contains(&line) {
            self.goto_col(self.column());
        }
    }

    pub(super) fn soft_reset(&mut self) {
        let point = self.term.grid().cursor.point;
        self.term.unset_private_mode(NamedPrivateMode::CursorKeys.into());
        self.term.unset_private_mode(NamedPrivateMode::Origin.into());
        self.term.set_private_mode(NamedPrivateMode::LineWrap.into());
        self.term.set_private_mode(NamedPrivateMode::ShowCursor.into());
        self.term.unset_mode(NamedMode::Insert.into());
        self.term.unset_keypad_application_mode();
        self.set_scrolling_region(1, None);
        self.set_active_charset(CharsetIndex::G0);
        let grid = self.term.grid_mut();
        grid.saved_cursor = Default::default();
        grid.cursor = Default::default();
        grid.cursor.point = point;
    }

    fn column(&self) -> usize {
        self.term.grid().cursor.point.column.0
    }

    /// Moves to a line of the screen. `Term::goto` counts from the scroll region in origin mode, and
    /// Alacritty also uses it for relative movements, which then end up in the wrong line.
    fn move_to(&mut self, line: i32, column: usize) {
        let top = if self.has(TermMode::ORIGIN) { self.margins.0 as i32 - 1 } else { 0 };
        self.term.goto((line - top).max(0), column);
    }

    /// Up and down stop at the edge of the scroll region, unless the cursor is already outside of it.
    fn move_lines(&mut self, delta: i32, column: usize) {
        let line = self.term.grid().cursor.point.line.0;
        let (top, bottom) = (self.margins.0 as i32 - 1, self.margins.1 as i32 - 1);
        let mut target = line.saturating_add(delta);
        if delta < 0 && line >= top {
            target = target.max(top);
        } else if delta > 0 && line <= bottom {
            target = target.min(bottom);
        }
        self.move_to(target, column);
    }

    /// The cell a combining character would go to, when it has no room for another one.
    fn full_cell(&self) -> Option<(Point, Option<Arc<CellExtra>>)> {
        let grid = self.term.grid();
        let mut point = grid.cursor.point;
        if !grid.cursor.input_needs_wrap {
            point.column = Column(point.column.saturating_sub(1));
        }
        if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) {
            point.column = Column(point.column.saturating_sub(1));
        }
        let cell = &grid[point];
        (marks(cell) >= MAX_MARKS).then(|| (point, cell.extra.clone()))
    }

    fn private_mode(&mut self, mode: PrivateMode, on: bool) {
        match mode.raw() {
            // Switching between 80 and 132 columns is off in every current terminal.
            3 => return,
            12 => return self.cursor.blink = Some(on),
            47 | 1047 | 1049 => return self.set_alternate(on),
            66 if on => return self.term.set_keypad_application_mode(),
            66 => return self.term.unset_keypad_application_mode(),
            1048 if on => return self.save_cursor_position(),
            1048 => return self.restore_cursor_position(),
            2026 => return self.synchronized = on,
            // Mouse encodings replace each other. Alacritty knows only the first two.
            1005 | 1006 if on => self.mouse_encoding = None,
            number @ (1015 | 1016) => {
                if on {
                    self.term.unset_private_mode(NamedPrivateMode::Utf8Mouse.into());
                    self.term.unset_private_mode(NamedPrivateMode::SgrMouse.into());
                    self.mouse_encoding = Some(number);
                } else if self.mouse_encoding == Some(number) {
                    self.mouse_encoding = None;
                }
                return;
            }
            // So do the mouse modes, and Alacritty does not know the oldest.
            1000 | 1002 | 1003 if on => drop(self.other_modes.remove(&9)),
            9 if on => {
                self.term.unset_private_mode(NamedPrivateMode::ReportMouseClicks.into());
                self.term.unset_private_mode(NamedPrivateMode::ReportCellMouseMotion.into());
                self.term.unset_private_mode(NamedPrivateMode::ReportAllMouseMotion.into());
            }
            _ => (),
        }
        if let PrivateMode::Unknown(number) = mode {
            if self.other_modes.len() < MAX_OTHER_MODES || self.other_modes.contains_key(&number) {
                self.other_modes.insert(number, on);
            }
        } else if on {
            self.term.set_private_mode(mode);
        } else {
            self.term.unset_private_mode(mode);
        }
    }
}

fn marks(cell: &Cell) -> usize {
    cell.zerowidth().map_or(0, <[char]>::len)
}

pub(super) fn default_tabs(columns: usize) -> Vec<bool> {
    (0..columns).map(|column| column % 8 == 0).collect()
}

/// Text that is repeated inside a sequence must not be able to end it.
fn printable(mut text: String) -> String {
    text.retain(|character| !character.is_control());
    text
}

// Actions without extra state go straight to Alacritty. Questions, bells and the clipboard keep the
// empty defaults of the trait: the output filter deals with them.
macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*);)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) { self.term.$name($($arg),*); })*
    };
}

impl Handler for Model {
    forward! {
        goto(line: i32, col: usize);
        insert_blank(count: usize);
        move_forward(cols: usize);
        move_backward(cols: usize);
        backspace();
        carriage_return();
        linefeed();
        newline();
        scroll_up(lines: usize);
        scroll_down(lines: usize);
        insert_blank_lines(lines: usize);
        delete_lines(lines: usize);
        erase_chars(count: usize);
        delete_chars(count: usize);
        move_forward_tabs(count: u16);
        clear_line(mode: LineClearMode);
        reverse_index();
        terminal_attribute(attr: Attr);
        set_mode(mode: Mode);
        unset_mode(mode: Mode);
        set_keypad_application_mode();
        unset_keypad_application_mode();
        configure_charset(index: CharsetIndex, charset: StandardCharset);
        set_color(index: usize, color: Rgb);
        reset_color(index: usize);
        decaln();
    }

    fn input(&mut self, c: char) {
        let full = if c.is_ascii() { None } else { self.full_cell() };
        self.term.input(c);
        if let Some((point, extra)) = full {
            let cell = &mut self.term.grid_mut()[point];
            if marks(cell) > MAX_MARKS {
                cell.extra = extra;
            }
        }
    }

    fn goto_line(&mut self, line: i32) {
        self.term.goto(line, self.column());
    }

    fn goto_col(&mut self, col: usize) {
        self.move_to(self.term.grid().cursor.point.line.0, col);
    }

    fn move_up(&mut self, lines: usize) {
        self.move_lines(-(lines as i32), self.column());
    }

    fn move_down(&mut self, lines: usize) {
        self.move_lines(lines as i32, self.column());
    }

    fn move_up_and_cr(&mut self, lines: usize) {
        self.move_lines(-(lines as i32), 0);
    }

    fn move_down_and_cr(&mut self, lines: usize) {
        self.move_lines(lines as i32, 0);
    }

    fn put_tab(&mut self, count: u16) {
        // Alacritty starts a new line here. Other terminals stay in the last column.
        if !self.term.grid().cursor.input_needs_wrap {
            self.term.put_tab(count);
        }
    }

    fn move_backward_tabs(&mut self, count: u16) {
        self.term.move_backward_tabs(count);
        self.term.grid_mut().cursor.input_needs_wrap = false;
    }

    fn save_cursor_position(&mut self) {
        self.alternate_saved = true;
        self.term.save_cursor_position();
    }

    fn restore_cursor_position(&mut self) {
        self.term.restore_cursor_position();
        self.enter_region();
    }

    fn clear_screen(&mut self, mode: ClearMode) {
        if matches!(mode, ClearMode::Above) && self.term.grid().cursor.point.line == 1 {
            // Alacritty forgets the first line when the cursor is on the second.
            self.term.grid_mut().reset_region(..Line(1));
        }
        self.term.clear_screen(mode);
    }

    fn set_title(&mut self, title: Option<String>) {
        self.title = title.map(printable).filter(|title| !title.is_empty()).map(|mut title| {
            let end = (0..=title.len().min(MAX_TITLE_BYTES)).rev().find(|&end| title.is_char_boundary(end));
            title.truncate(end.unwrap_or(0));
            title.into()
        });
    }

    fn push_title(&mut self) {
        if self.title_stack.len() == MAX_TITLE_STACK {
            self.title_stack.remove(0);
        }
        self.title_stack.push(self.title.clone());
    }

    fn pop_title(&mut self) {
        if let Some(title) = self.title_stack.pop() {
            self.title = title;
        }
    }

    fn set_hyperlink(&mut self, link: Option<Hyperlink>) {
        let link = link.map(|link| Hyperlink { id: link.id.map(printable), uri: printable(link.uri) });
        self.term.set_hyperlink(link);
    }

    fn set_active_charset(&mut self, index: CharsetIndex) {
        self.charset = index;
        self.term.set_active_charset(index);
    }

    fn set_cursor_style(&mut self, style: Option<CursorStyle>) {
        self.cursor = Cursor { shape: style.map(|style| style.shape), blink: style.map(|style| style.blinking) };
    }

    fn set_cursor_shape(&mut self, shape: CursorShape) {
        self.cursor.shape = Some(shape);
    }

    fn set_modify_other_keys(&mut self, mode: ModifyOtherKeys) {
        self.modify_other_keys = match mode {
            ModifyOtherKeys::Reset => 0,
            ModifyOtherKeys::EnableExceptWellDefined => 1,
            ModifyOtherKeys::EnableAll => 2,
        };
    }

    fn set_keyboard_mode(&mut self, flags: KeyboardModes, behavior: KeyboardModesApplyBehavior) {
        let current = self.keyboard.pop().unwrap_or(KeyboardModes::NO_MODE);
        self.keyboard.push(match behavior {
            KeyboardModesApplyBehavior::Replace => flags,
            KeyboardModesApplyBehavior::Union => current | flags,
            KeyboardModesApplyBehavior::Difference => current - flags,
        });
    }

    fn push_keyboard_mode(&mut self, flags: KeyboardModes) {
        if self.keyboard.len() == MAX_KEYBOARD_STACK {
            self.keyboard.remove(0);
        }
        self.keyboard.push(flags);
    }

    fn pop_keyboard_modes(&mut self, count: u16) {
        self.keyboard.truncate(self.keyboard.len().saturating_sub(count.into()));
    }

    fn set_horizontal_tabstop(&mut self) {
        let column = self.column();
        self.tabs[column] = true;
        self.term.set_horizontal_tabstop();
    }

    fn clear_tabs(&mut self, mode: TabulationClearMode) {
        let column = self.column();
        match mode {
            TabulationClearMode::Current => self.tabs[column] = false,
            TabulationClearMode::All => self.tabs.fill(false),
        }
        self.term.clear_tabs(mode);
    }

    fn set_tabs(&mut self, _: u16) {
        // Back to every 8 columns, the only distance there is a sequence for. Alacritty leaves it out.
        self.tabs = default_tabs(self.term.columns());
        self.term.clear_tabs(TabulationClearMode::All);
        let column = self.term.grid().cursor.point.column;
        for tab in (0..self.tabs.len()).step_by(8) {
            self.term.grid_mut().cursor.point.column = Column(tab);
            self.term.set_horizontal_tabstop();
        }
        self.term.grid_mut().cursor.point.column = column;
    }

    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        let rows = self.term.screen_lines();
        let (top, bottom) = (top.max(1), bottom.unwrap_or(rows).min(rows));
        if top < bottom {
            self.margins = (top, bottom);
            self.term.set_scrolling_region(top, Some(bottom));
        }
    }

    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, true);
    }

    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.private_mode(mode, false);
    }

    fn reset_state(&mut self) {
        let size = self.size();
        self.term.reset_state();
        self.tabs = default_tabs(size.cols);
        self.margins = (1, size.rows);
        self.title = None;
        self.title_stack.clear();
        self.charset = CharsetIndex::G0;
        self.keyboard.clear();
        self.other_keyboard.clear();
        self.modify_other_keys = 0;
        self.cursor = Cursor::default();
        self.mouse_encoding = None;
        self.synchronized = false;
        self.alternate_saved = false;
        self.other_modes.clear();
    }
}
