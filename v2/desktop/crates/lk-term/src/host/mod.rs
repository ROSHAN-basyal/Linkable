//! The process behind one shared terminal. It owns the terminal and the shell in it, keeps a model
//! of the screen, and serves everybody who looks at it (PROTOCOL.md 4).
//!
//! One thread and one loop: no message can overtake another.

mod connection;
mod program;
#[cfg(test)]
mod tests;

use crate::Size;
use crate::activity::{Activity, Alert, Foreground, clean};
use crate::filter::{ColorReply, Colors, OutputEvent, OutputFilter};
use crate::launch::announce;
use crate::ownership::{Ownership, ViewerId};
use crate::screen::{History, Screen};
use crate::socket::Listener;
use crate::sys::{self, Signals};
use crate::wire::{self, Local, LocalAttach, LocalSize, PC_ONLY, QUEUE_LIMIT, Queue, TerminalFacts};
use base64::{Engine, engine::general_purpose::STANDARD};
use connection::Connection;
use lk_proto::msg::{FromHost, TermInfo, ToHost, ViewerKind};
use lk_proto::{Frame, kind};
use program::Program;
use std::collections::BTreeMap;
use std::io;
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The viewer that starts a terminal connects right away. If it does not, it has died.
const FIRST_VIEWER: Duration = Duration::from_secs(5);
/// Dragging a PC window edge gives many sizes. The program sees the last one.
const RESIZE_PAUSE: Duration = Duration::from_millis(50);
const RESIZE_AT_LATEST: Duration = Duration::from_millis(200);
const META_INTERVAL: Duration = Duration::from_millis(100);
/// `pc_typed_ago_ms` alone is no reason to send a message for every key.
const TYPED_INTERVAL: Duration = Duration::from_secs(1);
/// A program waits when this much has not reached the PC window yet. Little enough that Ctrl+C
/// stops a flood of output at once.
const PC_LIMIT: usize = 128 * 1024;
/// After this time a PC window that takes nothing does not hold up the phones any longer.
const PC_STUCK: Duration = Duration::from_secs(2);
/// How long viewers get to fetch the last messages.
const FAREWELL: Duration = Duration::from_secs(2);
const MAX_VIEWERS: usize = 32;

/// Runs in the detached process that `launch` starts.
pub fn run_host(id: &str, shared: bool) -> io::Result<()> {
    sys::ignore_hangup()?;
    let signals = Signals::new(&[libc::SIGTERM, libc::SIGINT, libc::SIGQUIT])?;
    let mut host = Host::new(id, Some(Listener::bind(id)?), Some(signals));
    host.shared = shared;
    host.run()
}

struct Resize {
    first: Instant,
    at: Instant,
}

struct Host {
    id: String,
    shared: bool,
    /// `None` when the terminal has ended.
    listener: Option<Listener>,
    signals: Option<Signals>,
    created: u64,
    started: Instant,
    program: Option<Program>,
    /// When the exit code was sent.
    ended: Option<Instant>,
    connections: BTreeMap<ViewerId, Connection>,
    next_id: ViewerId,
    ownership: Ownership,
    resize: Option<Resize>,
    screen: Screen,
    filter: OutputFilter,
    colors: Colors,
    /// Typed, but not yet read by the terminal.
    input: Queue,
    activity: Activity,
    /// What viewers know: the information, and when somebody typed on the PC.
    published: Option<(TermInfo, Option<Instant>)>,
    published_at: Option<Instant>,
    published_alert: Option<Alert>,
    /// There is no shell, because a test plays its part.
    #[cfg(test)]
    simulated: bool,
    /// How often lines may have been sent twice to a PC window.
    #[cfg(test)]
    repeats: usize,
}

impl Host {
    fn new(id: &str, listener: Option<Listener>, signals: Option<Signals>) -> Self {
        let cwd = std::env::current_dir().map(|cwd| clean(&cwd.to_string_lossy(), 4096)).unwrap_or_default();
        Self {
            id: id.to_owned(),
            shared: true,
            listener,
            signals,
            created: unix_ms(),
            started: Instant::now(),
            program: None,
            ended: None,
            connections: BTreeMap::new(),
            next_id: 0,
            ownership: Ownership::default(),
            resize: None,
            screen: Screen::new(Size { cols: 80, rows: 24 }),
            filter: OutputFilter::default(),
            colors: Colors::default(),
            input: Queue::default(),
            activity: Activity::new(Foreground::shell(0, "shell", cwd)),
            published: None,
            published_at: None,
            published_alert: None,
            #[cfg(test)]
            simulated: false,
            #[cfg(test)]
            repeats: 0,
        }
    }

