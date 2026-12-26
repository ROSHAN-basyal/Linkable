//! The answers of the shared terminal, taken from its model and the colours of the PC terminal.

use super::color::{Colors, FOREGROUND, expand};
use super::query::Query;
use crate::screen::Screen;
use std::fmt::Write;

/// Pixels are not shared between viewers. A plausible cell keeps programs that divide by it alive.
const CELL_WIDTH: u32 = 10;
const CELL_HEIGHT: u32 = 20;

impl Query {
    /// An empty answer means that the terminal stays silent.
    pub(crate) fn answer(&self, screen: &Screen, colors: &Colors) -> Vec<u8> {
        match self {
            Self::PrimaryAttributes => b"\x1b[?62;22c".to_vec(),
            Self::SecondaryAttributes => b"\x1b[>1;0;0c".to_vec(),
            Self::TertiaryAttributes => b"\x1bP!|00000000\x1b\\".to_vec(),
            Self::DeviceStatus { private, code } => status(screen, colors, *private, *code),
            Self::Mode { private, number } => {
                let (prefix, state) =
                    if *private { ("?", screen.private_mode(*number)) } else { ("", screen.standard_mode(*number)) };
                format!("\x1b[{prefix}{number};{state}$y").into_bytes()
            }
            Self::Version => concat!("\x1bP>|Linkable ", env!("CARGO_PKG_VERSION"), "\x1b\\").as_bytes().to_vec(),
            // Only when the keys of the PC terminal can really arrive in that encoding.
            Self::Keyboard if colors.kitty_keyboard => format!("\x1b[?{}u", screen.keyboard_flags()).into_bytes(),
            Self::ModifyOtherKeys => format!("\x1b[>4;{}m", screen.modify_other_keys()).into_bytes(),
            Self::StatusString(setting) => match screen.status_string(setting) {
                Some(setting) => [b"\x1bP1$r", setting.as_slice(), b"\x1b\\"].concat(),
                None => b"\x1bP0$r\x1b\\".to_vec(),
            },
            Self::Termcap(names) => termcap(names).into_bytes(),
            Self::Resource => b"\x1bP0+R\x1b\\".to_vec(),
            Self::Color { index, bell } => color(screen, colors, *index, *bell),
            // The clipboard is never read. An empty answer lets the program go on at once.
            Self::Clipboard { selection, bell } => {
                [b"\x1b]52;", selection.as_slice(), b";", end(*bell).as_bytes()].concat()
            }
            Self::Window(operation) => window(screen, *operation).into_bytes(),
            Self::DisplayExtent => {
                let crate::Size { cols, rows } = screen.size();
                format!("\x1b[{rows};{cols};1;1;1\"w").into_bytes()
            }
            Self::Graphics(item) => format!("\x1b[?{item};3;0S").into_bytes(),
            Self::Parameters(kind) => format!("\x1b[{};1;1;128;128;1;0x", kind + 2).into_bytes(),
            Self::Checksum(id) => format!("\x1bP{id}!~0000\x1b\\").into_bytes(),
            Self::PresentationState => b"\x1bP0$u\x1b\\".to_vec(),
            Self::TerminalState => b"\x1bP0$s\x1b\\".to_vec(),
            Self::Locator => b"\x1b[0&w".to_vec(),
            Self::Keyboard | Self::Unsupported => Vec::new(),
        }
    }
}

fn end(bell: bool) -> &'static str {
    if bell { "\x07" } else { "\x1b\\" }
}

fn color(screen: &Screen, colors: &Colors, index: u16, bell: bool) -> Vec<u8> {
    let color = screen.palette(usize::from(index)).map(expand).or_else(|| colors.get(index));
    let Some((r, g, b)) = color else { return Vec::new() };
    let code = if index < FOREGROUND { format!("4;{index}") } else { (index - FOREGROUND + 10).to_string() };
    format!("\x1b]{code};rgb:{r:04x}/{g:04x}/{b:04x}{}", end(bell)).into_bytes()
}

