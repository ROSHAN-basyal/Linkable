//! Where the hosts of shared terminals listen.

use crate::sys;
use lk_proto::paths;
use std::fs;
use std::io;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

pub(crate) fn path(id: &str) -> io::Result<PathBuf> {
    if !paths::is_term_id(id) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(paths::terms_dir()?.join(format!("{id}.sock")))
}

/// The ids of all sockets, also those whose host is gone.
pub(crate) fn ids() -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(paths::terms_dir()?) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    Ok(entries
        .flatten()
        .filter_map(|entry| entry.file_name().to_str()?.strip_suffix(".sock").map(str::to_owned))
        .filter(|id| paths::is_term_id(id))
        .collect())
}

pub(crate) fn connect(path: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(path)?;
    if !sys::same_user(&stream)? {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(stream)
}

/// Creates the directory for the sockets, and makes sure that nobody else can get in.
fn create_directory() -> io::Result<()> {
    for path in [paths::runtime_dir()?, paths::terms_dir()?] {
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => (),
        }
        let metadata = fs::symlink_metadata(&path)?;
        // SAFETY: only asks.
        if !metadata.is_dir() || metadata.uid() != unsafe { libc::geteuid() } {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not ours", path.display())));
        }
        if metadata.mode() & 0o777 != 0o700 {
            fs::set_permissions(&path, fs::Permissions::from_mode(0o700))?;
        }
    }
    Ok(())
}

/// Removes a socket that nobody listens on any more.
pub(crate) fn remove_stale(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_socket() {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    match UnixStream::connect(path) {
        Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path),
        _ => Err(io::ErrorKind::AddrInUse.into()),
    }
}

/// The socket of this host. It disappears together with it.
pub(crate) struct Listener {
    pub(crate) socket: UnixListener,
    path: PathBuf,
}

impl Listener {
    /// Fails when another terminal already has this id.
    pub(crate) fn bind(id: &str) -> io::Result<Self> {
        create_directory()?;
        let path = path(id)?;
        let socket = match UnixListener::bind(&path) {
            Err(error) if error.kind() == io::ErrorKind::AddrInUse => {
                remove_stale(&path)?;
                UnixListener::bind(&path)
            }
            result => result,
        }?;
        let listener = Self { socket, path };
        fs::set_permissions(&listener.path, fs::Permissions::from_mode(0o600))?;
        listener.socket.set_nonblocking(true)?;
        Ok(listener)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}
