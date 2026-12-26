use super::{HISTORY_LINES, History, Screen, State};
use crate::Size;
use crate::testing::{Random, check_random};
use alacritty_terminal::grid::{Dimensions, Grid};
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::cell::{Cell, Flags};

const fn size(cols: u16, rows: u16) -> Size {
    Size { cols, rows }
}

fn screen(size: Size, bytes: &[u8]) -> Screen {
    let mut screen = Screen::new(size);
    screen.advance(bytes);
    screen
}

/// What a cell shows. Leaves out notes and leftovers that no other terminal has.
fn normal(row: &[Cell], column: usize, goes_on: bool, next_is_wide: bool) -> Cell {
    let cell = &row[column];
    let last = column + 1 == row.len();
    let half = match cell.flags & (Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER) {
        Flags::WIDE_CHAR => last || !row[column + 1].flags.contains(Flags::WIDE_CHAR_SPACER),
        Flags::WIDE_CHAR_SPACER => column == 0 || !row[column - 1].flags.contains(Flags::WIDE_CHAR),
        _ => false,
    };
    let mut shown = Cell { fg: cell.fg, bg: cell.bg, flags: cell.flags, ..Cell::default() };
    shown.flags &= Flags::all();
    // Only in the last column does this mean anything. Resizing leaves old ones behind elsewhere.
    if !(goes_on && last) {
        shown.flags.remove(Flags::WRAPLINE);
    }
    if shown.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER | Flags::WRAPLINE) && next_is_wide {
        // Empty because the next character did not fit. Terminals colour it in different ways.
        return Cell { flags: Flags::LEADING_WIDE_CHAR_SPACER | Flags::WRAPLINE, ..Cell::default() };
    }
    shown.flags.remove(Flags::LEADING_WIDE_CHAR_SPACER);
    if cell.underline_color().is_some() {
        shown.set_underline_color(cell.underline_color());
    }
    if cell.hyperlink().is_some() {
        shown.set_hyperlink(cell.hyperlink());
    }
    if half {
        shown.flags.remove(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER);
        return shown;
    }
    if shown.flags.contains(Flags::WIDE_CHAR_SPACER) {
        return shown;
    }
    if !matches!(cell.c, '\t' | '\0') {
        shown.c = cell.c;
    }
    for &mark in cell.zerowidth().unwrap_or_default() {
        shown.push_zerowidth(mark);
    }
    shown
}

fn assert_same_line(left: &Grid<Cell>, right: &Grid<Cell>, line: Line, other: Line, context: &str) {
    let last = left.bottommost_line();
    for column in 0..left.columns() {
        let of = |grid: &Grid<Cell>, line: Line| {
            let wide = Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER;
            let next = || {
                grid[line + 1i32][Column(0)].flags & wide == Flags::WIDE_CHAR
                    && grid[line + 1i32][Column(1)].flags & wide == Flags::WIDE_CHAR_SPACER
            };
            let next_is_wide = line < last && next();
            normal(&grid[line][..], column, line < last, next_is_wide)
        };
        assert_eq!(of(left, line), of(right, other), "line {line} column {column} {context}");
    }
}

fn assert_same_grid(left: &Grid<Cell>, right: &Grid<Cell>, context: &str) {
    assert_eq!((left.columns(), left.screen_lines()), (right.columns(), right.screen_lines()));
    assert_eq!(left.history_size(), right.history_size(), "history {context}");
    let mut line = left.topmost_line();
    while line <= left.bottommost_line() {
        assert_same_line(left, right, line, line, context);
        line += 1i32;
    }
    assert_same_cursor(left, right, false, context);
}

fn assert_same_cursor(left: &Grid<Cell>, right: &Grid<Cell>, saved: bool, context: &str) {
    let cursor = |grid: &Grid<Cell>| {
        let mut cursor = if saved { &grid.saved_cursor } else { &grid.cursor }.clone();
        // A pending wrap at the end of a line that already goes on below cannot be recreated.
        let last = &left[cursor.point.line][left.last_column()];
        cursor.input_needs_wrap &= cursor.point.column == left.last_column() && !last.flags.contains(Flags::WRAPLINE);
        cursor
    };
    assert_eq!(cursor(left), cursor(right), "cursor, saved: {saved}, {context}");
}

