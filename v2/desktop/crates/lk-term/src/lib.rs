//! Linux PTY host and local terminal viewer.
#![cfg_attr(test, allow(clippy::unwrap_used))]

mod activity;
mod client;
mod filter;
mod host;
mod launch;
mod ownership;
mod screen;
mod socket;
mod sys;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
mod viewer;
mod wire;

pub use client::{attach, find, is_shared, list, set_shared, stop};
pub use host::run_host;
pub use launch::{HOST_COMMAND, Session, current, launch};
pub use viewer::{End, view};

/// The size of a terminal in cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Size {
    /// The nearest size that may be shared (PROTOCOL.md 4.3).
    fn clamped(self) -> Self {
        Self { cols: self.cols.clamp(10, 500), rows: self.rows.clamp(3, 300) }
    }
}
