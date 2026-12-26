//! What goes on in a terminal, and when the user should hear about it (PROTOCOL.md 3.4).
//!
//! Time is always passed in, so that the rules can be tested without waiting.

mod foreground;

pub(crate) use foreground::{Foreground, clean};

use crate::filter::Notice;
use lk_proto::msg::{AlertKind, TermKind};
use std::time::{Duration, Instant};

/// Somebody who typed this recently is still looking at the terminal.
const LOOKING: Duration = Duration::from_secs(20);
/// A pause this long means that a program has stopped printing.
const QUIET: Duration = Duration::from_secs(4);
/// An AI tool that printed for less than this only answered a key press.
const WORKING: Duration = Duration::from_secs(8);
const LONG_COMMAND: Duration = Duration::from_secs(15);
/// A bell that rings all the time is one alert, not many.
const REPEAT: Duration = Duration::from_secs(60);
/// How often to look at the foreground process at most. Only after output or typing, never when the
/// terminal is idle.
const LOOK_INTERVAL: Duration = Duration::from_secs(1);

const MAX_TEXT: usize = 200;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Alert {
    pub(crate) kind: AlertKind,
    pub(crate) title: String,
    pub(crate) body: String,
    pub(crate) at: Instant,
}

/// Output without a longer pause.
#[derive(Clone, Copy)]
struct Burst {
    since: Instant,
    last: Instant,
    /// Its end was already dealt with.
    done: bool,
}

pub(crate) struct Activity {
    pub(crate) foreground: Foreground,
    pub(crate) pc_typed: Option<Instant>,
    /// The one open alert.
    pub(crate) alert: Option<Alert>,
    /// Somebody has the terminal in front of them on a phone.
    viewed: bool,
    /// When the shell started the command that is running, and what it is called.
    command: Option<(Instant, String)>,
    burst: Option<Burst>,
    looked: Option<Instant>,
    /// Look again: once right after something happened, and once a little later, because a new
    /// command needs a moment to start.
    looks_left: u8,
}

impl Activity {
    pub(crate) fn new(foreground: Foreground) -> Self {
        Self {
            foreground,
            pc_typed: None,
            alert: None,
            viewed: false,
            command: None,
            burst: None,
            looked: None,
            looks_left: 2,
        }
    }

    pub(crate) fn output(&mut self, now: Instant) {
        self.looks_left = 2;
        match &mut self.burst {
            Some(burst) if now.duration_since(burst.last) < QUIET => burst.last = now,
            burst => *burst = Some(Burst { since: now, last: now, done: false }),
        }
    }

    pub(crate) fn typed(&mut self, on_pc: bool, now: Instant) {
        self.looks_left = 2;
        self.alert = None;
        if on_pc {
            self.pc_typed = Some(now);
        }
    }

    pub(crate) fn set_viewed(&mut self, viewed: bool) {
        self.viewed = viewed;
        if viewed {
            self.alert = None;
        }
    }

    /// When to call `look` next.
    pub(crate) fn next_look(&self, now: Instant) -> Option<Instant> {
        (self.looks_left > 0).then(|| self.looked.map_or(now, |looked| looked + LOOK_INTERVAL))
    }

    pub(crate) fn look(&mut self, foreground: Option<Foreground>, now: Instant) {
        self.looked = Some(now);
        self.looks_left = self.looks_left.saturating_sub(1);
        let Some(foreground) = foreground else { return };
        let before = std::mem::replace(&mut self.foreground, foreground);
        let foreground = &self.foreground;
        match (before.kind == TermKind::Shell, foreground.kind == TermKind::Shell) {
            (true, false) => self.command = Some((now, foreground.label.clone())),
            (_, true) => {
                self.burst = None;
                if let Some((since, label)) = self.command.take()
                    && now.duration_since(since) >= LONG_COMMAND
                {
                    self.raise(AlertKind::Finished, format!("{label} finished"), None, now);
                }
            }
            (false, false) if before.group != foreground.group || before.kind != foreground.kind => {
                // A script goes on with its next program, or a wrapper turned out to run an AI tool.
                if foreground.kind == TermKind::Ai {
                    self.command = self.command.take().map(|(since, _)| (since, foreground.label.clone()));
                }
            }
            (false, false) => (),
        }
    }