    fn run(mut self) -> io::Result<()> {
        loop {
            let now = Instant::now();
            self.due(now)?;
            if let Some(ended) = self.ended {
                if now >= ended + FAREWELL || self.connections.values().all(|viewer| viewer.writer.is_empty()) {
                    return Ok(());
                }
            } else if self.program.is_none() && now >= self.started + FIRST_VIEWER {
                return Err(io::ErrorKind::TimedOut.into());
            }

            let (mut fds, ids) = self.interests();
            let wait = self.deadline(now).map(|at| at.saturating_duration_since(now));
            sys::poll(&mut fds, wait)?;
            let now = Instant::now();

            let [signals, listener, exit, terminal, viewers @ ..] = fds.as_slice() else { continue };
            if signals.revents != 0
                && let Some(signals) = &self.signals
                && signals.next().is_some()
            {
                self.end(now)?;
            }
            if listener.revents != 0 {
                self.accept(now);
            }
            for (&id, fd) in ids.iter().zip(viewers) {
                if fd.revents != 0 {
                    self.serve(id, fd.revents, now)?;
                }
            }
            if let Some(program) = &mut self.program {
                if exit.revents != 0 {
                    program.check_exit(now);
                }
                if terminal.revents & libc::POLLOUT != 0 {
                    program.write(&mut self.input);
                }
                if terminal.revents & !libc::POLLOUT != 0 {
                    let output = program.read(now);
                    self.output(&output, now)?;
                }
            }
        }
    }

    /// What to wait for: signals, new viewers, the exit of the shell, the terminal, all viewers.
    fn interests(&self) -> (Vec<libc::pollfd>, Vec<ViewerId>) {
        let or_none = |fd: Option<RawFd>| fd.unwrap_or(-1);
        let program = self.program.as_ref();
        let mut terminal = 0;
        if !self.is_held_up() {
            terminal |= libc::POLLIN;
        }
        if !self.input.is_empty() {
            terminal |= libc::POLLOUT;
        }
        let watched = program.filter(|program| terminal != 0 && program.is_open());
        let mut fds = vec![
            sys::poll_fd(or_none(self.signals.as_ref().map(AsRawFd::as_raw_fd)), libc::POLLIN),
            sys::poll_fd(or_none(self.listener.as_ref().map(|listener| listener.socket.as_raw_fd())), libc::POLLIN),
            sys::poll_fd(or_none(program.map(Program::exit_fd)), libc::POLLIN),
            sys::poll_fd(or_none(watched.map(Program::terminal)), terminal),
        ];
        for viewer in self.connections.values() {
            let mut events = 0;
            if self.input.len() < QUEUE_LIMIT || !viewer.is_interactive() {
                events |= libc::POLLIN;
            }
            if !viewer.writer.is_empty() {
                events |= libc::POLLOUT;
            }
            fds.push(sys::poll_fd(viewer.stream.as_raw_fd(), events));
        }
        (fds, self.connections.keys().copied().collect())
    }

    /// The program has to wait for a PC window, as it would for any terminal. Never for a phone.
    fn is_held_up(&self) -> bool {
        self.connections
            .values()
            .any(|viewer| viewer.is(ViewerKind::Pc) && viewer.follows() && viewer.writer.len() >= PC_LIMIT)
    }

    fn deadline(&self, now: Instant) -> Option<Instant> {
        if let Some(ended) = self.ended {
            return Some(ended + FAREWELL);
        }
        let program = match &self.program {
            None => Some(self.started + FIRST_VIEWER),
            Some(program) => program.deadline(),
        };
        let looks = self.program.as_ref().and_then(|_| self.activity.next_look(now));
        let introductions =
            self.connections.values().filter(|viewer| viewer.role.is_none()).map(|viewer| viewer.introduce_by);
        let stuck = self.stuck_candidates().map(|viewer| viewer.active + PC_STUCK);
        [
            program,
            looks,
            self.activity.next_tick(),
            self.resize.as_ref().map(|resize| resize.at),
            self.next_publish(now),
        ]
        .into_iter()
        .flatten()
        .chain(introductions)
        .chain(stuck)
        .min()
    }

