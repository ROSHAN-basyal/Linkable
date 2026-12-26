//! One viewer of a shared terminal.

use crate::Size;
use crate::screen::History;
use crate::wire::{self, LocalResize, LocalSize, Queue, Reader, With};
use lk_proto::msg::{FromHost, Owner, ViewerKind};
use lk_proto::{MAX_PAYLOAD, kind};
use std::io;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

/// A connection that does not say what it wants is closed after this time.
const HANDSHAKE: Duration = Duration::from_secs(2);

pub(super) struct Connection {
    pub(super) stream: UnixStream,
    pub(super) reader: Reader,
    pub(super) writer: Queue,
    /// `None` until it has introduced itself.
    pub(super) role: Option<ViewerKind>,
    /// This phone has this terminal page in front of it.
    pub(super) viewing: bool,
    pub(super) introduce_by: Instant,
    /// The size of its window or screen, before any limits.
    pub(super) window: Size,
    /// It cannot go on from what it has. It gets no output until its snapshot is sent, which happens
    /// when everything before that has left.
    pub(super) needs_snapshot: bool,
    /// Lines that this PC window may not have. `None` when it has everything that was sent.
    pub(super) missing: Option<History>,
    /// After which snapshot it had everything for the last time. `None`: not exactly known.
    pub(super) since: Option<u64>,
    /// How many snapshots were sent.
    pub(super) snapshots: u64,
    /// Output was left out since the last snapshot.
    pub(super) gap: bool,
    /// How many bytes of output were sent, and what the PC window said when it was resized.
    pub(super) sent: u64,
    pub(super) resized: LocalResize,
    /// The window got another size since the last snapshot, so its terminal has moved the text.
    pub(super) moved: bool,
    /// It has not seen the beginning of the long sequence that is passing through.
    pub(super) skips_sequence: bool,
    /// When something last left for this viewer, or when the first byte began to wait.
    pub(super) active: Instant,
}

impl Connection {
    pub(super) fn new(stream: UnixStream, now: Instant) -> Self {
        Self {
            stream,
            reader: Reader::default(),
            writer: Queue::default(),
            role: None,
            viewing: false,
            introduce_by: now + HANDSHAKE,
            window: Size { cols: 0, rows: 0 },
            needs_snapshot: false,
            missing: None,
            since: Some(0),
            snapshots: 0,
            gap: true,
            sent: 0,
            resized: LocalResize::default(),
            moved: false,
            skips_sequence: false,
            active: now,
        }
    }

    pub(super) fn is(&self, role: ViewerKind) -> bool {
        self.role == Some(role)
    }

    /// Shows the screen, unlike an observer.
    pub(super) fn is_interactive(&self) -> bool {
        self.is(ViewerKind::Pc) || self.is(ViewerKind::Phone)
    }

    /// Follows the output right now.
    pub(super) fn follows(&self) -> bool {
        self.is_interactive() && !self.needs_snapshot
    }

    pub(super) fn push(&mut self, bytes: Vec<u8>, now: Instant) {
        if self.writer.is_empty() {
            self.active = now;
        }
        self.writer.push(bytes);
    }

    /// Sends what the other side takes without waiting. Fails when it is gone.
    pub(super) fn flush(&mut self, now: Instant) -> io::Result<()> {
        if self.writer.write(&mut self.stream, 256 * 1024)? {
            self.active = now;
        }
        Ok(())
    }

    /// Where the PC terminal has put the cursor after a resize, if nothing was printed since.
    pub(super) fn cursor_row(&self) -> Option<u16> {
        let current = self.is(ViewerKind::Pc) && self.missing.is_none() && self.resized.seen == self.sent;
        self.resized.row.filter(|_| current)
    }

    pub(super) fn push_snapshot(
        &mut self,
        size: Size,
        owner: Owner,
        bytes: &[u8],
        local: LocalSize,
        now: Instant,
    ) -> io::Result<()> {
        let message = FromHost::Size { cols: size.cols, rows: size.rows, owner };
        let announcement =
            if self.is(ViewerKind::Pc) { wire::json(&With { message, local }) } else { wire::json(&message) }?;
        let mut frames = vec![announcement];
        // At least one part, also when there is nothing to say.
        let mut parts = bytes.chunks(MAX_PAYLOAD - 4).peekable();
        loop {
            let part = parts.next().unwrap_or_default();
            let more = parts.peek().is_some();
            let cols = if more { size.cols | 0x8000 } else { size.cols };
            let header = [cols.to_be_bytes(), size.rows.to_be_bytes()].concat();
            frames.push(wire::frame(kind::SNAPSHOT, [&header, part].concat())?);
            if !more {
                break;
            }
        }
        self.active = now;
        self.snapshots += 1;
        self.writer.push_snapshot(frames);
        Ok(())
    }
}
