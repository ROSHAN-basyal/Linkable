use crate::tls::KeyMaterial;
use anyhow::{Context, Result};
use std::fs::{DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use tempfile::NamedTempFile;

const MAX_IDENTITY_SIZE: usize = 16 * 1024;
const IDENTITY_NAME: &str = "identity.key";
const PIN_NAME: &str = "pc.pin";

pub(super) fn load(dir: &Path) -> Result<(KeyMaterial, Option<[u8; 32]>)> {
    DirBuilder::new().mode(0o700).recursive(true).create(dir)?;
    let handle = OpenOptions::new().read(true).custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW).open(dir)?;
    handle.set_permissions(Permissions::from_mode(0o700))?;
    let pin = read_private(&dir.join(PIN_NAME), 32)?
        .map(|bytes| <[u8; 32]>::try_from(bytes).map_err(|_| anyhow::anyhow!("invalid PC pin")))
        .transpose()?;
    let path = dir.join(IDENTITY_NAME);
    let key = match read_private(&path, MAX_IDENTITY_SIZE)? {
        Some(bytes) => KeyMaterial::decode(&bytes)?,
        None => {
            anyhow::ensure!(pin.is_none(), "phone identity missing for existing pairing");
            let key = KeyMaterial::generate()?;
            match staged(dir, &key.encode()?)?.persist_noclobber(&path) {
                Ok(_) => key,
                Err(e) if e.error.kind() == io::ErrorKind::AlreadyExists => {
                    let bytes =
                        read_private(&path, MAX_IDENTITY_SIZE)?.context("concurrent phone identity disappeared")?;
                    KeyMaterial::decode(&bytes)?
                }
                Err(e) => return Err(e.error).context("store phone identity"),
            }
        }
    };
    handle.sync_all()?;
    Ok((key, pin))
}

pub(super) fn save_pin(dir: &Path, spki: &[u8; 32]) -> Result<()> {
    staged(dir, spki)?.persist(dir.join(PIN_NAME)).map_err(|e| e.error)?;
    File::open(dir)?.sync_all()?;
    Ok(())
}

fn staged(dir: &Path, bytes: &[u8]) -> io::Result<NamedTempFile> {
    let mut file = NamedTempFile::new_in(dir)?;
    file.as_file().set_permissions(Permissions::from_mode(0o600))?;
    file.write_all(bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn read_private(path: &Path, cap: usize) -> io::Result<Option<Vec<u8>>> {
    let file = match OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.permissions().mode() & 0o777 != 0o600 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "phone state must be private"));
    }
    let mut bytes = Vec::new();
    file.take((cap + 1) as u64).read_to_end(&mut bytes)?;
    if bytes.len() > cap {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "phone state is too large"));
    }
    Ok(Some(bytes))
}