    fn due(&mut self, now: Instant) -> io::Result<()> {
        if self.ended.is_some() {
            return Ok(());
        }
        let silent = |viewer: &Connection| viewer.role.is_none() && viewer.introduce_by <= now;
        self.connections.retain(|_, viewer| !silent(viewer));
        if self.resize.as_ref().is_some_and(|resize| resize.at <= now) {
            self.apply_size();
        }
        if self.stuck_candidates().any(|viewer| viewer.active + PC_STUCK <= now) {
            let stuck = |viewer: &Connection| viewer.is(ViewerKind::Pc) && viewer.writer.len() >= PC_LIMIT;
            let ids: Vec<_> = self.connections.iter().filter(|(_, viewer)| stuck(viewer)).map(|(&id, _)| id).collect();
            ids.into_iter().for_each(|id| self.outdate(id));
        }
        if let Some(program) = &mut self.program {
            if let Some(code) = program.due(now) {
                return self.farewell(code, now);
            }
            if self.activity.next_look(now).is_some_and(|at| at <= now) {
                let foreground = Foreground::of(program.terminal(), program.group(), program.shell_name());
                self.activity.look(foreground, now);
            }
        }
        self.activity.tick(now);
        self.publish(now)?;
        self.send_snapshots(now)
    }

    /// PC windows that hold up the program although a phone is there too.
    fn stuck_candidates(&self) -> impl Iterator<Item = &Connection> {
        let phone = self.connections.values().any(|viewer| viewer.is(ViewerKind::Phone));
        self.connections.values().filter(move |viewer| {
            phone && viewer.is(ViewerKind::Pc) && viewer.follows() && viewer.writer.len() >= PC_LIMIT
        })
    }

    // Viewers

    fn accept(&mut self, now: Instant) {
        let Some(listener) = &self.listener else { return };
        while let Ok(Some((stream, _))) = listener.socket.accept().map(Some) {
            let welcome = self.connections.len() < MAX_VIEWERS && sys::same_user(&stream).unwrap_or(false);
            if welcome && stream.set_nonblocking(true).is_ok() {
                self.next_id += 1;
                self.connections.insert(self.next_id, Connection::new(stream, now));
            }
        }
    }

    fn serve(&mut self, id: ViewerId, events: libc::c_short, now: Instant) -> io::Result<()> {
        let mut gone = false;
        if events & libc::POLLOUT != 0
            && let Some(viewer) = self.connections.get_mut(&id)
        {
            gone = viewer.flush(now).is_err();
        }
        // Also after a hangup: the last message may be the wish to end the terminal.
        while !gone && events & !libc::POLLOUT != 0 && self.input.len() < QUEUE_LIMIT {
            let Some(viewer) = self.connections.get_mut(&id) else { return Ok(()) };
            match viewer.reader.next(&mut viewer.stream) {
                Ok(Some(_)) if self.ended.is_some() => (),
                Ok(Some(frame)) => gone = self.message(id, frame, now).is_err(),
                Ok(None) => break,
                Err(_) => gone = true,
            }
        }
        if gone {
            self.disconnect(id);
        }
        Ok(())
    }

    fn disconnect(&mut self, id: ViewerId) {
        if self.connections.remove(&id).is_none() {
            return;
        }
        let changed = self.ownership.detach(id);
        self.update_viewed();
        if changed && self.ended.is_none() {
            self.apply_size();
        }
    }