/// Everything about two screens is the same, the hidden parts too.
pub(crate) fn assert_same(left: &mut Screen, right: &mut Screen, context: &str) {
    assert_same_grid(left.model.term.grid(), right.model.term.grid(), context);
    if !left.model.has(alacritty_terminal::term::TermMode::ALT_SCREEN) || left.model.alternate_saved {
        assert_same_cursor(left.model.term.grid(), right.model.term.grid(), true, context);
    }
    assert_eq!(left.state(), right.state(), "{context}");
    assert_eq!(left.model.title_stack, right.model.title_stack);
    assert_eq!(left.model.charset, right.model.charset);
    let main = left.model.on_main(|grid| grid.clone());
    right.model.on_main(|grid| assert_same_grid(&main, grid, &format!("on the main screen {context}")));
}

/// What two screens show is the same, from `from` rows below the top on. Their histories may differ.
pub(crate) fn assert_same_view(left: &Screen, right: &Screen, from: u16, context: &str) {
    let (one, other) = (left.model.term.grid(), right.model.term.grid());
    assert_eq!((one.columns(), one.screen_lines()), (other.columns(), other.screen_lines()), "{context}");
    for line in i32::from(from)..one.screen_lines() as i32 {
        assert_same_line(one, other, Line(line), Line(line), context);
    }
    assert_same_cursor(one, other, false, context);
    assert_eq!(left.state(), right.state(), "{context}");
}

fn copy(source: &mut Screen, context: &str) -> Screen {
    let mut copied = screen(source.size(), &source.snapshot(History::All));
    assert_same(source, &mut copied, context);
    copied
}

fn text(screen: &Screen, line: usize) -> String {
    screen.text().swap_remove(line)
}

fn lines(screen: &Screen) -> Vec<String> {
    let grid = screen.model.term.grid();
    super::text(grid, grid.topmost_line().0)
}

#[test]
fn text_history_and_attributes() {
    let mut source = Screen::new(size(12, 5));
    for line in 0..2050 {
        source.advance(format!("row {line:04}\r\n").as_bytes());
    }
    source.advance("0123456789x界e\u{301}🙂 नमस्ते\r\n".as_bytes());
    source.advance(b"\x1b[1;2;3;4:2;7;8;9;36;105mabc\x1b[0m");
    source.advance(b"\x1b[38;5;216;48;2;1;2;3;4:3;58;2;5;6;7mde\x1b[4:4mf\x1b[4:5mg\x1b[0m");
    source.advance(b"\x1b[38:2::240:100:110;4;58:5:57mx\x1b[0m \tZ");
    assert_eq!(source.model.term.grid().history_size(), HISTORY_LINES);
    copy(&mut source, "");
}

#[test]
fn wrapped_lines_stay_together() {
    let mut source = screen(size(10, 4), "0123456789abcdefghijk\r\nshort\r\n012345678界next".as_bytes());
    let mut copied = copy(&mut source, "");
    // Wrapped again for another width, the copy must fall apart in the same places.
    for cols in [25, 13, 10] {
        source.resize(size(cols, 6));
        copied.resize(size(cols, 6));
        assert_same(&mut source, &mut copied, "after a resize");
    }
    assert_eq!(lines(&source)[..2], ["0123456789", "abcdefghij"]);
}

#[test]
fn a_wrapped_line_may_end_in_blanks_or_colour() {
    for bytes in [
        b"0123456789 \x1b[1;1H\x1b[10X".as_slice(),
        b"0123456789 \x1b[2;1H\x1b[K\x1b[4;1H",
        b"\x1b[44m0123456789 \r\n\x1b[42mab\x1b[K\r\n",
        b"\x1b[44m0123456789x\x1b[0m\r\n\r\n\r\n\r\n",
        b"\x1b[4;1H\x1b[44m0123456789x",
        b"\x1b[4;1H0123456789\x1b[45mx\x1b[0my",
    ] {
        copy(&mut screen(size(10, 4), bytes), &String::from_utf8_lossy(bytes));
    }
}

#[test]
fn cursor_and_pending_wrap() {
    for bytes in [
        "0123456789".as_bytes(),
        "01234567界".as_bytes(),
        b"\x1b[31;44m0123456789\x1b[32m",
        b"\x1b[3;10H\x1b7\x1b[H",
        b"\x1b[3;1H0123456789\x1b7\x1b[Hab",
        b"\x1b[?7l0123456789ab",
        b"\x1b[2;4r\x1b[?6h\x1b[2;3Hab",
        b"\x1b[2;3r\x1b[?6h\x1b[2;1H0123456789",
        b"\x1b[5 q\x1b[?25l",
        b"\x1b[?12h",
        b"\x1b(0qqq\x1b)0\x0eabc\x1b7\x0f\x1b(B",
    ] {
        let context = String::from_utf8_lossy(bytes);
        let mut source = screen(size(10, 5), bytes);
        let mut copied = copy(&mut source, &context);
        for next in [b"Xq".as_slice(), b"\r\nY", b"\x1b8Zq"] {
            source.advance(next);
            copied.advance(next);
            assert_same(&mut source, &mut copied, &context);
        }
    }
}

