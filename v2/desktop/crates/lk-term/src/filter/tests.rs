use super::{ColorReply, Colors, InputEvent, InputFilter, Notice, OutputEvent, OutputFilter, Query, Reply};
use crate::screen::Screen;
use crate::testing::Random;

/// Joins what only differs by how the input was cut into reads.
fn joined(events: impl IntoIterator<Item = OutputEvent>) -> Vec<OutputEvent> {
    let mut list: Vec<OutputEvent> = Vec::new();
    for event in events {
        match (list.last_mut(), event) {
            (Some(OutputEvent::Bytes(last)), OutputEvent::Bytes(bytes)) => last.extend(bytes),
            (Some(OutputEvent::PcOnly { bytes: last, .. }), OutputEvent::PcOnly { bytes, first: false }) => {
                last.extend(bytes)
            }
            (_, event) => list.push(event),
        }
    }
    list
}

fn filtered(pieces: &[&[u8]]) -> Vec<OutputEvent> {
    let mut filter = OutputFilter::default();
    let mut events: Vec<_> = pieces.iter().flat_map(|piece| filter.advance(piece)).collect();
    events.extend(filter.finish());
    joined(events)
}

/// The result must not depend on where the reads end.
fn at_every_split(bytes: &[u8]) -> Vec<OutputEvent> {
    let whole = filtered(&[bytes]);
    for split in 0..=bytes.len() {
        assert_eq!(filtered(&[&bytes[..split], &bytes[split..]]), whole, "split at {split}");
    }
    let single: Vec<&[u8]> = bytes.chunks(1).collect();
    assert_eq!(filtered(&single), whole, "byte by byte");
    whole
}

fn forwarded(events: &[OutputEvent]) -> Vec<u8> {
    let mut all = Vec::new();
    for event in events {
        if let OutputEvent::Bytes(bytes) | OutputEvent::PcOnly { bytes, .. } = event {
            all.extend_from_slice(bytes);
        }
    }
    all
}

fn status(code: u16) -> Query {
    Query::DeviceStatus { private: false, code }
}

const QUERIES: &[&[u8]] = &[
    b"\x1b[c",
    b"\x1b[0c",
    b"\x1b[>c",
    b"\x1b[>0c",
    b"\x1b[=c",
    b"\x1bZ",
    b"\x1b[5n",
    b"\x1b[6n",
    b"\x1b[?6n",
    b"\x1b[?996n",
    b"\x1b[?2004$p",
    b"\x1b[4$p",
    b"\x1b[>q",
    b"\x1b[>0q",
    b"\x1b[?u",
    b"\x1b[?4m",
    b"\x1b[14t",
    b"\x1b[14;2t",
    b"\x1b[18t",
    b"\x1b[21t",
    b"\x1b[x",
    b"\x1b[1;1;1;1;5;5*y",
    b"\x1b[1$w",
    b"\x1b['|",
    b"\x1b[?1;1;0S",
    b"\x1bP$q q\x1b\\",
    b"\x1bP$qm\x1b\\",
    b"\x1bP+q544e;436f\x1b\\",
    b"\x1bP+Qfont\x1b\\",
    b"\x1b]4;15;?\x1b\\",
    b"\x1b]4;15;?\x07",
    b"\x1b]10;?\x07",
    b"\x1b]11;?\x1b\\",
    b"\x1b]12;?\x07",
    b"\x1b]10;?;?;?\x07",
    b"\x1b]17;?\x07",
    b"\x1b]21;foreground=?\x1b\\",
    b"\x1b]52;c;?\x1b\\",
    b"\x1b]99;i=1:p=?;\x1b\\",
];