fn status(screen: &Screen, colors: &Colors, private: bool, code: u16) -> Vec<u8> {
    match (private, code) {
        (_, 6) => {
            let (row, col) = screen.cursor_report();
            let prefix = if private { "?" } else { "" };
            format!("\x1b[{prefix}{row};{col}R").into_bytes()
        }
        (false, 5) => b"\x1b[0n".to_vec(),
        // No printer, no locator, no user keys: the reports of a plain terminal.
        (true, 15) => b"\x1b[?13n".to_vec(),
        (true, 25) => b"\x1b[?21n".to_vec(),
        (true, 26) => b"\x1b[?27;1;0;0n".to_vec(),
        (true, 53 | 55) => b"\x1b[?53n".to_vec(),
        (true, 56) => b"\x1b[?57;0n".to_vec(),
        (true, 62) => b"\x1b[0*{".to_vec(),
        (true, 75) => b"\x1b[?70n".to_vec(),
        (true, 85) => b"\x1b[?83n".to_vec(),
        (true, 996) => match colors.dark() {
            Some(true) => b"\x1b[?997;1n".to_vec(),
            Some(false) => b"\x1b[?997;2n".to_vec(),
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

fn window(screen: &Screen, operation: u16) -> String {
    let crate::Size { cols, rows } = screen.size();
    let (width, height) = (u32::from(cols) * CELL_WIDTH, u32::from(rows) * CELL_HEIGHT);
    match operation {
        11 => "\x1b[1t".to_owned(),
        13 => "\x1b[3;0;0t".to_owned(),
        14 => format!("\x1b[4;{height};{width}t"),
        15 => format!("\x1b[5;{height};{width}t"),
        16 => format!("\x1b[6;{CELL_HEIGHT};{CELL_WIDTH}t"),
        18 => format!("\x1b[8;{rows};{cols}t"),
        19 => format!("\x1b[9;{rows};{cols}t"),
        // A title that a program can read back could be used to type commands, so it stays empty.
        20 => "\x1b]L\x1b\\".to_owned(),
        21 => "\x1b]l\x1b\\".to_owned(),
        _ => String::new(),
    }
}

/// XTGETTCAP: names and values are hexadecimal. Like xterm, stop at the first unknown name.
fn termcap(names: &[u8]) -> String {
    let mut known = Vec::new();
    for name in names.split(|&byte| byte == b';') {
        let Some(value) = unhex(name).and_then(|name| capability(&name)) else { break };
        let mut entry: String = name.iter().copied().map(char::from).collect();
        entry.push('=');
        for byte in value {
            let _ = write!(entry, "{byte:02X}");
        }
        known.push(entry);
    }
    if known.is_empty() { "\x1bP0+r\x1b\\".to_owned() } else { format!("\x1bP1+r{}\x1b\\", known.join(";")) }
}

fn unhex(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.is_empty() || !bytes.len().is_multiple_of(2) || bytes.len() > 64 {
        return None;
    }
    let digit = |byte: u8| char::from(byte).to_digit(16);
    bytes.as_chunks().0.iter().map(|&[high, low]| Some((digit(high)? * 16 + digit(low)?) as u8)).collect()
}

fn capability(name: &[u8]) -> Option<&'static [u8]> {
    // xterm-256color with 24-bit colour, which every viewer can show.
    Some(match name {
        b"TN" | b"name" => b"xterm-256color",
        b"Co" | b"colors" => b"256",
        b"RGB" => b"8/8/8",
        b"hpa" => b"\x1b[%i%p1%dG",
        b"ku" | b"kcuu1" => b"\x1bOA",
        b"kd" | b"kcud1" => b"\x1bOB",
        b"kr" | b"kcuf1" => b"\x1bOC",
        b"kl" | b"kcub1" => b"\x1bOD",
        b"kh" | b"khome" => b"\x1bOH",
        b"@7" | b"kend" => b"\x1bOF",
        b"kI" | b"kich1" => b"\x1b[2~",
        b"kD" | b"kdch1" => b"\x1b[3~",
        b"kP" | b"kpp" => b"\x1b[5~",
        b"kN" | b"knp" => b"\x1b[6~",
        b"kB" | b"kcbt" => b"\x1b[Z",
        b"k1" | b"kf1" => b"\x1bOP",
        b"k2" | b"kf2" => b"\x1bOQ",
        b"k3" | b"kf3" => b"\x1bOR",
        b"k4" | b"kf4" => b"\x1bOS",
        b"k5" | b"kf5" => b"\x1b[15~",
        b"k6" | b"kf6" => b"\x1b[17~",
        b"k7" | b"kf7" => b"\x1b[18~",
        b"k8" | b"kf8" => b"\x1b[19~",
        b"k9" | b"kf9" => b"\x1b[20~",
        b"k;" | b"kf10" => b"\x1b[21~",
        b"F1" | b"kf11" => b"\x1b[23~",
        b"F2" | b"kf12" => b"\x1b[24~",
        _ => return None,
    })
}
