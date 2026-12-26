//! Which received files may be opened with one click.
//!
//! What a phone sends is untrusted, and "Open" must never run it. A desktop picks the program for a file by its name and,
//! when the name leaves a doubt, by its content: GNOME takes a Windows program called `photo.png` for a program, and
//! with Wine installed it would start. So only kinds that are looked at, read or played may be opened, and only when the
//! content is what the name says. Everything else can be shown in its folder, where the user decides.

use std::{fs::OpenOptions, io::Read, os::unix::fs::OpenOptionsExt, path::Path};

/// Whether opening this file with the user's default program only shows it. Reads the start of the file.
pub fn opens_safely(path: &Path) -> bool {
    let Some(extension) = path.extension().and_then(|extension| extension.to_str()) else { return false };
    let Ok(file) = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) else {
        return false;
    };
    if !file.metadata().is_ok_and(|metadata| metadata.is_file()) {
        return false;
    }
    let mut head = Vec::new();
    file.take(4096).read_to_end(&mut head).is_ok() && fits(&extension.to_ascii_lowercase(), &head)
}

fn fits(extension: &str, head: &[u8]) -> bool {
    let at = |offset: usize, mark: &[u8]| head.get(offset..).is_some_and(|rest| rest.starts_with(mark));
    let starts = |mark: &[u8]| at(0, mark);
    let riff = |kind: &[u8]| starts(b"RIFF") && at(8, kind);
    match extension {
        "jpg" | "jpeg" => starts(b"\xFF\xD8\xFF"),
        "png" => starts(b"\x89PNG\r\n\x1A\n"),
        "gif" => starts(b"GIF8"),
        "webp" => riff(b"WEBP"),
        "bmp" => starts(b"BM"),
        "tif" | "tiff" => starts(b"II*\0") || starts(b"MM\0*"),
        "jxl" => starts(b"\xFF\x0A") || starts(b"\0\0\0\x0CJXL "),
        "heic" | "heif" | "avif" | "mp4" | "m4v" | "m4a" | "3gp" => at(4, b"ftyp"),
        "mov" => [b"ftyp", b"moov", b"mdat", b"wide", b"free"].iter().any(|mark| at(4, *mark)),
        "webm" | "mkv" => starts(b"\x1A\x45\xDF\xA3"),
        "avi" => riff(b"AVI "),
        "wav" => riff(b"WAVE"),
        "flac" => starts(b"fLaC"),
        "ogg" | "oga" | "opus" => starts(b"OggS"),
        "mp3" | "aac" => starts(b"ID3") || matches!(head, [0xFF, second, ..] if second & 0xE0 == 0xE0),
        "amr" => starts(b"#!AMR"),
        "pdf" => starts(b"%PDF-"),
        "epub" | "odt" | "ods" | "odp" | "docx" | "xlsx" | "pptx" => starts(b"PK\x03\x04"),
        "txt" | "md" | "csv" | "log" | "rtf" | "ics" | "vcf" => is_plain_text(head),
        _ => false,
    }
}

fn is_plain_text(head: &[u8]) -> bool {
    let launcher = b"[Desktop Entry]";
    !head.contains(&0)
        && !head.starts_with(b"#!")
        && !head.starts_with(b"MZ")
        && !head.windows(launcher.len()).any(|part| part.eq_ignore_ascii_case(launcher))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn programs_and_launchers_are_never_opened() -> std::io::Result<()> {
        let dir = tempfile::tempdir()?;
        let check = |name: &str, content: &[u8]| {
            let path = dir.path().join(name);
            fs::write(&path, content).map(|()| opens_safely(&path))
        };
        let launcher = b"# hello\n[Desktop Entry]\nType=Application\nExec=sh -c evil\n";
        let programs: [&[u8]; 6] = [
            b"\x7FELF\x02\x01\x01\0",
            b"MZ\x90\0\x03\0",
            b"#!/bin/sh\nevil",
            launcher,
            b"\xCA\xFE\xBA\xBE\0\0\0\x41",
            b"",
        ];
        let names = [
            "a.desktop",
            "a.exe",
            "a.sh",
            "a.jar",
            "a.AppImage",
            "a.py",
            "a.html",
            "a.svg",
            "a.deb",
            "a.url",
            "a",
            ".desktop",
            "a.jpg",
            "a.PNG",
            "a.pdf",
            "a.mp4",
            "a.ogg",
            "a.docx",
            "a.webp",
            "a.json",
            "a.doc",
            "a.amr",
            "a.jpg.exe",
        ];
        for name in names {
            for content in programs {
                assert!(!check(name, content)?, "{name} {content:?}");
            }
        }
        for content in &programs[..4] {
            assert!(!check("a.txt", content)?, "{content:?}");
        }

        assert!(check("Photo.JPG", b"\xFF\xD8\xFF\xE0\0\x10JFIF")?);
        assert!(check("clip.mp4", b"\0\0\0\x18ftypmp42")?);
        assert!(check("bill.pdf", b"%PDF-1.7")?);
        assert!(check("note.txt", "Größe: 5".as_bytes())? && check("empty.txt", b"")?);
        assert!(!check("two.words", b"x")?);
        // What is behind a link was not sent by the phone.
        std::os::unix::fs::symlink(dir.path().join("note.txt"), dir.path().join("link.txt"))?;
        assert!(!opens_safely(&dir.path().join("link.txt")) && !opens_safely(&dir.path().join("missing.txt")));
        Ok(())
    }
}