    /// Handles one message. An error closes the connection.
    fn message(&mut self, id: ViewerId, frame: Frame, now: Instant) -> io::Result<()> {
        let invalid = || io::Error::from(io::ErrorKind::InvalidData);
        let viewer = self.connections.get_mut(&id).ok_or_else(invalid)?;
        let Some(role) = viewer.role else { return self.introduce(id, &frame, now) };
        let interactive = viewer.is_interactive();
        match frame.kind {
            kind::INPUT if interactive => {
                if !frame.payload.is_empty() && self.program.as_ref().is_some_and(Program::is_running) {
                    self.activity.typed(role == ViewerKind::Pc, now);
                    if role == ViewerKind::Pc {
                        self.take(id);
                    }
                    self.input.push(frame.payload);
                }
            }
            kind::JSON => match frame.parse().map_err(io::Error::other)? {
                ToHost::End { shared_only } if self.shared || !shared_only && role != ViewerKind::Phone => {
                    self.end(now)?;
                }
                ToHost::End { .. } => return Err(invalid()),
                ToHost::Share { enabled } if role == ViewerKind::Observer => {
                    viewer.push(wire::json(&FromHost::Sharing { enabled })?, now);
                    self.set_shared(enabled);
                }
                ToHost::Take if role == ViewerKind::Pc => self.take(id),
                ToHost::Release if role == ViewerKind::Pc => {
                    if self.ownership.release(id) {
                        self.apply_size();
                    }
                }
                message @ (ToHost::Take | ToHost::Release) if role == ViewerKind::Phone => {
                    viewer.viewing = matches!(message, ToHost::Take);
                    self.update_viewed();
                }
                ToHost::Resize { cols, rows } if role == ViewerKind::Pc => {
                    viewer.resized = frame.parse().map_err(io::Error::other)?;
                    self.resized(id, Size { cols, rows }, now);
                }
                ToHost::Attach { .. } => return Err(invalid()),
                ToHost::Unknown if role == ViewerKind::Pc => match frame.parse() {
                    Ok(Local::PcReport { bytes }) => {
                        if self.program.as_ref().is_some_and(Program::is_running) {
                            self.input.push(STANDARD.decode(bytes).map_err(io::Error::other)?);
                        }
                    }
                    Ok(Local::PcFollows { snapshot }) => {
                        // If there is a newer one, the window will get a few lines twice.
                        if snapshot == viewer.snapshots && !viewer.needs_snapshot {
                            (viewer.missing, viewer.since) = (None, Some(snapshot));
                        } else {
                            #[cfg(test)]
                            {
                                self.repeats += 1;
                            }
                        }
                    }
                    Ok(Local::PcTerminal(facts)) => self.learn(&facts),
                    Err(_) => (),
                },
                _ => (),
            },
            _ => return Err(invalid()),
        }
        Ok(())
    }