#[test]
fn every_question_is_removed_at_every_split() {
    for query in QUERIES {
        let bytes = [b"before", *query, b"after"].concat();
        let events = at_every_split(&bytes);
        assert_eq!(forwarded(&events), b"beforeafter", "{:?}", String::from_utf8_lossy(query));
        assert!(events.iter().any(|event| matches!(event, OutputEvent::Query(_))));
    }
    // ENQ is a question too, but the answer of most terminals is empty.
    assert_eq!(at_every_split(b"a\x05b"), [OutputEvent::Bytes(b"ab".to_vec())]);
}

#[test]
fn questions_are_understood() {
    let cases: &[(&[u8], Query)] = &[
        (b"\x1b[>0c", Query::SecondaryAttributes),
        (b"\x1b[?6n", Query::DeviceStatus { private: true, code: 6 }),
        (b"\x1b[?2026$p", Query::Mode { private: true, number: 2026 }),
        (b"\x1b[4$p", Query::Mode { private: false, number: 4 }),
        (b"\x1bP$q q\x1b\\", Query::StatusString(b" q".to_vec())),
        (b"\x1bP+q544e;436f\x1b\\", Query::Termcap(b"544e;436f".to_vec())),
        (b"\x1b]11;?\x1b\\", Query::Color { index: 257, bell: false }),
        (b"\x1b]12;?\x07", Query::Color { index: 258, bell: true }),
        (b"\x1b]52;c;?\x1b\\", Query::Clipboard { selection: b"c".to_vec(), bell: false }),
        (b"\x1b[14;2t", Query::Window(14)),
    ];
    for (bytes, query) in cases {
        let events = at_every_split(bytes);
        assert!(matches!(events.as_slice(), [OutputEvent::Query(found)] if found == query), "{events:?}");
    }
}

#[test]
fn everything_else_passes_unchanged_at_every_split() {
    let bytes = concat!(
        "αβ 界 🙂 e\u{301}\r\n\x1b[1;31mred\x1b[0m\x1b[4:3m\x1b[38:2::1:2:3m",
        "\x1b]2;is this ? a title\x07\x1b]0;?\x07\x1b]8;;https://example.test/?q=?\x1b\\link\x1b]8;;\x1b\\",
        "\x1b[8;24;80t\x1b[22;0t\x1b[>4;2m\x1b[?2004h\x1b[>3u\x1b[=1;1u\x1b[<u\x1b[?2026h",
        "\x1b]4;1;rgb:11/22/33\x07\x1b]104\x07\x1b]7;file://host/dir\x1b\\",
        "\x1b]133;A\x07\x1b]1337;SetMark\x07\x1b]777;precmd\x07\x1b]9;4;1;50\x07",
        "\x1bP+qnot-ended\x18\x1bPtmux;x\x1b\\\x1bP1;2|17/17\x1b\\\x1b_Ga=q;AAAA\x1b\\\x1b^private\x1b\\",
        "\x1b)0\x0e\x0f\x1b(B\x1b7\x1b8\x1b#8\x1b[3g\x1bH\x1b=\x1b>\x1bM\x1b[!p\x1b[2 q\x1b[5\"q\x1b[1;5r",
        "\x1b[?62;22c\x1b[1c\x1b[7n\x1b[3;1R\x1b[?1;2$y\x1b[>1;2n\x1b[0;1x\x1b[1*x",
    )
    .as_bytes();
    assert_eq!(at_every_split(bytes), [OutputEvent::Bytes(bytes.to_vec())]);
}

#[test]
fn clipboard_writes_are_for_the_pc_only() {
    assert_eq!(
        at_every_split(b"a\x1b]52;c;aGVsbG8=\x07\x1b]52;;aGVsbG8=\x1b\\b"),
        [
            OutputEvent::Bytes(b"a".to_vec()),
            OutputEvent::PcOnly { bytes: b"\x1b]52;c;aGVsbG8=\x07".to_vec(), first: true },
            OutputEvent::PcOnly { bytes: b"\x1b]52;;aGVsbG8=\x1b\\".to_vec(), first: true },
            OutputEvent::Bytes(b"b".to_vec()),
        ]
    );
}

