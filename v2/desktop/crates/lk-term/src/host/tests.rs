//! The host, viewers and simulated terminals in one thread, with a clock that only moves when told to.
//! Only the shell is missing: the test prints instead of it.

use super::*;
use crate::filter::InputFilter;
use crate::screen::tests::{assert_same_view, random_output, random_size};
use crate::testing::{Phone, Random, Terminal, check_random};
use crate::viewer::{Core, End, Probe};
use crate::wire::Reader;
use lk_proto::msg::Owner;
use std::os::unix::net::UnixStream;

const HINT: &str = "hint";
const TICK: Duration = Duration::from_millis(5);

const fn size(cols: u16, rows: u16) -> Size {
    Size { cols, rows }
}

/// A window in which `before` lines were printed earlier.
fn window(size: Size, before: usize) -> Terminal {
    let mut terminal = Terminal::new(size.cols, size.rows);
    (0..before).for_each(|line| terminal.print(format!("old {line:03}\r\n").as_bytes()));
    terminal
}

struct Pc {
    stream: UnixStream,
    reader: Reader,
    core: Core,
    terminal: Terminal,
    /// The terminal has wrapped its lines again in its own way.
    wrapped: bool,
    exit: Option<End>,
}

struct Remote {
    host_side: ViewerId,
    stream: UnixStream,
    reader: Reader,
    phone: Phone,
}

struct Simulation {
    host: Host,
    now: Instant,
    pcs: Vec<Pc>,
    phones: Vec<Remote>,
}

fn drain(queue: &mut Queue) -> Vec<u8> {
    let mut bytes = Vec::new();
    while queue.write(&mut bytes, usize::MAX).unwrap() {}
    bytes
}

impl Simulation {
    fn new() -> Self {
        let mut host = Host::new("test", None, None);
        host.simulated = true;
        Self { host, now: Instant::now(), pcs: Vec::new(), phones: Vec::new() }
    }