#[test]
fn full_screen_programs() {
    let mut source = Screen::new(size(20, 6));
    for row in 0..25 {
        source.advance(format!("primary {row}\r\n").as_bytes());
    }
    source.advance(b"\x1b]2;primary; title\x1b\\\x1b[22;2t\x1b[6;18H\x1b[31mABC\x1b[>1u");
    source.advance(b"\x1b[?1049h\x1b]2;alternate\x07\x1b[H\x1b[0m");
    copy(&mut source, "without a saved cursor");
    source.advance(b"\x1b[?1;1002;1006;1004;2004h\x1b=\x1b[?25l\x1b[5 q\x1b[>3u\x1b[>5u\x1b[>4;2m");
    source.advance(b"\x1b[3g\x1b[1;5H\x1bH\x1b[1;12H\x1bH");
    source.advance(b"\x1b[2;5r\x1b[?6h\x1b[2;3H\x1b[4h\x1b[?7l");
    source.advance(b"\x1b]8;id=url;https://example.org/path;a\x1b\\link\x1b]8;;\x1b\\");
    source.advance(b"\x1b[35m\x1b7\x1b[H\x1b[32m\x1b)0\x0eqq\x1b[20h\x1b[?2026h\x1b[?5h\x1b[?2031h");
    source.advance(b"\x1b]4;3;rgb:11/a0/ff\x1b\\\x1b]11;rgb:12/34/56\x1b\\");
    let mut copied = copy(&mut source, "");

    let next = b"\x1b8\x1b[<u\x1b[?1049l\x1b[23;2t\x1b[?6l\x1b[r\x0f\x1b[?7hZ\x1b[<u\tT";
    source.advance(next);
    copied.advance(next);
    assert_same(&mut source, &mut copied, "after leaving the alternate screen");
    assert_eq!(copied.model.title.as_deref(), Some("primary; title"));
}

#[test]
fn a_terminal_that_keeps_one_saved_cursor_finds_its_way_back() {
    // libvterm has one slot for ESC 7 and for the alternate screen.
    let mut source = screen(size(10, 4), b"\x1b[3;4H\x1b[?1049h\x1b[Hfull");
    let bytes = source.snapshot(History::All);
    let switch = bytes.windows(8).position(|part| part == b"\x1b[?1049h").unwrap();
    assert!(!bytes[switch..].windows(2).any(|part| part == b"\x1b7"));
}

#[test]
fn resets() {
    let mut source = screen(size(20, 5), b"one\r\n\x1b[31;1m\x1b[2;4r\x1b[?1;6;25l\x1b[4h\x1b[3;3H\x1b[!px");
    assert_eq!(source.state(), State::default());
    assert_eq!(source.cursor(), (3, 4));
    assert_eq!(text(&source, 0), "one");
    copy(&mut source, "after a soft reset");
    source.advance(b"\x1b[?1049h\x1b[>1u\x1b[?1003;1006;1016h\x1b[3g\x1bcnew");
    assert_eq!(source.state(), State::default());
    assert_eq!(lines(&source), ["new", "", "", "", ""]);
    copy(&mut source, "after a full reset");
}

#[test]
fn movements_follow_xterm_where_alacritty_does_not() {
    let at = |bytes: &[u8]| screen(size(20, 10), bytes).cursor();
    // Relative movements in origin mode.
    assert_eq!(at(b"\x1b[3;8r\x1b[?6h\x1b[2;5H\x1b[9G"), (4, 9));
    assert_eq!(at(b"\x1b[3;8r\x1b[?6h\x1b[4;5H\x1b[2A"), (4, 5));
    assert_eq!(at(b"\x1b[3;8r\x1b[?6h\x1b[2;5H\x1b[2B"), (6, 5));
    assert_eq!(at(b"\x1b[3;8r\x1b[?6h\x1b[2;5H\x1b[E"), (5, 1));
    assert_eq!(at(b"\x1b[3;8r\x1b[?6h\x1b[4;5H\x1b[F"), (5, 1));
    // They stop at the scroll region, but only from within.
    assert_eq!(at(b"\x1b[3;8r\x1b[5;1H\x1b[9A"), (3, 1));
    assert_eq!(at(b"\x1b[3;8r\x1b[5;1H\x1b[9B"), (8, 1));
    assert_eq!(at(b"\x1b[3;8r\x1b[2;1H\x1b[9A"), (1, 1));
    assert_eq!(at(b"\x1b[3;8r\x1b[9;1H\x1b[9B"), (10, 1));
    // A tab in the last column stays there.
    assert_eq!(at(b"01234567890123456789\t"), (1, 20));
    // Clearing everything above includes the first line.
    let source = screen(size(20, 3), b"one\r\ntwo\r\nthree\x1b[2;2H\x1b[1J");
    assert_eq!(lines(&source), ["", "  o", "three"]);
}