#[test]
fn bytes_that_are_not_utf8_never_start_a_sequence() {
    // In Latin-1 or binary output 0x9b is just data. Answering it would type into the shell.
    let bytes = b"\x9bc\x9b6n \xff\xc3( \x9d11;?\x9c \xe2\x82 \xf0\x9f\x98";
    assert_eq!(at_every_split(bytes), [OutputEvent::Bytes(bytes.to_vec())]);
}

#[test]
fn a_character_is_never_cut_in_two() {
    let mut filter = OutputFilter::default();
    assert_eq!(filter.advance(b"a\xf0\x9f"), [OutputEvent::Bytes(b"a".to_vec())]);
    assert_eq!(filter.advance(b"\x92"), []);
    assert_eq!(filter.advance(b"\xab\xc3"), [OutputEvent::Bytes("💫".as_bytes().to_vec())]);
    assert_eq!(filter.advance(b"x"), [OutputEvent::Bytes(b"\xc3x".to_vec())]);
}

#[test]
fn colours_in_one_osc_keep_their_order() {
    let bytes = b"\x1b]4;2;rgb:aa/aa/aa;2;?;7;?\x07\x1b]10;?;rgb:11/22/33;?\x1b\\";
    assert_eq!(
        at_every_split(bytes),
        [
            OutputEvent::Bytes(b"\x1b]4;2;rgb:aa/aa/aa\x07".to_vec()),
            OutputEvent::Query(Query::Color { index: 2, bell: true }),
            OutputEvent::Query(Query::Color { index: 7, bell: true }),
            OutputEvent::Query(Query::Color { index: 256, bell: false }),
            OutputEvent::Bytes(b"\x1b]11;rgb:11/22/33\x1b\\".to_vec()),
            OutputEvent::Query(Query::Color { index: 258, bell: false }),
        ]
    );
}

#[test]
fn an_unfinished_sequence_cannot_hide_a_question_or_swallow_text() {
    // The ESC of the question also ended the sequence before it. CAN takes over that job.
    for start in [b"\x1b]9;unfinished".as_slice(), b"\x1b[24;", b"\x1bPdata", b"\x1b"] {
        let events = at_every_split(&[start, b"\x1b[6ntext"].concat());
        assert_eq!(
            events,
            [
                OutputEvent::Bytes([start, b"\x18"].concat()),
                OutputEvent::Query(status(6)),
                OutputEvent::Bytes(b"text".to_vec()),
            ]
        );
    }
    let passed = b"\x1b]2;unfinished\x1b[1mbold";
    assert_eq!(at_every_split(passed), [OutputEvent::Bytes(passed.to_vec())]);
}

#[test]
fn controls_inside_a_question_still_happen() {
    let events = at_every_split(b"ab\x1b[\r6nc");
    assert_eq!(
        events,
        [OutputEvent::Bytes(b"ab\r".to_vec()), OutputEvent::Query(status(6)), OutputEvent::Bytes(b"c".to_vec())]
    );
}

#[test]
fn endless_strings_are_passed_on_in_bounded_pieces() {
    let mut filter = OutputFilter::default();
    let start = b"\x1b_Ga=T;";
    let mut sent = start.to_vec();
    let mut events = filter.advance(start);
    assert!(events.is_empty() && !filter.is_inside_sequence());
    for _ in 0..100 {
        let piece = [b'x'; 1000];
        sent.extend_from_slice(&piece);
        let new = filter.advance(&piece);
        events.extend(new);
        let held: usize = sent.len() - forwarded(&events).len();
        assert!(held <= super::scanner::MAX_SEQUENCE);
    }
    assert!(filter.is_inside_sequence());
    events.extend(filter.advance(b"\x1b\\\x1b[6nx"));
    sent.extend_from_slice(b"\x1b\\");
    assert!(!filter.is_inside_sequence());
    assert_eq!(
        joined(events),
        [
            OutputEvent::PcOnly { bytes: sent, first: true },
            OutputEvent::Query(status(6)),
            OutputEvent::Bytes(b"x".to_vec())
        ]
    );
}