    fn introduce(&mut self, id: ViewerId, frame: &Frame, now: Instant) -> io::Result<()> {
        let ToHost::Attach { viewer: role, cols, rows } = frame.parse().map_err(io::Error::other)? else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        if role == ViewerKind::Phone && !self.shared {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let local: LocalAttach =
            if role == ViewerKind::Pc { frame.parse().map_err(io::Error::other)? } else { LocalAttach::default() };
        let window = Size { cols, rows };
        self.learn(&local.facts);

        // The PC window that a new terminal starts in already shows what the shared screen shows.
        let first = self.program.is_none() && local.start_below.is_some();
        if first {
            self.screen.resize(window.clamped());
            self.screen.begin_below(local.start_below.unwrap_or(0));
            self.start(local.settings.as_ref())?;
        }
        if let Some(viewer) = self.connections.get_mut(&id) {
            viewer.role = Some(role);
            viewer.window = window;
            viewer.missing = (!first).then_some(History::All);
            viewer.gap = !first;
        }
        let changed = self.ownership.attach(id, role, window.clamped());
        if role != ViewerKind::Observer && !(first && window == self.screen.size()) {
            self.outdate(id);
        }
        if changed {
            self.apply_size();
        }

        let alert = self.published_alert.as_ref().filter(|_| role == ViewerKind::Observer);
        let alert = alert.map(|alert| alert_message(alert, now)).transpose()?;
        let meta = self.meta(self.term_info(now), now)?;
        // The others get this together with their snapshot.
        if let Some(viewer) = self.connections.get_mut(&id).filter(|viewer| !viewer.needs_snapshot) {
            viewer.push(meta, now);
            viewer.push(alert.unwrap_or_default(), now);
        }
        Ok(())
    }

    fn start(&mut self, settings: Option<&sys::Settings>) -> io::Result<()> {
        #[cfg(test)]
        if self.simulated {
            return Ok(());
        }
        let program = Program::start(self.screen.size(), settings, &self.id)?;
        let cwd = std::mem::take(&mut self.activity.foreground.cwd);
        self.activity.foreground = Foreground::shell(program.group(), program.shell_name(), cwd);
        self.program = Some(program);
        // Do not keep the directory in use when the shell has left it.
        let _ = std::env::set_current_dir("/");
        announce(&self.id);
        Ok(())
    }

    fn learn(&mut self, facts: &TerminalFacts) {
        for &(index, r, g, b) in &facts.colors {
            self.colors.set(ColorReply { index, rgb: (r, g, b) });
        }
        self.colors.kitty_keyboard |= facts.kitty_keyboard;
    }

    // Size

    fn take(&mut self, id: ViewerId) {
        if self.ownership.take(id) {
            self.apply_size();
        }
    }

    fn update_viewed(&mut self) {
        self.activity.set_viewed(self.connections.values().any(|viewer| viewer.viewing));
    }

    fn set_shared(&mut self, enabled: bool) {
        if self.shared == enabled {
            return;
        }
        self.shared = enabled;
        self.published = None;
        if !enabled {
            self.connections.retain(|_, viewer| !viewer.is(ViewerKind::Phone));
            self.update_viewed();
            self.activity.alert = None;
        }
    }

    fn resized(&mut self, id: ViewerId, window: Size, now: Instant) {
        let size = self.screen.size();
        let Some(viewer) = self.connections.get_mut(&id) else { return };
        viewer.window = window;
        viewer.moved = viewer.is(ViewerKind::Pc);
        if self.ownership.resize(id, window.clamped()) {
            let first = self.resize.as_ref().map_or(now, |resize| resize.first);
            self.resize = Some(Resize { first, at: (now + RESIZE_PAUSE).min(first + RESIZE_AT_LATEST) });
        } else if viewer.is(ViewerKind::Pc) && (viewer.missing.is_none() || window == size) {
            // It could follow the output before and now cannot, or the other way round.
            self.outdate(id);
        }
    }

    /// Gives the terminal the size of its owner and updates the viewers whose picture changed.
    fn apply_size(&mut self) {
        self.resize = None;
        let size = self.ownership.size().unwrap_or(self.screen.size());
        let changed = size != self.screen.size();
        // The terminal of a PC window has already wrapped its lines again, in its own way.
        let moved = |viewer: &&Connection| viewer.moved && viewer.window == size;
        let row = self.connections.values().filter(moved).find_map(Connection::cursor_row);
        let affected = |viewer: &Connection| match viewer.role {
            Some(ViewerKind::Pc) => changed || viewer.moved || viewer.missing.is_some(),
            Some(ViewerKind::Phone) => changed || row.is_some(),
            _ => false,
        };
        let ids: Vec<_> = self.connections.iter().filter(|(_, viewer)| affected(viewer)).map(|(&id, _)| id).collect();
        ids.into_iter().for_each(|id| self.outdate(id));
        if row.is_none() && changed {
            self.screen.drop_older();
        }
        self.screen.resize(size);
        if let Some(row) = row {
            self.screen.align(row);
        }
        if let Some(program) = self.program.as_ref().filter(|_| changed) {
            program.resize(size);
        }
    }

    /// This viewer needs a snapshot before it can go on.
    fn outdate(&mut self, id: ViewerId) {
        // One mark has to do for all PC windows. When another one is behind, keep the older mark: a
        // few lines twice are better than lines that are missing.
        let marked = self.connections.values().any(|viewer| viewer.missing == Some(History::Unseen));
        let Some(viewer) = self.connections.get_mut(&id) else { return };
        viewer.needs_snapshot = true;
        if viewer.is(ViewerKind::Phone) {
            viewer.writer.drop_unstarted();
        } else if viewer.missing.is_none() {
            viewer.missing = Some(History::Unseen);
            if marked {
                viewer.since = None;
            } else {
                self.screen.mark_seen();
            }
            #[cfg(test)]
            {
                self.repeats += usize::from(marked);
            }
        }
    }

    fn send_snapshots(&mut self, now: Instant) -> io::Result<()> {
        // Waiting for an empty queue keeps at most one snapshot in memory for each viewer, and makes
        // it as new as possible.
        let ready = |viewer: &Connection| viewer.needs_snapshot && viewer.writer.is_empty();
        if !self.connections.values().any(ready) {
            return Ok(());
        }
        let size = self.screen.size();
        let meta = self.meta(self.term_info(now), now)?;
        for (&id, viewer) in self.connections.iter_mut().filter(|(_, viewer)| ready(viewer)) {
            let whole = viewer.window == size;
            let history = match viewer.role {
                Some(ViewerKind::Pc) if whole => viewer.missing.unwrap_or(History::None),
                Some(ViewerKind::Pc) => History::None,
                _ => History::All,
            };
            let bytes = self.screen.snapshot(history);
            let seen = if history == History::Unseen { self.screen.seen_rows() } else { 0 };
            let older = self.screen.older_rows();
            let local = LocalSize { whole, gap: std::mem::take(&mut viewer.gap), older, seen, since: viewer.since };
            viewer.push_snapshot(size, self.ownership.owner_for(id), &bytes, local, now)?;
            viewer.push(meta.clone(), now);
            viewer.needs_snapshot = false;
            viewer.moved = false;
            viewer.skips_sequence = self.filter.is_inside_sequence();
        }
        Ok(())
    }

    // Output

    fn output(&mut self, bytes: &[u8], now: Instant) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.activity.output(now);
        let events = self.filter.advance(bytes);
        self.pass_on(events, now)
    }

