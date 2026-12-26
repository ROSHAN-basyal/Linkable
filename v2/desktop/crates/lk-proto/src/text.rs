//! Cleaning of names that come from the other device.

const MAX_NAME_CHARS: usize = 64;
const MAX_FILE_NAME_BYTES: usize = 200;

/// Characters that can hide or reorder text on screen.
fn is_deceptive(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}')
}

pub fn device_name(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| !c.is_control() && !is_deceptive(*c)).take(MAX_NAME_CHARS).collect();
    let clean = clean.trim();
    if clean.is_empty() { "Unknown device".into() } else { clean.into() }
}

/// A safe single path component (PROTOCOL.md 5.3). The extension survives shortening.
pub fn file_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control() && !is_deceptive(*c)).collect();
    let clean = clean.trim().trim_start_matches(|c: char| c == '.' || c.is_whitespace()).trim_end_matches(['.', ' ']);
    if clean.is_empty() {
        return "file".into();
    }
    if clean.len() <= MAX_FILE_NAME_BYTES {
        return clean.into();
    }
    let (stem, extension) = match clean.rfind('.') {
        Some(dot) if dot > 0 && clean.len() - dot <= 20 => clean.split_at(dot),
        _ => (clean, ""),
    };
    let mut end = MAX_FILE_NAME_BYTES - extension.len();
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{extension}", &stem[..end])
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn matches_shared_vectors() {
        let raw = include_str!("../../../../docs/vectors.json");
        let vectors: serde_json::Value = serde_json::from_str(raw).unwrap();
        let cases = vectors["file_names"].as_array().unwrap();
        assert!(!cases.is_empty());
        for case in cases {
            assert_eq!(file_name(case["raw"].as_str().unwrap()), case["safe"].as_str().unwrap());
        }
    }

    #[test]
    fn leading_spaces_between_dots_are_removed() {
        assert_eq!(file_name(". .bashrc"), "bashrc");
    }

    #[test]
    fn long_names_keep_their_extension() {
        let name = file_name(&format!("{}.jpeg", "é".repeat(300)));
        assert!(name.len() <= 200 && name.ends_with("é.jpeg"));
        assert_eq!(file_name(&"a".repeat(500)).len(), 200);
    }

    #[test]
    fn device_names() {
        assert_eq!(device_name("  Pixel\u{202e}\n 8 "), "Pixel 8");
        assert_eq!(device_name("\t"), "Unknown device");
        assert_eq!(device_name(&"x".repeat(100)).len(), 64);
    }
}