    fn connect(&mut self) -> (ViewerId, UnixStream) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        theirs.set_nonblocking(true).unwrap();
        self.host.next_id += 1;
        self.host.connections.insert(self.host.next_id, Connection::new(theirs, self.now));
        (self.host.next_id, ours)
    }

    /// Opens a PC window in which `before` lines were printed earlier.
    fn open_pc(&mut self, size: Size, before: usize) -> usize {
        let (_, stream) = self.connect();
        let (mut terminal, mut keys, mut probe) = (window(size, before), InputFilter::default(), Probe::default());
        terminal.print(&Probe::questions(&mut keys));
        probe.add(keys.advance(&terminal.take_replies()));
        let core = Core::new(size, probe, keys, None, self.pcs.is_empty(), HINT).unwrap();
        self.pcs.push(Pc { stream, reader: Reader::default(), core, terminal, wrapped: false, exit: None });
        self.settle();
        self.pcs.len() - 1
    }

    fn open_phone(&mut self, size: Size) -> usize {
        let (host_side, stream) = self.connect();
        self.phones.push(Remote { host_side, stream, reader: Reader::default(), phone: Phone::default() });
        let phone = self.phones.len() - 1;
        self.tell(phone, &ToHost::Attach { viewer: ViewerKind::Phone, cols: size.cols, rows: size.rows });
        phone
    }

    /// Closes the window. What is in it does not matter any more.
    fn close_pc(&mut self, pc: usize) {
        drop(self.pcs.remove(pc));
        self.settle();
    }

    /// Like the daemon, which passes alerts on to phones.
    fn observe(&mut self) -> (UnixStream, Reader) {
        let (_, mut stream) = self.connect();
        let attach = ToHost::Attach { viewer: ViewerKind::Observer, cols: 0, rows: 0 };
        io::Write::write_all(&mut stream, &wire::json(&attach).unwrap()).unwrap();
        self.settle();
        (stream, Reader::default())
    }

    fn close_phone(&mut self, phone: usize) {
        let phone = self.phones.remove(phone);
        self.host.disconnect(phone.host_side);
    }

    fn tell(&mut self, phone: usize, message: &ToHost) {
        io::Write::write_all(&mut self.phones[phone].stream, &wire::json(message).unwrap()).unwrap();
    }

    fn print(&mut self, bytes: &[u8]) {
        self.host.output(bytes, self.now).unwrap();
    }

    fn resize_pc(&mut self, pc: usize, size: Size, row: Option<u16>) {
        let Pc { core, terminal, wrapped, .. } = &mut self.pcs[pc];
        if terminal.screen.size() == size {
            return;
        }
        *wrapped = true;
        terminal.screen.resize(size);
        if let Some(row) = row.filter(|_| !terminal.screen.is_alternate()) {
            terminal.screen.align(row.min(size.rows));
        }
        core.resized(size, self.now).unwrap();
    }

    fn take_pc(&mut self, pc: usize) {
        self.pcs[pc].core.outgoing.push(wire::json(&ToHost::Take).unwrap());
    }

    fn host_turn(&mut self) {
        self.host.due(self.now).unwrap();
        for id in self.host.connections.keys().copied().collect::<Vec<_>>() {
            self.host.serve(id, libc::POLLIN | libc::POLLOUT, self.now).unwrap();
        }
    }

    fn pc_turn(&mut self, pc: usize) {
        let Pc { core, terminal, stream, reader, exit, .. } = &mut self.pcs[pc];
        core.due(self.now).unwrap();
        terminal.print(&drain(&mut core.display));
        *exit = exit.or(core.finished());
        let replies = terminal.take_replies();
        if !replies.is_empty() {
            core.typed(&replies, self.now).unwrap();
        }
        core.outgoing.write(stream, usize::MAX).unwrap();
        while core.can_receive()
            && let Ok(Some(frame)) = reader.next(stream)
        {
            core.received(frame).unwrap();
            terminal.print(&drain(&mut core.display));
        }
    }

    fn phone_turn(&mut self, phone: usize) {
        let Remote { stream, reader, phone, .. } = &mut self.phones[phone];
        while let Ok(Some(frame)) = reader.next(stream) {
            phone.receive(&frame);
        }
    }

    fn turn(&mut self) {
        self.host_turn();
        (0..self.pcs.len()).for_each(|pc| self.pc_turn(pc));
        (0..self.phones.len()).for_each(|phone| self.phone_turn(phone));
    }

    /// Long enough for everything that is due by itself.
    fn settle(&mut self) {
        for _ in 0..60 {
            self.now += TICK;
            self.turn();
        }
    }

    fn shown(&self, pc: usize) -> Vec<String> {
        self.pcs[pc].terminal.text()
    }

    /// Everything that must be true when nothing is under way.
    fn check(&mut self) {
        let context = "";
        for phone in &self.phones {
            assert_same_view(phone.phone.screen.as_ref().unwrap(), &self.host.screen, 0, "on the phone");
            assert_ne!(phone.phone.owner, Some(Owner::You));
        }
        let older = self.host.screen.older_rows();
        for pc in &mut self.pcs {
            let terminal = &mut pc.terminal.screen;
            if terminal.size() == self.host.screen.size() && pc.wrapped {
                assert_eq!(terminal.cursor(), self.host.screen.cursor());
                assert_eq!(terminal.state(), self.host.screen.state());
            } else if terminal.size() == self.host.screen.size() {
                assert_same_view(terminal, &self.host.screen, older, "in the PC window");
            } else {
                assert!(terminal.is_alternate(), "{context}");
            }
        }
    }
}

#[test]
fn a_new_terminal_begins_where_the_window_is() {
    let mut all = Simulation::new();
    let pc = all.open_pc(size(20, 6), 3);
    all.print(b"$ ls\r\nfile\r\n$ ");
    all.settle();
    assert_eq!(all.shown(pc), ["old 000", "old 001", "old 002", "$ ls", "file", "$"]);
    assert_eq!(all.pcs[pc].terminal.screen.cursor(), all.host.screen.cursor());
    all.check();
}

