//! What every part of the window shares.

use crate::client::{Answer, Client, Failure, Link};
use crate::format::Clock;
use crate::icons::Icons;
use crate::strings;
use crate::text;
use gtk::gio::prelude::*;
use gtk::glib;
use lk_proto::ipc::{AppState, Command};
use std::sync::Arc;

pub struct Context {
    pub app: adw::Application,
    pub client: Client,
    pub icons: Icons,
    /// Set in the demo mode, so that its pictures are always the same.
    pub fixed_time: Option<u64>,
}

impl Context {
    pub fn clock(&self) -> Clock {
        #[cfg(any(test, feature = "demo"))]
        if let Some(now) = self.fixed_time {
            return Clock::utc(now);
        }
        Clock::system()
    }

    pub fn is_demo(&self) -> bool {
        self.fixed_time.is_some()
    }

    pub fn state(&self) -> Option<Arc<AppState>> {
        match self.client.link() {
            Link::Online(state) => Some(state),
            _ => None,
        }
    }

    /// Sends a command. The program does not end before the answer is there, even when the last window is closed.
    pub fn run(&self, command: Command, then: impl FnOnce(Answer) + 'static) {
        let client = self.client.clone();
        let hold = self.app.hold();
        glib::spawn_future_local(async move {
            then(client.run_and_refresh(command).await);
            drop(hold);
        });
    }
}

/// `what` failed; one sentence about why, if that is known.
pub fn explain(what: &str, failure: &Failure) -> String {
    match failure {
        Failure::Offline => strings::NOT_RUNNING.into(),
        Failure::NoAnswer => format!("{what} {}", strings::NO_ANSWER),
        Failure::TooBig => format!("{what} {}", strings::TOO_MUCH),
        Failure::Refused(told) => format!("{what} {}", text::sentence(told)).trim_end().to_owned(),
    }
}