    fn pass_on(&mut self, events: Vec<OutputEvent>, now: Instant) -> io::Result<()> {
        let mut together = Vec::new();
        for event in events {
            match event {
                OutputEvent::Bytes(bytes) => {
                    self.screen.advance(&bytes);
                    together.extend_from_slice(&bytes);
                }
                OutputEvent::PcOnly { bytes, first } => {
                    self.broadcast(std::mem::take(&mut together), now)?;
                    self.send_to_pc(bytes, first, now)?;
                }
                OutputEvent::Query(query) => {
                    if self.input.len() < QUEUE_LIMIT {
                        self.input.push(query.answer(&self.screen, &self.colors));
                    }
                }
                OutputEvent::Notice(notice) => self.activity.notice(notice, now),
            }
        }
        self.broadcast(together, now)
    }

    fn broadcast(&mut self, bytes: Vec<u8>, now: Instant) -> io::Result<()> {
        if bytes.is_empty() {
            return Ok(());
        }
        let length = bytes.len() as u64;
        let frame = wire::frame(kind::OUTPUT, bytes)?;
        let mut too_slow = Vec::new();
        for (&id, viewer) in &mut self.connections {
            viewer.skips_sequence = false;
            if !viewer.follows() {
                viewer.gap = true;
            } else if viewer.is(ViewerKind::Phone) && viewer.writer.len() + frame.len() > QUEUE_LIMIT {
                too_slow.push(id);
            } else {
                viewer.sent += length;
                viewer.push(frame.clone(), now);
            }
        }
        too_slow.into_iter().for_each(|id| self.outdate(id));
        Ok(())
    }

    fn send_to_pc(&mut self, bytes: Vec<u8>, first: bool, now: Instant) -> io::Result<()> {
        let frame = wire::frame(PC_ONLY, bytes)?;
        for viewer in self.connections.values_mut().filter(|viewer| viewer.is(ViewerKind::Pc) && viewer.follows()) {
            viewer.skips_sequence &= !first;
            if !viewer.skips_sequence {
                viewer.push(frame.clone(), now);
            }
        }
        Ok(())
    }

    // Information

    fn term_info(&self, now: Instant) -> TermInfo {
        let Size { cols, rows } = self.screen.size();
        let foreground = &self.activity.foreground;
        TermInfo {
            id: self.id.clone(),
            title: self.activity.title(),
            cwd: foreground.cwd.clone(),
            program: foreground.name.clone(),
            kind: foreground.kind,
            created: self.created,
            cols,
            rows,
            pc_open: self.connections.values().any(|viewer| viewer.is(ViewerKind::Pc)),
            busy: self.activity.busy(now),
            attention: self.activity.alert.is_some(),
            dark: self.colors.dark(),
        }
    }