#[test]
fn a_resized_window_looks_as_it_would_without_linkable() {
    // One terminal without Linkable, one with it.
    for row in [None, Some(3), Some(5), Some(7)] {
        let mut all = Simulation::new();
        let pc = all.open_pc(size(20, 6), 12);
        all.print(b"$ ls\r\nfile\r\n$ ");
        all.settle();
        let mut plain = window(size(20, 6), 12);
        plain.print(b"$ ls\r\nfile\r\n$ ");
        for (size, row) in [(size(24, 10), row), (size(15, 4), row), (size(20, 8), None), (size(20, 3), None)] {
            all.resize_pc(pc, size, row);
            all.settle();
            plain.screen.resize(size);
            row.into_iter().for_each(|row| plain.screen.align(row.min(size.rows)));
            assert_eq!(all.pcs[pc].terminal.all_text(), plain.all_text());
            assert_eq!(all.host.screen.cursor(), plain.screen.cursor());
            all.check();
        }
    }
}

#[test]
fn a_phone_uses_the_pc_grid_without_changing_it() {
    let mut all = Simulation::new();
    let pc = all.open_pc(size(20, 6), 3);
    all.print(b"$ one\r\n$ ");
    let phone = all.open_phone(size(12, 4));
    all.settle();
    assert_eq!(all.phones[phone].phone.owner, Some(Owner::Pc));
    assert_eq!(all.host.screen.size(), size(20, 6));
    all.check();

    all.tell(phone, &ToHost::Take);
    all.tell(phone, &ToHost::Resize { cols: 17, rows: 5 });
    all.settle();
    assert_eq!((all.phones[phone].phone.owner, all.phones[phone].phone.size), (Some(Owner::Pc), Some((20, 6))));
    assert!(!all.pcs[pc].terminal.is_alternate());
    all.print(b"two\r\nthree\r\nfour\r\nfive\r\n$ ");
    all.settle();
    all.check();

    all.take_pc(pc);
    all.settle();
    assert_eq!(all.phones[phone].phone.owner, Some(Owner::Pc));
    all.check();
    let text: Vec<_> = all.pcs[pc].terminal.all_text().into_iter().filter(|line| !line.is_empty()).collect();
    assert_eq!(text, ["old 000", "old 001", "old 002", "$ one", "$ two", "three", "four", "five", "$"]);
}

#[test]
fn a_window_resize_while_the_phone_opens_and_leaves_loses_nothing() {
    for ticks in 0..12 {
        let mut all = Simulation::new();
        let pc = all.open_pc(size(20, 6), 9);
        let phone = all.open_phone(size(22, 5));
        all.settle();
        all.tell(phone, &ToHost::Take);
        all.tell(phone, &ToHost::Release);
        for _ in 0..ticks {
            all.turn();
        }
        all.resize_pc(pc, size(21, 7), None);
        (0..12).for_each(|line| all.print(format!("new {line:03}\r\n").as_bytes()));
        all.settle();
        all.check();
        let mut found = all.pcs[pc].terminal.all_text();
        found.retain(|line| !line.is_empty());
        let old = (0..9).map(|line| format!("old {line:03}"));
        let expected: Vec<_> = old.chain((0..12).map(|line| format!("new {line:03}"))).collect();
        assert_nothing_missing(&expected, &found);
    }
}

/// About 16 KiB of output that ends with a line of its own.
fn block(number: usize) -> Vec<u8> {
    let lines =
        (0..300).map(|line| format!("\x1b[3{}mblock {number:03} line {line:03} with some text\x1b[0m\r\n", line % 8));
    lines.collect::<String>().into_bytes()
}

#[test]
fn a_phone_that_does_not_read_costs_little_and_slows_nobody() {
    let mut all = Simulation::new();
    let pc = all.open_pc(size(60, 10), 0);
    let phone = all.open_phone(size(40, 12));
    all.settle();
    let id = all.phones[phone].host_side;
    let mut replaced = 0;
    for number in 0..200 {
        all.print(&block(number));
        // Every change of size makes what waits for the phone worthless.
        if number % 3 == 0 {
            all.resize_pc(pc, size(50 + (number % 7) as u16, 10), None);
        }
        all.now += Duration::from_millis(60);
        all.host_turn();
        assert!(!all.host.is_held_up() || all.pcs[pc].core.can_receive(), "only the window may hold up the program");
        for _ in 0..4 {
            all.pc_turn(pc);
            all.host_turn();
        }
        let writer = &all.host.connections[&id].writer;
        assert!(writer.len() <= QUEUE_LIMIT, "{} bytes wait", writer.len());
        assert!(writer.snapshots() <= 1, "{} snapshots wait", writer.snapshots());
        replaced += usize::from(all.host.connections[&id].needs_snapshot);
    }
    assert!(replaced > 100, "the phone was not slow enough for this test");
    // The window was never behind.
    assert_eq!(all.shown(pc)[8], "block 199 line 299 with some text");

    let before = all.phones[phone].phone.snapshots;
    all.settle();
    all.check();
    // Some were in the buffer of the socket already.
    let snapshots = all.phones[phone].phone.snapshots - before;
    assert!(snapshots <= 8, "{snapshots} pictures for a phone that needs only the newest");
}

