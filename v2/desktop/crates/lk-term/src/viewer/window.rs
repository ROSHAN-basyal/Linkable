//! What the PC window shows, and the bytes that get it there. No input or output happens here.
//!
//! While the shared screen has the size of the window, the program's output goes to the terminal
//! untouched, exactly as without Linkable, and the terminal wraps its lines by itself when the window
//! gets another size. While the screen has the size of a phone, the window shows a picture of it on
//! its alternate screen.

use crate::Size;
use crate::screen::{Screen, State, Terminal};
use crate::wire::LocalSize;
use lk_proto::msg::Owner;

enum Shown {
    /// The terminal has the same state as the shared screen.
    Direct {
        /// The terminal wrapped the lines below a full screen program again.
        unchecked: bool,
    },
    Indirect(Box<Indirect>),
}

struct Indirect {
    terminal: Terminal,
    /// What the main screen of the terminal was a copy of. `None`: of the current one, and it only has to
    /// be painted in another place.
    below: Option<Screen>,
    /// The window got another size since then, so only the terminal knows where the cursor is now.
    moved: bool,
    row: Option<u16>,
    /// Rows at the beginning of the new screen, or above it, that are above the old one.
    seen: u16,
    /// The new screen, with the lines above it, begins where the old one ended.
    fits: bool,
}

#[derive(PartialEq)]
enum Question {
    None,
    Due,
    Asked,
}

pub(super) struct Window {
    size: Size,
    /// The shared screen as the host describes it.
    screen: Screen,
    shown: Shown,
    /// A snapshot that has not arrived completely.
    incoming: Option<Screen>,
    /// The host has described everything that a copy needs. Otherwise only a picture is possible.
    complete: bool,
    outdated: bool,
    /// How many snapshots there were, and the last one after which the window had everything.
    snapshots: u64,
    followed: u64,
    /// The host has to know about that one.
    confirm: bool,
    question: Question,
    /// The terminal tells where its cursor is.
    answers: bool,
    owner: Owner,
    /// Shown below the picture when there is room.
    hint: String,
}

impl Window {
    /// `row` is where the cursor is. `fresh`: the shared terminal starts right there, empty.
    pub(super) fn new(size: Size, row: Option<u16>, fresh: bool, hint: String) -> Self {
        let begin = |size: Size| {
            let mut screen = Screen::new(size);
            screen.begin_below(row.map_or(if fresh { 0 } else { size.rows }, |row| row - 1));
            screen
        };
        let shown = if fresh && size == size.clamped() {
            Shown::Direct { unchecked: false }
        } else {
            let terminal = Terminal { size, state: State::default(), older: 0 };
            Shown::Indirect(Box::new(Indirect {
                terminal,
                below: Some(begin(size)),
                moved: false,
                row,
                seen: 0,
                fits: true,
            }))
        };
        Self {
            size,
            screen: begin(size.clamped()),
            shown,
            incoming: None,
            complete: false,
            outdated: false,
            snapshots: 0,
            followed: 0,
            confirm: false,
            question: Question::None,
            answers: row.is_some(),
            owner: Owner::None,
            hint,
        }
    }

    pub(super) fn set_owner(&mut self, owner: Owner) {
        self.owner = owner;
    }

    /// The snapshot after which the window has everything, if the host does not know about it yet.
    pub(super) fn has_followed(&mut self) -> Option<u64> {
        std::mem::take(&mut self.confirm).then_some(self.followed)
    }

    fn follow(&mut self) {
        self.followed = self.snapshots;
        self.confirm = true;
    }

    pub(super) fn is_direct(&self) -> bool {
        matches!(self.shown, Shown::Direct { .. })
    }

    /// Whether the host should know where the terminal puts the cursor when the window changes.
    pub(super) fn has_position(&self) -> bool {
        self.answers && self.is_direct() && !self.screen.is_alternate()
    }

    /// The row on the screen for a row that the terminal has reported.
    pub(super) fn absolute(&self, row: u16) -> u16 {
        let above = if self.is_direct() { self.screen.cursor().0 - self.screen.cursor_report().0 } else { 0 };
        row.saturating_add(above)
    }

    pub(super) fn has_utf8_mouse(&self) -> bool {
        self.screen.private_mode(1005) == 1
    }

    /// Program output. Returns whether it belongs on the terminal as it is.
    pub(super) fn output(&mut self, bytes: &[u8]) -> bool {
        self.screen.advance(bytes);
        match &mut self.shown {
            Shown::Direct { unchecked } => {
                if *unchecked && !self.screen.is_alternate() {
                    *unchecked = false;
                    self.check();
                }
                true
            }
            Shown::Indirect(_) => {
                self.outdated = true;
                false
            }
        }
    }