#[test]
fn notices() {
    let message = |text: &str| Some(Notice::Message(text.into()));
    let cases: &[(&[u8], Option<Notice>)] = &[
        (b"\x07", Some(Notice::Bell)),
        (b"\x1b]9;Build done\x07", message("Build done")),
        (b"\x1b]9;4;1;50\x07", None),
        (b"\x1b]9;4\x07", None),
        (b"\x1b]9;12\x1b\\", None),
        (b"\x1b]9;42 tests failed\x07", message("42 tests failed")),
        (b"\x1b]777;notify;Claude;is waiting; really\x1b\\", message("Claude: is waiting; really")),
        (b"\x1b]777;precmd\x07", None),
        (b"\x1b]99;;Hello\x1b\\", message("Hello")),
        (b"\x1b]99;i=1:d=0;Title\x1b\\\x1b]99;i=1:p=body;Body\x1b\\", message("Title: Body")),
        (b"\x1b]99;i=1:e=1;SGk=\x1b\\", message("Hi")),
        (b"\x1b]99;i=1:p=close;\x1b\\", None),
        (b"\x1b]2;title ends with a bell\x07", None),
    ];
    for (bytes, expected) in cases {
        let events = at_every_split(bytes);
        assert_eq!(forwarded(&events), *bytes);
        let found = events.into_iter().find_map(|event| match event {
            OutputEvent::Notice(notice) => Some(notice),
            _ => None,
        });
        assert_eq!(&found, expected, "{:?}", String::from_utf8_lossy(bytes));
    }
}

#[test]
fn random_streams_do_not_depend_on_reads_and_keep_no_question() {
    let pieces: Vec<&[u8]> = QUERIES
        .iter()
        .copied()
        .chain([
            b"\x1b".as_slice(),
            b"\x1b[",
            b"\x1b]",
            b"\x1bP",
            b"\x1b_",
            b"\x1b\\",
            b"\x07",
            b"\x18",
            b"\x05",
            b"6n",
            b"?",
            b";",
            b"4;1;",
            b"text",
            b"\r\n",
            b"\xe7\x95\x8c",
            b"\xe7\x95",
            b"\x8c",
            b"\x9b",
            b"\xff",
            b"\x1b[1;32m",
            b"\x1b]2;t\x07",
            b"\x1b[?1049h",
        ])
        .collect();
    let mut random = Random::new(0x51ab);
    for round in 0..4_000 {
        let stream: Vec<u8> = (0..random.below(14)).flat_map(|_| random.pick(&pieces).to_vec()).collect();
        let whole = filtered(&[&stream]);
        let mut filter = OutputFilter::default();
        let mut events = Vec::new();
        let mut rest = stream.as_slice();
        while !rest.is_empty() {
            let (piece, tail) = rest.split_at(1 + random.below(rest.len().min(5)));
            events.extend(filter.advance(piece));
            rest = tail;
        }
        events.extend(filter.finish());
        assert_eq!(joined(events), whole, "round {round}: {:?}", String::from_utf8_lossy(&stream));

        let clean = forwarded(&whole);
        let again = filtered(&[&clean]);
        assert_eq!(forwarded(&again), clean, "round {round}");
        assert!(
            !again.iter().any(|event| matches!(event, OutputEvent::Query(_))),
            "round {round}: a question survived in {:?}",
            String::from_utf8_lossy(&stream)
        );
    }
}