    fn meta(&self, info: TermInfo, now: Instant) -> io::Result<Vec<u8>> {
        let typed = self.activity.pc_typed.map(|typed| now.saturating_duration_since(typed).as_millis() as u64);
        let pc_input =
            self.activity.pc_typed.map(|last| last.saturating_duration_since(self.started).as_micros() as u64);
        wire::json(&FromHost::Meta { info, pc_typed_ago_ms: typed, pc_input, private: !self.shared })
    }

    /// When `publish` has something to do, if nothing else happens before.
    fn next_publish(&self, now: Instant) -> Option<Instant> {
        let (info, typed) = self.published.as_ref()?;
        let last = self.published_at?;
        if *info != self.term_info(now) {
            Some(last + META_INTERVAL)
        } else {
            (*typed != self.activity.pc_typed).then_some(last + TYPED_INTERVAL)
        }
    }

    fn publish(&mut self, now: Instant) -> io::Result<()> {
        if self.published.is_none() || self.next_publish(now).is_some_and(|at| at <= now) {
            let info = self.term_info(now);
            let message = self.meta(info.clone(), now)?;
            // Those who wait for a snapshot get it afterwards.
            let ready = |viewer: &&mut Connection| viewer.role.is_some() && !viewer.needs_snapshot;
            self.connections.values_mut().filter(ready).for_each(|viewer| viewer.push(message.clone(), now));
            self.published = Some((info, self.activity.pc_typed));
            self.published_at = Some(now);
        }
        if self.published_alert != self.activity.alert {
            let message = match &self.activity.alert {
                Some(alert) => alert_message(alert, now)?,
                None => wire::json(&FromHost::AlertClear)?,
            };
            let observers = self.connections.values_mut().filter(|viewer| viewer.is(ViewerKind::Observer));
            observers.for_each(|viewer| viewer.push(message.clone(), now));
            self.published_alert = self.activity.alert.clone();
        }
        // An observer that never reads must not collect messages for ever.
        self.connections.retain(|_, viewer| !viewer.is(ViewerKind::Observer) || viewer.writer.len() < QUEUE_LIMIT);
        Ok(())
    }

    // End

    fn end(&mut self, now: Instant) -> io::Result<()> {
        match &mut self.program {
            Some(program) => program.end(now),
            None if self.ended.is_none() => return self.farewell(128 + libc::SIGHUP, now),
            None => (),
        }
        Ok(())
    }

    /// The shell is gone. Sends what is still missing, and the exit code.
    fn farewell(&mut self, code: i32, now: Instant) -> io::Result<()> {
        let rest = self.filter.finish();
        self.pass_on(rest, now)?;
        self.send_snapshots(now)?;
        // A PC window that showed the size of another window gets the whole output before its own shell
        // goes on there.
        for (&id, viewer) in &mut self.connections {
            if viewer.is(ViewerKind::Pc)
                && let Some(history) = viewer.missing.take()
            {
                let size = viewer.window.clamped();
                self.screen.drop_older();
                self.screen.resize(size);
                let bytes = self.screen.snapshot(history);
                let seen = if history == History::Unseen { self.screen.seen_rows() } else { 0 };
                let local = LocalSize { whole: true, gap: viewer.gap, older: 0, seen, since: viewer.since };
                viewer.push_snapshot(size, self.ownership.owner_for(id), &bytes, local, now)?;
            }
        }
        let message = wire::json(&FromHost::Exit { code })?;
        for viewer in self.connections.values_mut().filter(|viewer| viewer.role.is_some()) {
            if viewer.needs_snapshot && viewer.is(ViewerKind::Phone) {
                viewer.writer.drop_unstarted();
            }
            viewer.push(message.clone(), now);
        }
        self.ended = Some(now);
        // From now on nobody can find this terminal.
        self.listener = None;
        Ok(())
    }
}

fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis() as u64
}

fn alert_message(alert: &Alert, now: Instant) -> io::Result<Vec<u8>> {
    let ago = now.saturating_duration_since(alert.at).as_millis() as u64;
    let Alert { kind, title, body, .. } = alert.clone();
    wire::json(&FromHost::Alert { kind, title, body, time: unix_ms().saturating_sub(ago) })
}
