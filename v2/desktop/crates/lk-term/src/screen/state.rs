//! How a terminal is set up, apart from its text, and the way from one setup to another.

use super::model::{Model, Title, default_tabs};
use alacritty_terminal::term::{TermMode, color};
use alacritty_terminal::vte::ansi::{CursorShape, KeyboardModes, NamedColor, Rgb};
use std::collections::BTreeMap;
use std::io::Write as _;

/// Private modes that Alacritty keeps as flags. Origin, keypad and the alternate screen are separate
/// because the order in which they are set matters.
const FLAGS: &[(u16, TermMode)] = &[
    (1, TermMode::APP_CURSOR),
    (7, TermMode::LINE_WRAP),
    (25, TermMode::SHOW_CURSOR),
    (1000, TermMode::MOUSE_REPORT_CLICK),
    (1002, TermMode::MOUSE_DRAG),
    (1003, TermMode::MOUSE_MOTION),
    (1004, TermMode::FOCUS_IN_OUT),
    (1005, TermMode::UTF8_MOUSE),
    (1006, TermMode::SGR_MOUSE),
    (1007, TermMode::ALTERNATE_SCROLL),
    (1042, TermMode::URGENCY_HINTS),
    (2004, TermMode::BRACKETED_PASTE),
];

/// Modes that are on in a terminal nobody has touched.
fn usually_on(mode: u16) -> bool {
    matches!(mode, 7 | 25 | 1007 | 1042)
}

/// The program's DECSCUSR and mode 12 choices. `None` means the user's own setting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Cursor {
    pub(super) shape: Option<CursorShape>,
    pub(super) blink: Option<bool>,
}

