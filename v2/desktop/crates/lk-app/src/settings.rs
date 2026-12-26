//! The size of the window. It is worth remembering but not worth an error message.

use gtk::glib;
use std::path::PathBuf;

const SMALLEST: (i32, i32) = (360, 420);
const NORMAL: (i32, i32) = (460, 640);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub width: i32,
    pub height: i32,
    pub maximized: bool,
}

fn path() -> PathBuf {
    let state = std::env::var_os("XDG_STATE_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
    state.unwrap_or_else(|| glib::home_dir().join(".local/state")).join("linkable2").join("window")
}

fn parse(text: &str) -> Size {
    let mut words = text.split_whitespace();
    let mut side = |smallest: i32, normal: i32| {
        words.next().and_then(|word| word.parse().ok()).map_or(normal, |side: i32| side.clamp(smallest, 10_000))
    };
    let (width, height) = (side(SMALLEST.0, NORMAL.0), side(SMALLEST.1, NORMAL.1));
    Size { width, height, maximized: words.next() == Some("maximized") }
}

pub fn load() -> Size {
    parse(&std::fs::read_to_string(path()).unwrap_or_default())
}

pub fn save(size: Size) {
    let path = path();
    let maximized = if size.maximized { " maximized" } else { "" };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, format!("{} {}{maximized}\n", size.width, size.height));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse(""), Size { width: 460, height: 640, maximized: false });
        assert_eq!(parse("800 700 maximized\n"), Size { width: 800, height: 700, maximized: true });
        assert_eq!(parse("1 -5"), Size { width: 360, height: 420, maximized: false });
        assert_eq!(parse("x"), Size { width: 460, height: 640, maximized: false });
    }
}
