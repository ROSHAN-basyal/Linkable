//! App icons of notifications. The files were written by the daemon but came from a phone,
//! so only small PNG files with sane dimensions reach the image decoder.

use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

/// PROTOCOL.md 3.3: at most 64 KiB and 96×96. A little room is left for the daemon's own files.
const MAX_BYTES: u64 = 64 * 1024;
const MAX_SIDE: u32 = 256;
/// Icons are few (one per app), so the cache only needs a limit against misuse.
const MAX_CACHED: usize = 200;

/// Loaded icons by path. Icon files are named after their content, so they never change.
#[derive(Clone, Default)]
pub struct Icons(Rc<RefCell<HashMap<PathBuf, Option<gdk::Texture>>>>);

impl Icons {
    pub async fn load(&self, path: PathBuf) -> Option<gdk::Texture> {
        if let Some(known) = self.0.borrow().get(&path) {
            return known.clone();
        }
        let source = path.clone();
        let texture = gio::spawn_blocking(move || read(&source)).await.ok().flatten();
        let mut cache = self.0.borrow_mut();
        if cache.len() >= MAX_CACHED {
            cache.clear();
        }
        cache.insert(path, texture.clone());
        texture
    }
}

fn read(path: &Path) -> Option<gdk::Texture> {
    let mut bytes = Vec::new();
    File::open(path).ok()?.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if !is_small_png(&bytes) {
        return None;
    }
    gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok()
}

fn is_small_png(bytes: &[u8]) -> bool {
    let side = |at: usize| bytes.get(at..at + 4).and_then(|b| b.try_into().ok()).map(u32::from_be_bytes);
    let small = |side: Option<u32>| side.is_some_and(|side| (1..=MAX_SIDE).contains(&side));
    bytes.len() as u64 <= MAX_BYTES
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR")
        && small(side(16))
        && small(side(20))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        bytes.extend(width.to_be_bytes());
        bytes.extend(height.to_be_bytes());
        bytes
    }

    #[test]
    fn only_small_png_files() {
        assert!(is_small_png(&png(96, 96)));
        assert!(!is_small_png(&png(100_000, 100_000)));
        assert!(!is_small_png(&png(0, 96)));
        assert!(!is_small_png(&png(96, 96)[..20]));
        assert!(!is_small_png(b"GIF89a"));
        let mut long = png(96, 96);
        long.resize(70_000, 0);
        assert!(!is_small_png(&long));
    }
}
