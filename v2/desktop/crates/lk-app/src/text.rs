//! Cleaning of text that came from a phone or a program before it is shown.
//! Widgets never treat it as markup; this keeps it short and stops it from hiding or reordering other text.

/// Longest title or name in a list.
pub const LINE: usize = 120;
/// Longest message in the recent list, which shows three lines.
pub const PREVIEW: usize = 600;
/// Longest message in the reply window.
pub const MESSAGE: usize = 8_000;

/// Direction overrides can make text look like something else. Joiners stay: emoji and many scripts need them.
fn is_harmful(c: char) -> bool {
    matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{200e}' | '\u{200f}' | '\u{feff}' | '\u{2028}' | '\u{2029}')
}

/// Takes no space on the screen or looks like a space. Text of only these looks empty.
fn is_invisible(c: char) -> bool {
    c.is_whitespace()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
            | '\u{200b}'..='\u{200f}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
            | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// One line without control characters. Empty when nothing of it could be seen.
pub fn line(raw: &str, max: usize) -> String {
    let mut out = String::new();
    let mut left = max;
    for c in raw.trim().chars() {
        let c = if matches!(c, '\n' | '\t' | '\r') { ' ' } else { c };
        if c.is_control() || is_harmful(c) || (c == ' ' && out.ends_with(' ')) {
            continue;
        }
        if left == 0 {
            out.truncate(out.trim_end().len());
            out.push('…');
            return out;
        }
        out.push(c);
        left -= 1;
    }
    out.truncate(out.trim_end().len());
    if out.chars().all(is_invisible) {
        out.clear();
    }
    out
}

/// Several lines; more than one empty line in a row is joined.
pub fn block(raw: &str, max: usize) -> String {
    let mut out = String::new();
    let mut left = max;
    for c in raw.trim().chars() {
        let c = if c == '\t' { ' ' } else { c };
        if (c.is_control() && c != '\n') || is_harmful(c) || (c == '\n' && out.ends_with("\n\n")) {
            continue;
        }
        if left == 0 {
            out.push('…');
            return out;
        }
        out.push(c);
        left -= 1;
    }
    out
}

/// A name in a sentence or list, with something to show when nothing is left of it.
pub fn name_or(raw: &str, fallback: &str) -> String {
    let clean = line(raw, LINE);
    if clean.is_empty() { fallback.into() } else { clean }
}

/// `WhatsApp · Mom`
pub fn heading(app: &str, title: &str) -> String {
    let (app, title) = (line(app, LINE), line(title, LINE));
    match (app.is_empty(), title.is_empty()) {
        (true, true) => crate::strings::APP_NAME.into(),
        (false, true) => app,
        (true, false) => title,
        _ if app == title => app,
        _ => format!("{app} · {title}"),
    }
}

/// An answer of the daemon as a sentence.
pub fn sentence(raw: &str) -> String {
    let clean = line(raw, 200);
    if clean.is_empty() || clean.ends_with(['.', '!', '?', '…']) { clean } else { format!("{clean}.") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_one_line() {
        assert_eq!(line("  Mom\nis\r\n\there\u{7} ", LINE), "Mom is here");
        assert_eq!(line("invoice\u{202e}fdp.exe", LINE), "invoicefdp.exe");
        assert_eq!(line("\u{202e}\u{0}", LINE), "");
        assert_eq!(line("\u{200b} \u{3164}\u{2060}\u{ad}", LINE), "");
        assert_eq!(name_or("\u{200b}", "Phone"), "Phone");
        assert_eq!(line("می\u{200c}خواهم", LINE), "می\u{200c}خواهم");
    }

    #[test]
    fn long_text_is_cut() {
        assert_eq!(line(&"é".repeat(500), 5), "ééééé…");
        assert_eq!(line("abcd efgh", 5), "abcd…");
        assert_eq!(line("abcde", 5), "abcde");
        assert_eq!(block(&"x\n".repeat(1_000_000), 100).chars().count(), 101);
    }

    #[test]
    fn a_block_keeps_lines_and_emoji() {
        assert_eq!(block("a\r\nb\n\n\n\n\nc\t!\u{1b}[31m", MESSAGE), "a\nb\n\nc ![31m");
        assert_eq!(block("👨‍👩‍👧 ok", MESSAGE), "👨‍👩‍👧 ok");
    }

    #[test]
    fn headings() {
        assert_eq!(heading("WhatsApp", "Mom"), "WhatsApp · Mom");
        assert_eq!(heading("Clock", "Clock"), "Clock");
        assert_eq!(heading("", "Mom"), "Mom");
        assert_eq!(heading("Mail\n", " "), "Mail");
        assert_eq!(heading("", ""), "Linkable");
    }

    #[test]
    fn sentences_end_once() {
        assert_eq!(sentence("The phone is offline"), "The phone is offline.");
        assert_eq!(sentence("Done.\n"), "Done.");
        assert_eq!(sentence(" "), "");
    }
}