#[test]
fn a_phone_that_reads_slowly_gets_output_without_new_snapshots() {
    let mut all = Simulation::new();
    let pc = all.open_pc(size(60, 10), 0);
    let phone = all.open_phone(size(40, 12));
    all.settle();
    let before = all.phones[phone].phone.snapshots;
    // Less than the limit: it only comes later.
    for number in 0..40 {
        all.print(&block(number));
        all.host_turn();
        all.pc_turn(pc);
    }
    all.settle();
    all.check();
    assert_eq!(all.phones[phone].phone.snapshots, before);
}

#[test]
fn a_window_that_does_not_read_holds_up_the_program_but_not_a_phone_for_long() {
    let mut all = Simulation::new();
    let pc = all.open_pc(size(40, 8), 3);
    let id = 1;
    let print = |all: &mut Simulation| {
        let mut printed = 0;
        while !all.host.is_held_up() && printed < 400 {
            all.print(format!("line {:03}\r\n", printed).as_bytes());
            all.print(&b"\x1b[m".repeat(700));
            all.host_turn();
            printed += 1;
        }
        printed
    };
    // Alone, it is like every terminal: the program waits.
    let printed = print(&mut all);
    assert!(printed < 400);
    all.now += PC_STUCK * 10;
    all.host_turn();
    assert!(all.host.is_held_up());

    // With a phone, the program goes on after a moment, even if an older app asks to resize it.
    let phone = all.open_phone(size(20, 6));
    all.host_turn();
    assert!(all.host.is_held_up());
    all.now += PC_STUCK;
    all.host_turn();
    assert!(!all.host.is_held_up());
    for turn in 0..60 {
        let (cols, rows) = (20 + turn % 5, 6 + turn % 3);
        all.tell(phone, &ToHost::Take);
        all.tell(phone, &ToHost::Resize { cols, rows });
        all.print(format!("later {turn:03}\r\n").as_bytes());
        all.now += Duration::from_millis(100);
        all.host_turn();
        all.phone_turn(phone);
        let writer = &all.host.connections[&id].writer;
        assert!(writer.len() < PC_LIMIT + 64 * 1024 && writer.snapshots() <= 1, "{} bytes wait", writer.len());
    }
    assert_eq!((all.phones[phone].phone.owner, all.phones[phone].phone.size), (Some(Owner::Pc), Some((40, 8))));

    // The window reads again, and gets everything.
    all.take_pc(pc);
    all.settle();
    all.settle();
    all.check();
    let mut found = all.pcs[pc].terminal.all_text();
    found.retain(|line| !line.is_empty());
    let expected: Vec<_> = (0..3)
        .map(|line| format!("old {line:03}"))
        .chain((0..printed).map(|line| format!("line {line:03}")))
        .chain((0..60).map(|line| format!("later {line:03}")))
        .collect();
    assert_nothing_missing(&expected, &found);
}

/// The titles of new alerts, and None for each that was withdrawn.
fn alerts((stream, reader): &mut (UnixStream, Reader)) -> Vec<Option<String>> {
    let mut alerts = Vec::new();
    while let Ok(Some(frame)) = reader.next(stream) {
        match frame.parse().unwrap() {
            FromHost::Alert { title, .. } => alerts.push(Some(title)),
            FromHost::AlertClear => alerts.push(None),
            _ => (),
        }
    }
    alerts
}

