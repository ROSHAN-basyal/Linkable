//! The pictures of the phone's apps, kept on disk so that a phone sends each of them only once.

use super::Notifications;
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, DirBuilder},
    io::{self, Cursor},
    os::unix::fs::{DirBuilderExt, MetadataExt},
    path::{Path, PathBuf},
};
use tokio::{sync::mpsc, task};

const MAX_SIZE: usize = 64 * 1024;
const MAX_DIMENSION: u32 = 96;
const MAX_ICONS: usize = 500;
pub(super) const MAX_ENCODED: usize = MAX_SIZE.div_ceil(3) * 4;

pub(super) struct Icon {
    pub hash: String,
    pub encoded: String,
}

/// The icons on disk, the longest unused first.
#[derive(Default)]
pub(super) struct Known(VecDeque<(String, PathBuf)>);

impl Known {
    pub(super) fn path(&self, hash: &str) -> Option<&PathBuf> {
        self.0.iter().find(|(known, _)| known == hash).map(|(_, path)| path)
    }

    pub(super) fn hashes(&self) -> Vec<String> {
        self.0.iter().map(|(hash, _)| hash.clone()).collect()
    }

    /// Note that an icon is in use. False when it is not known.
    pub(super) fn touch(&mut self, hash: &str) -> bool {
        let found = self.0.iter().position(|(known, _)| known == hash).and_then(|position| self.0.remove(position));
        found.map(|icon| self.0.push_back(icon)).is_some()
    }

    /// Returns the files that have to go to make room.
    fn insert(&mut self, hash: String, path: PathBuf) -> Vec<PathBuf> {
        if !self.touch(&hash) {
            self.0.push_back((hash, path));
        }
        let surplus = self.0.len().saturating_sub(MAX_ICONS);
        self.0.drain(..surplus).map(|(_, path)| path).collect()
    }
}

impl Notifications {
    pub(crate) async fn load_icons(&self) {
        let dir = self.inner.cache.clone();
        match task::spawn_blocking(move || read_cache(&dir)).await {
            Ok(Ok(icons)) => {
                self.state().icons = icons;
                self.publish();
            }
            _ => tracing::warn!("The icons for notifications could not be loaded"),
        }
    }

    pub(super) async fn cache_icons(&self, mut jobs: mpsc::Receiver<Icon>) {
        while let Some(icon) = jobs.recv().await {
            let dir = self.inner.cache.clone();
            let hash = icon.hash.clone();
            let saved = task::spawn_blocking(move || write_icon(&dir, icon)).await;
            let surplus = {
                let mut state = self.state();
                state.pending_icons.remove(&hash);
                match saved {
                    Ok(Ok(path)) => state.icons.insert(hash, path),
                    // The popup appears without a picture.
                    _ => Vec::new(),
                }
            };
            self.publish();
            for path in surplus {
                let _ = tokio::fs::remove_file(path).await;
            }
        }
    }
}

pub(super) fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f'))
}

fn validate_dir(dir: &Path) -> Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let info = dir.symlink_metadata()?;
    if !info.is_dir() || info.uid() != nix::unistd::geteuid().as_raw() || info.mode() & 0o022 != 0 {
        bail!("Invalid notification icon directory");
    }
    Ok(())
}

/// Only names and sizes are looked at: whatever is in this folder was checked before it was written.
fn read_cache(dir: &Path) -> Result<Known> {
    validate_dir(dir)?;
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)?.flatten() {
        let name = entry.file_name();
        let Some(hash) = name.to_str().and_then(|s| s.strip_suffix(".png")).filter(|s| valid_hash(s)) else { continue };
        let Ok(info) = entry.metadata() else { continue };
        if info.is_file() {
            found.push((info.modified()?, hash.to_owned(), entry.path()));
        }
    }
    found.sort_unstable();
    let mut known = Known::default();
    for (_, hash, path) in found {
        for surplus in known.insert(hash, path) {
            let _ = fs::remove_file(surplus);
        }
    }
    Ok(known)
}

fn write_icon(dir: &Path, icon: Icon) -> Result<PathBuf> {
    let png = STANDARD.decode(icon.encoded).context("Invalid icon encoding")?;
    if png.len() > MAX_SIZE || format!("{:x}", Sha256::digest(&png)) != icon.hash {
        bail!("Invalid notification icon");
    }
    let (pixels, info) = decode_png(Cursor::new(png))?;
    // Written anew, so that the desktop's image loader never sees a byte that comes from the phone.
    validate_dir(dir)?;
    let path = dir.join(format!("{}.png", icon.hash));
    let mut temporary = tempfile::NamedTempFile::new_in(dir)?;
    {
        let mut encoder = png::Encoder::new(temporary.as_file_mut(), info.width, info.height);
        encoder.set_color(info.color_type);
        encoder.set_depth(info.bit_depth);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&pixels[..info.buffer_size()])?;
        writer.finish()?;
    }
    temporary.persist(&path)?;
    Ok(path)
}

fn decode_png<R: io::BufRead + io::Seek>(input: R) -> Result<(Vec<u8>, png::OutputInfo)> {
    let mut decoder = png::Decoder::new_with_limits(input, png::Limits { bytes: 256 * 1024 });
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    decoder.set_ignore_text_chunk(true);
    decoder.set_ignore_iccp_chunk(true);
    let mut reader = decoder.read_info()?;
    let info = reader.info();
    if info.width > MAX_DIMENSION || info.height > MAX_DIMENSION || info.animation_control.is_some() {
        bail!("Notification icon has unsupported dimensions or animation");
    }
    let len = reader.output_buffer_size().context("Invalid notification icon size")?;
    let mut pixels = vec![0; len];
    let info = reader.next_frame(&mut pixels)?;
    reader.finish()?;
    Ok((pixels, info))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A PNG and its hash.
    pub(in super::super) fn picture(width: u32, height: u32) -> Result<(String, String)> {
        let mut png = Vec::new();
        {
            let mut writer = png::Encoder::new(&mut png, width, height).write_header()?;
            writer.write_image_data(&vec![42; (width * height) as usize])?;
            writer.finish()?;
        }
        Ok((format!("{:x}", Sha256::digest(&png)), STANDARD.encode(&png)))
    }

    #[test]
    fn only_bounded_verified_pngs_are_cached() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let cache = temp.path().join("icons");
        let (hash, encoded) = picture(4, 4)?;
        let path = write_icon(&cache, Icon { hash: hash.clone(), encoded: encoded.clone() })?;
        assert_eq!(read_cache(&cache)?.path(&hash), Some(&path));
        assert!(write_icon(&cache, Icon { hash: "a".repeat(64), encoded }).is_err());

        let (hash, encoded) = picture(97, 1)?;
        assert!(write_icon(&cache, Icon { hash, encoded }).is_err());
        assert_eq!(read_cache(&cache)?.hashes().len(), 1);
        Ok(())
    }

    #[test]
    fn the_longest_unused_icon_makes_room() {
        let mut known = Known::default();
        let name = |index: usize| (format!("{index:064}"), PathBuf::from(format!("{index}.png")));
        for index in 0..MAX_ICONS {
            assert!(known.insert(name(index).0, name(index).1).is_empty());
        }
        assert!(known.touch(&name(0).0));
        assert_eq!(known.insert(name(MAX_ICONS).0, name(MAX_ICONS).1), [name(1).1]);
        assert!(known.path(&name(0).0).is_some() && known.path(&name(1).0).is_none());
    }
}
