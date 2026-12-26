//! Where things live on the PC.

use std::env;
use std::io;
use std::path::PathBuf;

fn home() -> io::Result<PathBuf> {
    env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| io::Error::other("HOME is not set"))
}

fn xdg(var: &str, fallback: &str) -> io::Result<PathBuf> {
    match env::var_os(var).map(PathBuf::from).filter(|p| p.is_absolute()) {
        Some(path) => Ok(path),
        None => Ok(home()?.join(fallback)),
    }
}

/// Sockets. There is no fallback to `/tmp`: that directory is shared with other users.
pub fn runtime_dir() -> io::Result<PathBuf> {
    env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("linkable"))
        .ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))
}

pub fn daemon_socket() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("daemon.sock"))
}

pub fn terms_dir() -> io::Result<PathBuf> {
    Ok(runtime_dir()?.join("terms"))
}

/// Key, certificate and paired phones. "linkable2" keeps it apart from version 1.
pub fn config_dir() -> io::Result<PathBuf> {
    Ok(xdg("XDG_CONFIG_HOME", ".config")?.join("linkable2"))
}

pub fn cache_dir() -> io::Result<PathBuf> {
    Ok(xdg("XDG_CACHE_HOME", ".cache")?.join("linkable2"))
}

/// Terminal ids become file names, so only this shape is accepted.
pub fn is_term_id(id: &str) -> bool {
    (4..=16).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}