    pub(crate) fn notice(&mut self, notice: Notice, now: Instant) {
        let text = match notice {
            Notice::Bell => None,
            Notice::Message(text) => Some(clean(&text, MAX_TEXT)).filter(|text| !text.trim().is_empty()),
        };
        let label = &self.foreground.label;
        let (kind, title) = match self.foreground.kind {
            // These tools ring the bell when they are done or have a question.
            TermKind::Ai => (AlertKind::NeedsInput, format!("{label} needs you")),
            TermKind::Shell => (AlertKind::Bell, "Terminal bell".into()),
            TermKind::Program => (AlertKind::Bell, format!("Bell from {label}")),
        };
        if self.alert.as_ref().is_none_or(|alert| now.duration_since(alert.at) >= REPEAT) {
            self.raise(kind, title, text, now);
        }
    }

    /// A command is running and printing.
    pub(crate) fn busy(&self, now: Instant) -> bool {
        self.foreground.kind != TermKind::Shell
            && self.burst.is_some_and(|burst| now.duration_since(burst.last) < QUIET)
    }

    /// When to call `tick` next: when the current output has been quiet for long enough.
    pub(crate) fn next_tick(&self) -> Option<Instant> {
        self.burst.filter(|burst| !burst.done).map(|burst| burst.last + QUIET)
    }

    pub(crate) fn tick(&mut self, now: Instant) {
        let Some(burst) = self.burst.as_mut().filter(|burst| !burst.done && now >= burst.last + QUIET) else { return };
        burst.done = true;
        let worked = burst.last.duration_since(burst.since) >= WORKING;
        if worked && self.foreground.kind == TermKind::Ai {
            let title = format!("{} needs you", self.foreground.label);
            self.raise(AlertKind::NeedsInput, title, None, now);
        }
    }

    fn raise(&mut self, kind: AlertKind, title: String, text: Option<String>, now: Instant) {
        if self.viewed || self.pc_typed.is_some_and(|typed| now.duration_since(typed) < LOOKING) {
            return;
        }
        let folder = folder(&self.foreground.cwd);
        let body = text.map_or_else(|| folder.clone(), |text| format!("{folder} · {text}"));
        self.alert = Some(Alert { kind, title, body, at: now });
    }

    /// "folder · program", which is how phones label the terminal.
    pub(crate) fn title(&self) -> String {
        format!("{} · {}", folder(&self.foreground.cwd), self.foreground.name)
    }
}