#[test]
fn a_cell_does_not_grow_for_ever() {
    let mut source = screen(size(10, 3), "a\u{301}".as_bytes());
    source.advance("\u{301}".repeat(100_000).as_bytes());
    let cell = &source.model.term.grid()[Line(0)][Column(0)];
    assert_eq!(cell.zerowidth().unwrap().len(), 16);
    copy(&mut source, "");
}

#[test]
fn a_snapshot_stays_below_its_limit() {
    const LIMIT: usize = 8 * 1024 * 1024;
    let link = "x".repeat(20_000);
    let mut source = Screen::new(size(80, 24));
    for line in 0..1_000 {
        source.advance(format!("\x1b]8;;https://a.test/{link}{line}\x1b\\{line}\x1b]8;;\x1b\\\r\n").as_bytes());
    }
    let bytes = source.snapshot(History::All);
    assert!(bytes.len() <= LIMIT && bytes.len() > LIMIT / 2, "{}", bytes.len());
    let copied = screen(source.size(), &bytes);
    let (all, kept) = (lines(&source), lines(&copied));
    assert!(kept.len() > 300);
    assert_eq!(all[all.len() - kept.len()..], kept);

    // Even the visible part is too much here: the text stays.
    source.advance(b"\x1b[H\x1b[2J\x1b[?1049h\x1b[H");
    for line in 0..23 {
        for cell in 0..40 {
            source.advance(format!("\x1b]8;;https://a.test/{link}{line}{cell}\x1b\\{}", cell % 10).as_bytes());
        }
        source.advance(b"\r\n");
    }
    let bytes = source.snapshot(History::All);
    assert!(bytes.len() <= LIMIT, "{}", bytes.len());
    assert_eq!(lines(&screen(source.size(), &bytes)), lines(&source));

    let mut worst = Screen::new(size(500, 300));
    for cell in 0..150_000 {
        worst.advance(format!("\x1b[1;2;3;7;9;4:3;38;2;200;200;{};48;2;111;111;111mx", 100 + cell % 100).as_bytes());
    }
    let bytes = worst.snapshot(History::All);
    assert!(bytes.len() <= LIMIT, "{}", bytes.len());
    assert_eq!(lines(&screen(worst.size(), &bytes)), lines(&worst));
}