#[test]
fn only_the_phone_page_in_front_keeps_alerts_away() {
    const BELL: &[u8] = b"\x07";
    let new = || vec![Some("Terminal bell".to_owned())];
    let mut all = Simulation::new();
    let pc = all.open_pc(size(20, 6), 0);
    let mut daemon = all.observe();
    assert_eq!(alerts(&mut daemon), []);

    // A page next to the visible one is attached, and its user looks at something else.
    let phone = all.open_phone(size(12, 4));
    all.settle();
    all.print(BELL);
    all.settle();
    assert_eq!(alerts(&mut daemon), new());
    // Neither another page nor a new size on it is a look at this terminal.
    all.open_phone(size(12, 4));
    all.tell(phone, &ToHost::Resize { cols: 14, rows: 5 });
    all.settle();
    assert_eq!(alerts(&mut daemon), []);

    // The page is in front now.
    all.tell(phone, &ToHost::Take);
    all.settle();
    assert_eq!(alerts(&mut daemon), [None]);
    all.print(BELL);
    all.settle();
    assert_eq!(alerts(&mut daemon), []);

    // The user goes on to the next page.
    all.tell(phone, &ToHost::Release);
    all.settle();
    all.print(BELL);
    all.settle();
    assert_eq!(alerts(&mut daemon), new());
    assert_eq!(all.phones[phone].phone.owner, Some(Owner::Pc));

    // Without the window the terminal keeps its last size, and an unseen page does not suppress alerts.
    let snapshots = all.phones[phone].phone.snapshots;
    all.close_pc(pc);
    assert_eq!(all.phones[phone].phone.size, Some((20, 6)));
    assert_eq!(all.phones[phone].phone.snapshots, snapshots);
    assert_eq!(alerts(&mut daemon), []);
    all.now += Duration::from_secs(61);
    all.print(BELL);
    all.settle();
    assert_eq!(alerts(&mut daemon), new());
    // Opening it changes nothing but this.
    all.tell(phone, &ToHost::Take);
    all.settle();
    assert_eq!(alerts(&mut daemon), [None]);

    // The phone loses its connection while the page is in front.
    all.close_phone(phone);
    all.print(BELL);
    all.settle();
    assert_eq!(alerts(&mut daemon), new());
}

#[derive(Debug)]
enum Step {
    Print(Vec<u8>),
    Line(usize),
    ResizePc(Size, Option<u16>),
    TakePc,
    OpenPc(Size),
    OpenPhone(Size),
    ClosePhone,
    Tell(usize, ToHost),
    Turn,
    Wait(u32),
    Settle,
    /// Like a program that paints its screen anew.
    Clear,
}

/// `wild`: with output of every kind. `strange`: the terminal moves its lines when the window changes in
/// a way that no real one does.
fn random_steps(random: &mut Random, wild: bool, strange: bool) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut line = 0;
    let largest = size(24, 10);
    for _ in 0..random.below(60) {
        let phone = random.below(2);
        steps.push(match random.below(if wild { 23 } else { 18 }) {
            0..=4 => {
                line += 1;
                Step::Line(line)
            }
            5 | 6 => {
                let row = (strange && random.below(2) == 0).then(|| 1 + random.below(10) as u16);
                Step::ResizePc(random_size(random), row)
            }
            7 | 8 => Step::TakePc,
            9 => Step::OpenPhone(random_size(random)),
            10 => Step::ClosePhone,
            11 | 12 => Step::Tell(phone, ToHost::Take),
            13 => Step::Tell(phone, ToHost::Release),
            14 => {
                let Size { cols, rows } = random_size(random);
                Step::Tell(phone, ToHost::Resize { cols, rows })
            }
            15 => Step::Turn,
            16 => Step::Wait(random.below(30) as u32),
            17 => {
                if random.below(4) == 0 {
                    Step::OpenPc(random_size(random))
                } else {
                    Step::Settle
                }
            }
            18 => Step::Clear,
            _ => {
                // Terminals make up different names for links that have none.
                let output = random_output(random, largest);
                Step::Print(if output.starts_with(b"\x1b]8;;h") { b"\x1b[1m".to_vec() } else { output })
            }
        });
    }
    steps
}