    /// A part of a snapshot.
    pub(super) fn snapshot(&mut self, size: Size, bytes: &[u8], more: bool, local: LocalSize) {
        let mut screen = self.incoming.take().unwrap_or_else(|| Screen::new(size));
        screen.advance(bytes);
        if more {
            self.incoming = Some(screen);
            return;
        }
        screen.mark_older(local.older);
        self.snapshots += 1;

        // A resize ends scroll regions here, but not in every terminal.
        let same_state = self.screen.state() == screen.state();
        if let Shown::Direct { unchecked } = &mut self.shown
            && !local.gap
            && same_state
        {
            // The terminal has everything, and has done with it what it does without Linkable.
            if size == self.size {
                *unchecked = screen.is_alternate();
                self.screen = screen;
                self.follow();
                if !self.screen.is_alternate() {
                    self.check();
                }
                return;
            }
            // The window has changed once more, and the host will follow.
            if self.owner == Owner::You && size != self.size.clamped() {
                self.screen = screen;
                self.follow();
                return;
            }
        }
        let below = |mut screen: Screen, size: Size| {
            // From here on the host sends only what is new.
            screen.mark_seen();
            screen.resize(size);
            Some(screen)
        };
        let before = std::mem::replace(&mut self.screen, screen);
        match &mut self.shown {
            Shown::Direct { .. } => {
                self.shown = Shown::Indirect(Box::new(Indirect {
                    terminal: Terminal { size: self.size, state: before.state(), older: 0 },
                    moved: before.size() != self.size,
                    row: None,
                    below: below(before, self.size),
                    seen: 0,
                    fits: true,
                }));
            }
            Shown::Indirect(shown) if shown.below.is_none() => shown.below = below(before, self.size),
            Shown::Indirect(_) => (),
        }
        if let Shown::Indirect(shown) = &mut self.shown {
            shown.seen = local.seen;
            shown.fits = local.since == Some(self.followed);
        }
        self.complete = local.whole;
        self.outdated = true;
        self.ask_for_copy();
    }

    /// The window has another size now.
    pub(super) fn resized(&mut self, size: Size) {
        self.size = size;
        if matches!(&self.shown, Shown::Indirect(shown) if shown.below.is_none()) {
            // The host counts on it that this window has everything, so it must go on to get the output.
            // The snapshot for the new size leads to another look at the cursor.
            self.shown = Shown::Direct { unchecked: false };
            (self.complete, self.outdated) = (false, false);
        }
        if let Shown::Indirect(shown) = &mut self.shown {
            shown.terminal.size = size;
            shown.moved = true;
            shown.row = None;
            if let Some(below) = &mut shown.below {
                below.resize(size);
            }
            self.outdated = true;
        }
        // The answer to an open question would be about the old size.
        self.question = Question::None;
        self.ask_for_copy();
    }

    fn check(&mut self) {
        if self.answers {
            self.question = Question::Due;
        }
    }

    fn can_copy(&self) -> bool {
        self.complete && self.size == self.screen.size()
    }

    fn ask_for_copy(&mut self) {
        if let Shown::Indirect(shown) = &self.shown
            && shown.moved
            && shown.row.is_none()
            && self.can_copy()
        {
            self.check();
        }
    }

    /// What to send to the terminal to find out where its cursor is. `located` takes the answer.
    pub(super) fn question(&mut self) -> Option<Vec<u8>> {
        if self.question != Question::Due {
            return None;
        }
        self.question = Question::Asked;
        let mut bytes = Vec::new();
        if let Shown::Indirect(shown) = &mut self.shown {
            bytes = shown.terminal.show_main();
        }
        bytes.extend_from_slice(b"\x1b[6n");
        Some(bytes)
    }

    /// Nothing else from the host may be handled before the question is answered or the copy is
    /// painted: the host counts on it that every copy gets to the terminal.
    pub(super) fn is_waiting(&self) -> bool {
        self.question != Question::None || (self.outdated && self.can_copy())
    }

    /// The answer, or `None` when there was none in time.
    pub(super) fn located(&mut self, cursor: Option<(u16, u16)>) {
        if self.question != Question::Asked {
            return;
        }
        self.question = Question::None;
        let row = cursor.map(|(row, _)| row);
        match &mut self.shown {
            Shown::Indirect(shown) => {
                shown.row = row;
                // Do not ask again without an answer.
                shown.moved = false;
            }
            Shown::Direct { .. } => {
                if cursor.is_none_or(|cursor| cursor == self.screen.cursor()) {
                    return;
                }
                // Programs that put their text at absolute positions would paint in the wrong place.
                let terminal = Terminal { size: self.size, state: self.screen.state(), older: 0 };
                self.shown = Shown::Indirect(Box::new(Indirect {
                    terminal,
                    below: None,
                    moved: false,
                    row,
                    seen: 0,
                    fits: true,
                }));
                self.complete = true;
                self.outdated = true;
            }
        }
    }

    pub(super) fn is_outdated(&self) -> bool {
        self.outdated && self.question == Question::None
    }

    pub(super) fn repaint(&mut self) -> Vec<u8> {
        self.outdated = false;
        let copy = self.can_copy();
        let Shown::Indirect(shown) = &mut self.shown else { return Vec::new() };
        if !copy {
            let hint = if self.owner == Owner::You { "" } else { &self.hint };
            return self.screen.picture(&mut shown.terminal, hint);
        }
        let below = shown.below.as_mut().unwrap_or(&mut self.screen);
        let row = shown.row.unwrap_or_else(|| below.main_cursor().0);
        shown.terminal.older = if shown.fits {
            i32::from(row) - below.unseen_to_cursor() as i32 - i32::from(shown.seen)
        } else {
            // Keep everything. Better a few lines twice than lines that are missing.
            i32::from(row)
        };
        let bytes = self.screen.repaint(&mut shown.terminal);
        self.follow();
        self.shown = Shown::Direct { unchecked: false };
        self.complete = false;
        bytes
    }

    /// Gives the terminal back to the shell that was there before.
    pub(super) fn restore(self) -> Vec<u8> {
        let (terminal, mut main) = match self.shown {
            Shown::Direct { .. } => (Terminal { size: self.size, state: self.screen.state(), older: 0 }, self.screen),
            // The host is gone. Leave the window as it was before it showed a picture.
            Shown::Indirect(shown) => (shown.terminal, shown.below.unwrap_or(self.screen)),
        };
        let cursor = main.main_cursor();
        let mut bytes = terminal.restore(cursor);
        if cursor.1 > 1 {
            // Something was left on this line. A prompt behind it would be hard to find.
            bytes.extend_from_slice(b"\r\n");
        }
        bytes
    }
}