fn input_at_every_split(bytes: &[u8]) -> Vec<InputEvent> {
    let run = |pieces: &[&[u8]]| {
        let mut filter = InputFilter::default();
        let mut list: Vec<InputEvent> = Vec::new();
        for event in pieces.iter().flat_map(|piece| filter.advance(piece)) {
            match (list.last_mut(), event) {
                (Some(InputEvent::Typed(last)), InputEvent::Typed(bytes)) => last.extend(bytes),
                (_, event) => list.push(event),
            }
        }
        assert_eq!(filter.wait(), None);
        list
    };
    let whole = run(&[bytes]);
    for split in 0..=bytes.len() {
        assert_eq!(run(&[&bytes[..split], &bytes[split..]]), whole, "split at {split}");
    }
    whole
}

#[test]
fn typing_is_told_apart_from_reports_and_replies() {
    let typed = b"a\x1b[A\x1bOP\x1b[1;2R\x1b[97;5u\x1b[1;5:3A\x1b[200~paste\x1b[?1u\x1b]x\x1b[201~z\x1b\r";
    assert_eq!(input_at_every_split(typed), [InputEvent::Typed(typed.to_vec())]);

    for report in [b"\x1b[I".as_slice(), b"\x1b[O", b"\x1b[?997;1n"] {
        assert_eq!(input_at_every_split(report), [InputEvent::Report(report.to_vec())]);
    }

    let pointer: &[(&[u8], bool)] = &[
        (b"\x1b[<0;10;9M", true),
        (b"\x1b[<64;10;9M", true),
        (b"\x1b[<0;10;9m", false),
        (b"\x1b[<35;10;9M", false),
        (b"\x1b[<32;10;9M", false),
        (b"\x1b[M !!", true),
        (b"\x1b[M@!!", false),
        (b"\x1b[M#!!", false),
        (b"\x1b[32;5;3M", true),
        (b"\x1b[64;5;3M", false),
    ];
    for &(bytes, active) in pointer {
        assert_eq!(input_at_every_split(bytes), [InputEvent::Mouse { bytes: bytes.to_vec(), active }]);
    }

    let replies: &[&[u8]] = &[
        b"\x1b[>1;0;0c",
        b"\x1bP!|00000000\x1b\\",
        b"\x1b[0n",
        b"\x1b[12;34R",
        b"\x1b[?1;2R",
        b"\x1b[?2004;1$y",
        b"\x1b[>4;2m",
        b"\x1bP1$r0m\x1b\\",
        b"\x1bP1+r544e=00\x1b\\",
        b"\x1b[8;30;90t",
        b"\x1b]52;c;YWJj\x07",
        b"\x1b_Gi=1;OK\x1b\\",
        b"\x1bP>|VTE(8400)\x1b\\",
    ];
    for reply in replies {
        assert_eq!(input_at_every_split(reply), [], "{:?}", String::from_utf8_lossy(reply));
    }
}

#[test]
fn probe_replies() {
    let bytes =
        b"\x1b]4;7;rgb:aa/bb/cc\x07\x1b]10;rgb:1234/2345/3456\x1b\\\x1b]11;#123\x07\x1b]12;rgb:fe/00/00\x07\x1b[?0u\x1b[?62;22c";
    assert_eq!(
        input_at_every_split(bytes),
        [
            InputEvent::Color(ColorReply { index: 7, rgb: (0xaaaa, 0xbbbb, 0xcccc) }),
            InputEvent::Color(ColorReply { index: 256, rgb: (0x1234, 0x2345, 0x3456) }),
            InputEvent::Color(ColorReply { index: 257, rgb: (0x1111, 0x2222, 0x3333) }),
            InputEvent::Color(ColorReply { index: 258, rgb: (0xfefe, 0, 0) }),
            InputEvent::Reply(Reply::Keyboard),
            InputEvent::Reply(Reply::Attributes),
        ]
    );
    // A cursor report is only one while it is expected; later the same bytes are Shift+F3.
    let mut filter = InputFilter::default();
    filter.expect_cursor();
    assert_eq!(filter.advance(b"\x1b[1;2R"), [InputEvent::Reply(Reply::Cursor { row: 1, column: 2 })]);
    assert_eq!(filter.advance(b"\x1b[1;2R"), [InputEvent::Typed(b"\x1b[1;2R".to_vec())]);
}