impl Cursor {
    /// The parameter of DECSCUSR.
    pub(super) fn number(self) -> u8 {
        let steady = match self.shape {
            Some(CursorShape::Underline) => 4,
            Some(CursorShape::Beam) => 6,
            Some(_) => 2,
            None => return 0,
        };
        steady - u8::from(self.blink == Some(true))
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct State {
    pub(super) alternate: bool,
    /// Private modes that are not as usual.
    modes: BTreeMap<u16, bool>,
    pub(super) origin: bool,
    pub(super) insert: bool,
    pub(super) newline: bool,
    pub(super) synchronized: bool,
    keypad: bool,
    /// The scroll region, unless it is the whole screen.
    pub(super) margins: Option<(usize, usize)>,
    /// Tab stops, unless they are every 8 columns.
    pub(super) tabs: Option<Vec<bool>>,
    cursor: Cursor,
    /// Kitty keyboard flags of the main screen and, while it is active, of the alternate one.
    main_keyboard: Vec<KeyboardModes>,
    alternate_keyboard: Vec<KeyboardModes>,
    modify_other_keys: u8,
    palette: BTreeMap<usize, (u8, u8, u8)>,
    pub(super) title: Title,
}

impl State {
    pub(super) fn of(model: &Model) -> Self {
        let mut modes: BTreeMap<u16, bool> =
            FLAGS.iter().map(|&(mode, flag)| (mode, model.has(flag))).chain(model.other_modes.clone()).collect();
        modes.extend(model.mouse_encoding.map(|mode| (mode, true)));
        modes.retain(|&mode, on| *on != usually_on(mode));

        let alternate = model.has(TermMode::ALT_SCREEN);
        let (main_keyboard, alternate_keyboard) =
            if alternate { (&model.other_keyboard, &model.keyboard) } else { (&model.keyboard, &Vec::new()) };
        let size = model.size();
        let colors = model.term.colors();
        Self {
            alternate,
            modes,
            origin: model.has(TermMode::ORIGIN),
            insert: model.has(TermMode::INSERT),
            newline: model.has(TermMode::LINE_FEED_NEW_LINE),
            synchronized: model.synchronized,
            keypad: model.has(TermMode::APP_KEYPAD),
            margins: Some(model.margins).filter(|&margins| margins != (1, size.rows)),
            tabs: Some(&model.tabs).filter(|&tabs| *tabs != default_tabs(size.cols)).cloned(),
            cursor: model.cursor,
            main_keyboard: main_keyboard.clone(),
            alternate_keyboard: alternate_keyboard.clone(),
            modify_other_keys: model.modify_other_keys,
            palette: (0..color::COUNT)
                .filter_map(|index| colors[index].map(|Rgb { r, g, b }| (index, (r, g, b))))
                .collect(),
            title: model.title.clone(),
        }
    }

    /// The state of a terminal that shows this one as a picture on its alternate screen.
    pub(super) fn into_picture(mut self, before: &Self) -> Self {
        self.modes.remove(&7);
        // Or the wheel would press arrow keys, which counts as typing.
        self.modes.insert(1007, false);
        if !self.alternate {
            self.alternate_keyboard = self.main_keyboard;
        }
        Self {
            alternate: true,
            origin: false,
            insert: false,
            newline: false,
            synchronized: false,
            margins: None,
            tabs: None,
            // The main screen is not touched.
            main_keyboard: before.main_keyboard.clone(),
            ..self
        }
    }

    pub(super) fn without_alternate(self) -> Self {
        Self { alternate: false, alternate_keyboard: Vec::new(), origin: false, margins: None, ..self }
    }

    pub(super) fn set_autowrap(&mut self) {
        self.modes.remove(&7);
    }

    /// The value of a mode that a program may ask for.
    pub(super) fn private_mode(&self, mode: u16) -> Option<bool> {
        match mode {
            6 => Some(self.origin),
            12 => Some(self.cursor.blink == Some(true)),
            47 | 1047 | 1049 => Some(self.alternate),
            66 => Some(self.keypad),
            2026 => Some(self.synchronized),
            5 | 9 => Some(self.mode(mode)),
            _ => FLAGS.iter().any(|(known, _)| *known == mode).then(|| self.mode(mode)),
        }
    }

    fn mode(&self, mode: u16) -> bool {
        self.modes.get(&mode).copied().unwrap_or_else(|| usually_on(mode))
    }

    /// Modes, keys and cursor style. None of them moves the cursor.
    pub(super) fn modes_from(&self, before: &Self, out: &mut Vec<u8>) {
        let mut changed: Vec<u16> = self.modes.keys().chain(before.modes.keys()).copied().collect();
        changed.sort_unstable();
        changed.dedup();
        changed.retain(|&mode| self.mode(mode) != before.mode(mode));
        // Switching one mouse mode off can end another one, so what goes off goes first.
        for on in [false, true] {
            for &mode in changed.iter().filter(|&&mode| self.mode(mode) == on) {
                let _ = write!(out, "\x1b[?{mode}{}", if on { 'h' } else { 'l' });
            }
        }
        if self.keypad != before.keypad {
            out.extend_from_slice(if self.keypad { b"\x1b=" } else { b"\x1b>" });
        }
        if self.cursor != before.cursor {
            let _ = write!(out, "\x1b[{} q", self.cursor.number());
            if let (None, Some(blink)) = (self.cursor.shape, self.cursor.blink) {
                let _ = write!(out, "\x1b[?12{}", if blink { 'h' } else { 'l' });
            }
        }
        if self.modify_other_keys != before.modify_other_keys {
            let _ = match self.modify_other_keys {
                0 => write!(out, "\x1b[>4m"),
                level => write!(out, "\x1b[>4;{level}m"),
            };
        }
    }

    /// Keyboard flags of the main or the alternate screen, whichever is active right now.
    pub(super) fn keyboard_from(&self, before: &Self, alternate: bool, out: &mut Vec<u8>) {
        let (old, new) = if alternate {
            (&before.alternate_keyboard, &self.alternate_keyboard)
        } else {
            (&before.main_keyboard, &self.main_keyboard)
        };
        if old == new {
            return;
        }
        if !old.is_empty() {
            let _ = write!(out, "\x1b[<{}u", old.len());
        }
        for flags in new {
            let _ = write!(out, "\x1b[>{}u", flags.bits());
        }
    }

    pub(super) fn palette_from(&self, before: &Self, out: &mut Vec<u8>) {
        /// Foreground, background and cursor are numbered behind the 256 colours.
        const DYNAMIC: usize = NamedColor::Foreground as usize;
        for &index in before.palette.keys().filter(|index| !self.palette.contains_key(index)) {
            let _ = match index.checked_sub(DYNAMIC) {
                Some(dynamic) => write!(out, "\x1b]{}\x1b\\", dynamic + 110),
                None => write!(out, "\x1b]104;{index}\x1b\\"),
            };
        }
        for (&index, color) in self.palette.iter().filter(|(index, color)| before.palette.get(index) != Some(color)) {
            let (r, g, b) = color;
            let _ = match index.checked_sub(DYNAMIC) {
                Some(dynamic) => write!(out, "\x1b]{}", dynamic + 10),
                None => write!(out, "\x1b]4;{index}"),
            };
            let _ = write!(out, ";rgb:{r:02x}/{g:02x}/{b:02x}\x1b\\");
        }
    }
}