/// Runs the steps with a check whenever everything is quiet, and once more at the end.
///
/// `in_step`: a window only changes when all output has arrived. Otherwise the same text is wrapped for
/// different sizes, as in every terminal.
fn simulate(steps: &[&Step], before: usize, in_step: bool) -> Simulation {
    let mut all = Simulation::new();
    all.open_pc(size(20, 6), before);
    for step in steps {
        match step {
            Step::Print(bytes) => all.print(bytes),
            Step::Line(number) => all.print(format!("{}\r\n", numbered(*number)).as_bytes()),
            Step::ResizePc(size, row) if in_step => {
                all.settle();
                all.resize_pc(0, *size, *row);
                all.settle();
            }
            Step::ResizePc(size, row) => all.resize_pc(0, *size, *row),
            Step::TakePc => all.take_pc(0),
            Step::OpenPc(size) => {
                if all.pcs.len() < 2 {
                    all.open_pc(*size, 2);
                }
            }
            Step::OpenPhone(size) => {
                if all.phones.len() < 2 {
                    all.open_phone(*size);
                }
            }
            Step::ClosePhone => {
                if !all.phones.is_empty() {
                    all.close_phone(0);
                }
            }
            Step::Tell(phone, message) => {
                if *phone < all.phones.len() {
                    all.tell(*phone, message);
                }
            }
            Step::Turn => all.turn(),
            Step::Wait(time) => {
                all.now += Duration::from_millis(u64::from(*time));
                all.turn();
            }
            Step::Settle => {
                all.settle();
                all.check();
            }
            Step::Clear => {
                all.print(b"\x1b[?6l\x1b[r\x1b[H\x1b[2J\x1b[3J");
                all.settle();
                all.pcs.iter_mut().for_each(|pc| pc.wrapped = false);
            }
        }
    }
    all.settle();
    all.check();
    all
}

#[test]
fn everybody_sees_the_same_whatever_happens() {
    check_random(
        300,
        |random| random_steps(random, true, true),
        |steps| {
            // Lines from before are only known to the PC terminal, and programs could move into them here.
            simulate(steps, 0, true);
        },
    );
}

/// A line that needs up to four rows, depending on its number and the window.
fn numbered(number: usize) -> String {
    let filler: String = ('a'..='z').cycle().skip(number * 7 % 26).take(number % 5 * 8).collect();
    format!("line {number:03}{filler}|")
}

/// What was printed, and what the terminal has in the end.
fn printed_and_found(steps: &[&Step]) -> (Vec<String>, Vec<String>, bool) {
    const BEFORE: usize = 9;
    let mut all = simulate(steps, BEFORE, false);
    all.take_pc(0);
    all.settle();
    all.check();
    let printed = steps.iter().filter_map(|step| match step {
        Step::Line(number) => Some(numbered(*number)),
        _ => None,
    });
    let printed = (0..BEFORE).map(|line| format!("old {line:03}")).chain(printed).collect();
    let mut found = all.pcs[0].terminal.all_text();
    found.retain(|line| !line.is_empty());
    (printed, found, all.host.repeats == 0)
}

/// Lines may be wrapped in `found`.
fn assert_nothing_missing(printed: &[String], found: &[String]) {
    let text = found.concat();
    let mut rest = text.as_str();
    let mut is_missing = |line: &&String| match rest.split_once(line.as_str()) {
        Some((_, after)) => {
            rest = after;
            false
        }
        None => true,
    };
    let missing: Vec<_> = printed.iter().filter(|line| is_missing(line)).collect();
    assert!(missing.is_empty(), "{missing:?} not in {found:?}");
}

#[test]
fn every_line_is_there_once() {
    check_random(
        300,
        |random| random_steps(random, false, false),
        |steps| {
            let (printed, found, exact) = printed_and_found(steps);
            assert_nothing_missing(&printed, &found);
            if exact {
                assert_eq!(found.concat(), printed.concat());
            }
        },
    );
}

#[test]
fn strange_terminals_lose_nothing() {
    check_random(
        300,
        |random| random_steps(random, false, true),
        |steps| {
            // Single rows of a wrapped line may be there twice, so look for one character after the other.
            let (printed, found, _) = printed_and_found(steps);
            let text = found.concat();
            let mut rest = text.chars();
            let lost = printed.concat().chars().filter(|&wanted| !rest.any(|other| other == wanted)).count();
            assert_eq!(lost, 0, "{printed:?} not in {found:?}");
        },
    );
}