/// The last part of a path, or `~` for the home directory.
fn folder(path: &str) -> String {
    if std::env::var("HOME").is_ok_and(|home| home.trim_end_matches('/') == path && !path.is_empty()) {
        return "~".into();
    }
    path.rsplit('/').find(|part| !part.is_empty()).unwrap_or("/").to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A terminal with a clock that only moves when told to.
    struct Clock {
        activity: Activity,
        start: Instant,
    }

    impl Clock {
        fn new() -> Self {
            let shell = Foreground::shell(1, "bash", "/work/shop".into());
            Self { activity: Activity::new(shell), start: Instant::now() }
        }

        fn at(&self, seconds: f32) -> Instant {
            self.start + Duration::from_secs_f32(seconds)
        }

        fn look(&mut self, seconds: f32, kind: TermKind, label: &str) {
            let foreground = Foreground {
                group: if kind == TermKind::Shell { 1 } else { 2 },
                name: label.to_lowercase(),
                label: label.into(),
                cwd: "/work/shop".into(),
                kind,
            };
            self.activity.look(Some(foreground), self.at(seconds));
        }

        /// Output every second from `from` to `to`, and ticks as the host would do them.
        fn prints(&mut self, from: u32, to: u32) {
            for second in from..=to {
                self.activity.tick(self.at(second as f32));
                self.activity.output(self.at(second as f32));
            }
        }

        fn alert(&self) -> Option<(AlertKind, &str, &str)> {
            self.activity.alert.as_ref().map(|alert| (alert.kind, alert.title.as_str(), alert.body.as_str()))
        }
    }

    #[test]
    fn an_ai_tool_that_goes_quiet_after_working_needs_the_user() {
        let mut clock = Clock::new();
        clock.look(0.0, TermKind::Ai, "Claude");
        clock.prints(0, 8);
        assert_eq!(clock.activity.next_tick(), Some(clock.at(12.0)));
        clock.activity.tick(clock.at(11.9));
        assert_eq!(clock.alert(), None);
        clock.activity.tick(clock.at(12.0));
        assert_eq!(clock.alert(), Some((AlertKind::NeedsInput, "Claude needs you", "shop")));
        assert_eq!(clock.activity.next_tick(), None);

        // Typing clears it, and a short answer to a key is not work.
        clock.activity.typed(false, clock.at(20.0));
        assert_eq!(clock.alert(), None);
        clock.prints(21, 27);
        clock.activity.tick(clock.at(32.0));
        assert_eq!(clock.alert(), None);
        // A pause of less than four seconds does not end the work.
        clock.prints(40, 43);
        clock.prints(46, 49);
        clock.activity.tick(clock.at(53.0));
        assert!(clock.alert().is_some());
    }

    #[test]
    fn other_programs_may_go_quiet() {
        let mut clock = Clock::new();
        clock.look(0.0, TermKind::Program, "make");
        clock.prints(0, 30);
        clock.activity.tick(clock.at(40.0));
        assert_eq!(clock.alert(), None);
    }

    #[test]
    fn a_long_command_that_ends_is_reported() {
        let mut clock = Clock::new();
        clock.look(0.0, TermKind::Program, "make");
        clock.look(14.9, TermKind::Shell, "bash");
        assert_eq!(clock.alert(), None);
        clock.look(20.0, TermKind::Program, "make");
        // What it starts does not count as a new command.
        clock.activity.look(Some(Foreground { group: 7, ..clock.activity.foreground.clone() }), clock.at(30.0));
        clock.look(35.0, TermKind::Shell, "bash");
        assert_eq!(clock.alert(), Some((AlertKind::Finished, "make finished", "shop")));
    }

    #[test]
    fn bells_and_messages() {
        let mut clock = Clock::new();
        clock.activity.notice(Notice::Bell, clock.at(0.0));
        assert_eq!(clock.alert(), Some((AlertKind::Bell, "Terminal bell", "shop")));
        // More of them within a minute are the same alert.
        clock.activity.notice(Notice::Message("done".into()), clock.at(59.0));
        assert_eq!(clock.activity.alert.as_ref().unwrap().at, clock.at(0.0));
        clock.activity.notice(Notice::Message("done\n\u{202e}!".into()), clock.at(60.0));
        assert_eq!(clock.alert(), Some((AlertKind::Bell, "Terminal bell", "shop · done!")));

        clock.activity.typed(false, clock.at(61.0));
        clock.look(62.0, TermKind::Ai, "Codex");
        clock.activity.notice(Notice::Message("Approve?".into()), clock.at(63.0));
        assert_eq!(clock.alert(), Some((AlertKind::NeedsInput, "Codex needs you", "shop · Approve?")));
        // A finished command replaces whatever was there.
        clock.look(80.0, TermKind::Shell, "bash");
        assert_eq!(clock.alert(), Some((AlertKind::Finished, "Codex finished", "shop")));
    }

    #[test]
    fn nobody_is_told_what_they_can_see() {
        let mut clock = Clock::new();
        clock.activity.typed(true, clock.at(0.0));
        clock.activity.notice(Notice::Bell, clock.at(19.9));
        assert_eq!(clock.alert(), None);
        clock.activity.notice(Notice::Bell, clock.at(20.0));
        assert!(clock.alert().is_some());
        clock.activity.set_viewed(true);
        assert_eq!(clock.alert(), None);
        clock.activity.notice(Notice::Bell, clock.at(30.0));
        assert_eq!(clock.alert(), None);
        clock.activity.set_viewed(false);
        clock.activity.notice(Notice::Bell, clock.at(31.0));
        assert!(clock.alert().is_some());
    }

    #[test]
    fn an_idle_terminal_is_never_looked_at() {
        let mut clock = Clock::new();
        clock.activity.typed(true, clock.at(0.0));
        assert_eq!(clock.activity.next_look(clock.at(0.0)), Some(clock.at(0.0)));
        clock.look(0.0, TermKind::Shell, "bash");
        assert_eq!(clock.activity.next_look(clock.at(0.1)), Some(clock.at(1.0)));
        clock.look(1.0, TermKind::Program, "sleep");
        // The command runs without a sound: nothing to do until it prints or somebody types.
        assert_eq!(clock.activity.next_look(clock.at(2.0)), None);
        clock.activity.output(clock.at(500.0));
        assert_eq!(clock.activity.next_look(clock.at(500.0)), Some(clock.at(2.0)));
    }

    #[test]
    fn busy_means_running_and_printing() {
        let mut clock = Clock::new();
        clock.activity.output(clock.at(0.0));
        assert!(!clock.activity.busy(clock.at(0.0)));
        clock.look(1.0, TermKind::Program, "make");
        assert!(clock.activity.busy(clock.at(3.9)));
        assert!(!clock.activity.busy(clock.at(4.0)));
    }

    #[test]
    fn titles() {
        assert_eq!(Clock::new().activity.title(), "shop · bash");
        assert_eq!(folder("/"), "/");
        assert_eq!(folder(""), "/");
    }
}