/// Pieces of output that together reach most of the model.
pub(crate) fn random_output(random: &mut Random, size: Size) -> Vec<u8> {
    const FIXED: &[&[u8]] = &[
        b"\r\n",
        b"\r\n",
        b"\n",
        b"\r",
        b"\x08",
        b"\t",
        b"\t\t",
        b"\x1b[K",
        b"\x1b[1K",
        b"\x1b[2K",
        b"\x1b[J",
        b"\x1b[1J",
        b"\x1b[2J",
        b"\x1b[3J",
        b"\x1b[L",
        b"\x1b[M",
        b"\x1b[3L",
        b"\x1b[2M",
        b"\x1b[P",
        b"\x1b[@",
        b"\x1b[3P",
        b"\x1b[2@",
        b"\x1b[4X",
        b"\x1b[S",
        b"\x1b[T",
        b"\x1bM",
        b"\x1bD",
        b"\x1bE",
        b"\x1b7",
        b"\x1b8",
        b"\x1b7",
        b"\x1b8",
        b"\x1bH",
        b"\x1b[g",
        b"\x1b[3g",
        b"\x1b[Z",
        b"\x1b[I",
        b"\x1b[A",
        b"\x1b[B",
        b"\x1b[C",
        b"\x1b[D",
        b"\x1b[E",
        b"\x1b[F",
        b"\x1b[?1049h",
        b"\x1b[?1049l",
        b"\x1b[?47h",
        b"\x1b[?47l",
        b"\x1b[?6h",
        b"\x1b[?6l",
        b"\x1b[?7l",
        b"\x1b[?7h",
        b"\x1b[4h",
        b"\x1b[4l",
        b"\x1b[20h",
        b"\x1b[20l",
        b"\x1b[r",
        b"\x1b[?25l",
        b"\x1b[?25h",
        b"\x1b[?1h",
        b"\x1b[?1l",
        b"\x1b[?1000h",
        b"\x1b[?1002h",
        b"\x1b[?1003h",
        b"\x1b[?1003l",
        b"\x1b[?9h",
        b"\x1b[?1005h",
        b"\x1b[?1006h",
        b"\x1b[?1015h",
        b"\x1b[?1016h",
        b"\x1b[?1016l",
        b"\x1b[?1004h",
        b"\x1b[?1007l",
        b"\x1b[?2004h",
        b"\x1b[?2004l",
        b"\x1b[?2026h",
        b"\x1b[?2026l",
        b"\x1b[?5h",
        b"\x1b[?5l",
        b"\x1b=",
        b"\x1b>",
        b"\x1b[3 q",
        b"\x1b[6 q",
        b"\x1b[0 q",
        b"\x1b[?12h",
        b"\x1b[>1u",
        b"\x1b[>5u",
        b"\x1b[=2;2u",
        b"\x1b[<u",
        b"\x1b[>4;1m",
        b"\x1b[>4m",
        b"\x1b(0",
        b"\x1b(B",
        b"\x1b)0",
        b"\x0e",
        b"\x0f",
        b"\x1bn",
        b"\x1b]2;one\x07",
        b"\x1b]2;two\x07",
        b"\x1b[22;0t",
        b"\x1b[23;0t",
        b"\x1b]4;5;rgb:10/20/30\x07",
        b"\x1b]104;5\x07",
        b"\x1b]11;#405060\x07",
        b"\x1b]111\x07",
        b"\x1b[!p",
        b"\x1b#8",
        b"\x1b]8;id=a;https://a.test/\x07",
        b"\x1b]8;;https://b.test/;x\x07",
        b"\x1b]8;;\x07",
    ];
    const TEXT: &[&str] = &[
        "a",
        "bc",
        "word ",
        "0123456789",
        "界",
        "界面",
        "한글",
        "é",
        "e\u{301}",
        "\u{301}",
        "🙂",
        "👩‍💻",
        "❤\u{fe0f}",
        "नी",
        "→",
        "│─┐",
        "\u{ad}",
        "   ",
        "ⓘ",
    ];
    const PENS: &[&str] = &[
        "0",
        "0",
        "1",
        "2",
        "3",
        "4",
        "4:3",
        "4:5",
        "4:0",
        "7",
        "27",
        "8",
        "9",
        "22",
        "31",
        "42",
        "96",
        "107",
        "39",
        "49",
        "38;5;200",
        "48;5;17",
        "38;2;1;2;3",
        "48;2;9;8;7",
        "58:2::4:5:6",
        "58:5:3",
        "59",
    ];
    match random.below(10) {
        0..=3 => random.pick(TEXT).repeat(1 + random.below(4)).into_bytes(),
        4 => format!("\x1b[{}m", random.pick(PENS)).into_bytes(),
        5 => {
            let (row, column) = (random.below(size.rows as usize + 2), random.below(size.cols as usize + 2));
            format!("\x1b[{row};{column}H").into_bytes()
        }
        6 if random.below(3) == 0 => {
            let (top, bottom) = (random.below(size.rows as usize), random.below(size.rows as usize + 2));
            format!("\x1b[{top};{bottom}r").into_bytes()
        }
        _ => random.pick(FIXED).to_vec(),
    }
}

pub(crate) fn random_size(random: &mut Random) -> Size {
    size(10 + random.below(14) as u16, 3 + random.below(7) as u16)
}

enum Step {
    Output(Vec<u8>),
    Resize(Size),
}

impl std::fmt::Debug for Step {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Output(bytes) => write!(f, "{:?}", String::from_utf8_lossy(bytes)),
            Self::Resize(size) => write!(f, "{}x{}", size.cols, size.rows),
        }
    }
}

fn random_steps(random: &mut Random, most: usize) -> Vec<Step> {
    let mut current = random_size(random);
    let mut steps = vec![Step::Resize(current)];
    for _ in 0..random.below(most) {
        if random.below(40) == 0 {
            current = random_size(random);
            steps.push(Step::Resize(current));
        }
        steps.push(Step::Output(random_output(random, current)));
    }
    steps
}

fn run(steps: &[&Step]) -> Screen {
    let mut screen = Screen::new(size(20, 5));
    for step in steps {
        match step {
            Step::Output(bytes) => screen.advance(bytes),
            Step::Resize(size) => screen.resize(*size),
        }
    }
    screen
}

#[test]
fn random_screens_are_copied_exactly() {
    check_random(
        2_000,
        |random| random_steps(random, 120),
        |steps| {
            copy(&mut run(steps), "");
        },
    );
}