#[test]
fn the_escape_key_does_not_wait_and_a_slow_reply_is_not_typed() {
    let mut filter = InputFilter::default();
    assert_eq!(filter.advance(b"\x1b"), []);
    assert!(filter.wait().is_some_and(|wait| wait.as_millis() <= 20));
    assert_eq!(filter.flush(), [InputEvent::Typed(b"\x1b".to_vec())]);
    assert_eq!(filter.wait(), None);
    assert_eq!(filter.advance(b"\x1b]"), []);
    assert_eq!(filter.flush(), [InputEvent::Typed(b"\x1b]".to_vec())]);

    assert_eq!(filter.advance(b"\x1b]11;rgb:a"), []);
    assert!(filter.wait().is_some_and(|wait| wait.as_millis() >= 500));
    assert_eq!(filter.advance(b"a/00/00\x07"), [InputEvent::Color(ColorReply { index: 257, rgb: (0xaaaa, 0, 0) })]);
    assert_eq!(filter.advance(b"\x1b]11;rgb:a"), []);
    assert_eq!(filter.flush(), []);
}

#[test]
fn utf8_mouse_coordinates() {
    let bytes = b"\x1b[M@\xc3\xa0\xc2\xa0";
    for split in 0..=bytes.len() {
        let mut filter = InputFilter::default();
        filter.set_utf8_mouse(true);
        let mut events = filter.advance(&bytes[..split]);
        events.extend(filter.advance(&bytes[split..]));
        assert_eq!(events, [InputEvent::Mouse { bytes: bytes.to_vec(), active: false }]);
    }
}

fn answers(screen: &mut Screen, colors: &Colors, bytes: &[u8]) -> Vec<String> {
    let mut answers = Vec::new();
    for event in OutputFilter::default().advance(bytes) {
        match event {
            OutputEvent::Bytes(bytes) => screen.advance(&bytes),
            OutputEvent::Query(query) => {
                answers.push(String::from_utf8_lossy(&query.answer(screen, colors)).into_owned())
            }
            other => panic!("{other:?}"),
        }
    }
    answers
}

#[test]
fn answers_come_from_the_screen_and_the_real_colours() {
    let mut screen = Screen::new(crate::Size { cols: 84, rows: 32 });
    let mut colors = Colors::default();
    assert_eq!(colors.dark(), None);
    assert_eq!(answers(&mut screen, &colors, b"\x1b[?996n\x1b[?u"), ["", ""]);
    colors.set(ColorReply { index: 257, rgb: (0xf0f0, 0xabcd, 0x0808) });
    colors.kitty_keyboard = true;
    assert_eq!(colors.dark(), Some(false));
    let found = answers(
        &mut screen,
        &colors,
        b"\x1b[4;29r\x1b[?6h\x1b[7;9H\x1b[6n\x1b[?6n\x1b[?6$p\x1b[?7777$p\x1bP$qr\x1b\\\x1b[18t\x1b[?996n\
          \x1b]11;?\x07\x1b]4;3;rgb:ff/88/00\x07\x1b]4;3;?\x07\x1b[>5u\x1b[?u\x1b[>4;2m\x1b[?4m\x1bP+q524742\x1b\\",
    );
    assert_eq!(
        found,
        [
            "\x1b[7;9R",
            "\x1b[?7;9R",
            "\x1b[?6;1$y",
            "\x1b[?7777;0$y",
            "\x1bP1$r4;29r\x1b\\",
            "\x1b[8;32;84t",
            "\x1b[?997;2n",
            "\x1b]11;rgb:f0f0/abcd/0808\x07",
            "\x1b]4;3;rgb:ffff/8888/0000\x07",
            "\x1b[?5u",
            "\x1b[>4;2m",
            "\x1bP1+r524742=382F382F38\x1b\\",
        ]
    );
}
