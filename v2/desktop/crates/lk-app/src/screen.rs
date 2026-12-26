//! Which of the window's big states is shown, from the link to the daemon over time.

use crate::client::Link;
use lk_proto::ipc::AppState;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// A restarting service is back within this time; until then the last state stays, greyed out.
const RESTART_GRACE: Duration = Duration::from_secs(3);
/// At start nothing is shown for a moment instead of a wrong page.
const START_GRACE: Duration = Duration::from_millis(1200);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Blank,
    Main {
        stale: bool,
    },
    NoPhone {
        stale: bool,
    },
    Stopped,
    /// One of the two was updated while the other was running.
    Mismatch {
        daemon_is_newer: bool,
    },
}

pub struct Screens {
    state: Option<Arc<AppState>>,
    link: Link,
    since: Instant,
}

impl Screens {
    pub fn new(now: Instant) -> Self {
        Self { state: None, link: Link::Connecting, since: now }
    }

    pub fn update(&mut self, link: Link, now: Instant) {
        if std::mem::discriminant(&link) != std::mem::discriminant(&self.link) {
            self.since = now;
        }
        if let Link::Online(state) = &link {
            self.state = Some(state.clone());
        }
        self.link = link;
    }

    /// The last state the daemon reported, also while it is away.
    pub fn state(&self) -> Option<&Arc<AppState>> {
        self.state.as_ref()
    }

    pub fn is_online(&self) -> bool {
        matches!(self.link, Link::Online(_))
    }

    pub fn screen(&self, now: Instant) -> Screen {
        let away = now.duration_since(self.since);
        let stale = match self.link {
            Link::Mismatch { daemon_is_newer } => return Screen::Mismatch { daemon_is_newer },
            Link::Online(_) => false,
            Link::Connecting if self.state.is_none() && away < START_GRACE => return Screen::Blank,
            Link::Connecting | Link::Offline if self.state.is_none() || away >= RESTART_GRACE => {
                return Screen::Stopped;
            }
            Link::Connecting | Link::Offline => true,
        };
        match &self.state {
            Some(state) if state.phones.is_empty() => Screen::NoPhone { stale },
            _ => Screen::Main { stale },
        }
    }

    /// When to look again although nothing arrived.
    pub fn next_change(&self, now: Instant) -> Option<Duration> {
        let limit = match self.screen(now) {
            Screen::Blank => START_GRACE,
            Screen::Main { stale: true } | Screen::NoPhone { stale: true } => RESTART_GRACE,
            _ => return None,
        };
        Some(limit.saturating_sub(now.duration_since(self.since)) + Duration::from_millis(10))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    fn online() -> Link {
        Link::Online(Arc::new(fixtures::state()))
    }

    #[test]
    fn start_without_a_service() {
        let start = Instant::now();
        let mut screens = Screens::new(start);
        assert_eq!(screens.screen(start), Screen::Blank);
        assert!(screens.next_change(start).is_some());
        assert_eq!(screens.screen(start + START_GRACE), Screen::Stopped);
        screens.update(Link::Offline, start);
        assert_eq!(screens.screen(start), Screen::Stopped);
        assert_eq!(screens.next_change(start), None);
    }

    #[test]
    fn a_restart_keeps_the_last_state_for_a_while() {
        let start = Instant::now();
        let mut screens = Screens::new(start);
        screens.update(online(), start);
        assert_eq!(screens.screen(start), Screen::Main { stale: false });
        let lost = start + Duration::from_secs(60);
        screens.update(Link::Offline, lost);
        screens.update(Link::Offline, lost + Duration::from_secs(1));
        assert_eq!(screens.screen(lost + Duration::from_secs(2)), Screen::Main { stale: true });
        let wait = screens.next_change(lost + Duration::from_secs(2)).unwrap_or_default();
        assert_eq!(screens.screen(lost + Duration::from_secs(2) + wait), Screen::Stopped);
        screens.update(online(), lost + Duration::from_secs(9));
        assert_eq!(screens.screen(lost + Duration::from_secs(9)), Screen::Main { stale: false });
    }

    #[test]
    fn without_phones_and_with_another_version() {
        let start = Instant::now();
        let mut screens = Screens::new(start);
        let mut state = fixtures::state();
        state.phones.clear();
        screens.update(Link::Online(Arc::new(state)), start);
        assert_eq!(screens.screen(start), Screen::NoPhone { stale: false });
        screens.update(Link::Mismatch { daemon_is_newer: true }, start);
        assert_eq!(screens.screen(start), Screen::Mismatch { daemon_is_newer: true });
    }
}
