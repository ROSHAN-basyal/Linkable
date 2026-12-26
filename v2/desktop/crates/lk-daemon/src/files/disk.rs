//! File operations for received files.
//!
//! Everything below the destination folder goes through open directory handles and never follows a symlink, so
//! neither a file name from the phone nor a link planted in the folder can lead anywhere else. The way to the folder
//! is the user's own (`~/Downloads` or `/home` may well be links), and so are files they chose to send.

use std::ffi::{CStr, CString, OsStr};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

const PARTIALS: &str = ".linkable-partials";
pub(super) const PARTIAL_PREFIX: &str = "lk2-";
pub(super) const PARTIAL_SUFFIX: &str = ".part";
/// The length of each of the three hashes in the name of a partial file, in hex digits.
pub(super) const PARTIAL_HASH: usize = 32;
const MAX_NAME_BYTES: usize = 200;
const MAX_COLLISIONS: u32 = 10_000;
pub(super) const RETAIN_MS: u64 = 7 * 24 * 60 * 60 * 1000;

const DIR_FLAGS: libc::c_int = libc::O_DIRECTORY | libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW;
const FILE_FLAGS: libc::c_int = libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK;

pub(super) struct Destination {
    directory: File,
    partials: File,
}

impl Destination {
    pub(super) fn open(path: &Path, create: bool) -> io::Result<Self> {
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
            return Err(io::Error::from(io::ErrorKind::InvalidInput));
        };
        if create {
            fs::create_dir_all(parent)?;
        }
        let directory = descend(&File::open(parent)?, name, create)?;
        let partials = descend(&directory, OsStr::new(PARTIALS), create)?;
        let meta = partials.metadata()?;
        // Nobody else may be able to swap the files in here.
        if meta.uid() != effective_uid() || meta.mode() & 0o022 != 0 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        Ok(Self { directory, partials })
    }

    /// Where a file that was just published is. `configured` is the usual path of the folder, unless the user has moved
    /// the folder during the transfer: then the file went along.
    pub(super) fn path_of(&self, configured: &Path, name: &str) -> PathBuf {
        let same = |a: &Metadata, b: &Metadata| (a.dev(), a.ino()) == (b.dev(), b.ino());
        let here = self.directory.metadata().and_then(|here| Ok(same(&here, &fs::symlink_metadata(configured)?)));
        let moved = || fs::read_link(fd_path(&self.directory)).ok();
        let folder = if here.unwrap_or(false) { None } else { moved() };
        folder.as_deref().unwrap_or(configured).join(name)
    }

    /// Where unfinished files are, and finished ones move to: both are on one file system.
    pub(super) fn folder(&self) -> &File {
        &self.partials
    }

    pub(super) fn open_partial(&self, name: &str, now: u64) -> io::Result<File> {
        let name = c_name(OsStr::new(name))?;
        let open = || open_at(&self.partials, &name, FILE_FLAGS | libc::O_RDWR | libc::O_CREAT, 0o600);
        let file = open()?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != effective_uid() || meta.nlink() != 1 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        if expired(&meta, now) {
            unlink(&self.partials, &name)?;
            return open_at(&self.partials, &name, FILE_FLAGS | libc::O_RDWR | libc::O_CREAT | libc::O_EXCL, 0o600);
        }
        Ok(file)
    }

    pub(super) fn remove_partial(&self, name: &str) -> io::Result<()> {
        ignore_missing(unlink(&self.partials, &c_name(OsStr::new(name))?))
    }

    pub(super) fn oldest_first(&self, prefix: &str) -> io::Result<Vec<String>> {
        let folder = fd_path(&self.partials);
        let mut found: Vec<_> = self
            .partial_names()?
            .filter(|name| name.starts_with(prefix))
            .filter_map(|name| Some((fs::symlink_metadata(folder.join(&name)).ok()?.modified().ok()?, name)))
            .collect();
        found.sort_unstable();
        Ok(found.into_iter().map(|(_, name)| name).collect())
    }

    pub(super) fn remove_matching(&self, prefix: &str) -> io::Result<()> {
        for name in self.partial_names()? {
            if name.starts_with(prefix) {
                self.remove_partial(&name)?;
            }
        }
        Ok(())
    }

    pub(super) fn is_expired(&self, name: &str, now: u64) -> io::Result<bool> {
        match fs::symlink_metadata(fd_path(&self.partials).join(name)) {
            Ok(meta) => Ok(meta.is_file() && expired(&meta, now)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(super) fn expired_names(&self, now: u64) -> io::Result<Vec<String>> {
        let mut expired = Vec::new();
        for name in self.partial_names()? {
            if self.is_expired(&name, now)? {
                expired.push(name);
            }
        }
        Ok(expired)
    }

    fn partial_names(&self) -> io::Result<impl Iterator<Item = String>> {
        let entries = fs::read_dir(fd_path(&self.partials))?;
        Ok(entries.filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            let mut hashes = name.strip_prefix(PARTIAL_PREFIX)?.strip_suffix(PARTIAL_SUFFIX)?.split('-');
            let is_hash = |part: &str| part.len() == PARTIAL_HASH && part.bytes().all(|b| b.is_ascii_hexdigit());
            let ours = (0..3).all(|_| hashes.next().is_some_and(is_hash)) && hashes.next().is_none();
            ours.then_some(name)
        }))
    }

    /// Move a finished partial file into the folder under a name that is not taken yet.
    pub(super) fn publish(&self, name: &str, final_name: &str, file: &File) -> io::Result<String> {
        let opened = file.metadata()?;
        let entry = fs::symlink_metadata(fd_path(&self.partials).join(name))?;
        if !entry.is_file() || opened.ino() != entry.ino() || opened.dev() != entry.dev() || entry.nlink() != 1 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        let partial = c_name(OsStr::new(name))?;
        for index in 1..=MAX_COLLISIONS {
            let candidate = collision_name(final_name, index);
            let target = c_name(OsStr::new(&candidate))?;
            match self.rename_new(&partial, &target) {
                Ok(()) => return Ok(candidate),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::from(io::ErrorKind::AlreadyExists))
    }

    fn rename_new(&self, partial: &CStr, target: &CStr) -> io::Result<()> {
        let rename = |flags| {
            // SAFETY: both directories and both C strings are alive for the call.
            let result = unsafe {
                libc::renameat2(
                    self.partials.as_raw_fd(),
                    partial.as_ptr(),
                    self.directory.as_raw_fd(),
                    target.as_ptr(),
                    flags,
                )
            };
            if result == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
        };
        match rename(libc::RENAME_NOREPLACE) {
            // Some file systems cannot do this in one step. Claim the name with an empty file of our own first.
            Err(error) if matches!(error.raw_os_error(), Some(libc::EINVAL | libc::ENOSYS)) => {
                open_at(&self.directory, target, FILE_FLAGS | libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, 0o600)?;
                rename(0)
            }
            result => result,
        }
    }

    pub(super) fn sync(&self) {
        // Publication has succeeded. A later directory sync failure cannot undo the rename.
        let _ = self.directory.sync_all();
        let _ = self.partials.sync_all();
    }
}

/// Tell the kernel to start writing now. Otherwise gigabytes pile up in memory, and the final sync takes longer
/// than the phone is willing to wait.
pub(super) fn start_writeback(file: &File, offset: u64, length: u64) {
    let (Ok(offset), Ok(length)) = (i64::try_from(offset), i64::try_from(length)) else { return };
    // SAFETY: the descriptor stays open during the call. A failure only loses the head start.
    unsafe { libc::sync_file_range(file.as_raw_fd(), offset, length, libc::SYNC_FILE_RANGE_WRITE) };
}

/// Open a file the user chose to send. `O_NONBLOCK` keeps a named pipe from hanging the daemon.
pub(super) fn open_source(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(path)
}

fn descend(parent: &File, name: &OsStr, create: bool) -> io::Result<File> {
    let name = c_name(name)?;
    match open_at(parent, &name, DIR_FLAGS, 0) {
        Err(error) if create && error.kind() == io::ErrorKind::NotFound => {
            // SAFETY: the parent directory and the C string are alive for the call.
            let result = unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) };
            if result < 0 {
                let error = io::Error::last_os_error();
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
            }
            open_at(parent, &name, DIR_FLAGS, 0)
        }
        result => result,
    }
}

fn open_at(parent: &File, name: &CStr, flags: libc::c_int, mode: libc::mode_t) -> io::Result<File> {
    // SAFETY: the parent and C string remain alive, and the new fd is owned by this call.
    let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags, mode) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: successful openat returns a new descriptor owned solely by this call.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn effective_uid() -> u32 {
    // SAFETY: geteuid has no preconditions.
    unsafe { libc::geteuid() }
}

fn unlink(parent: &File, name: &CStr) -> io::Result<()> {
    // SAFETY: both arguments refer to live objects through the syscall.
    let result = unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) };
    if result < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

fn c_name(name: &OsStr) -> io::Result<CString> {
    CString::new(name.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))
}

fn fd_path(file: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()))
}

/// Also when it is from the future: then the clock was wrong when it was written, and it would stay for ever.
fn expired(metadata: &Metadata, now: u64) -> bool {
    let modification = metadata.modified().and_then(|time| time.duration_since(UNIX_EPOCH).map_err(io::Error::other));
    modification.is_ok_and(|time| u128::from(now).abs_diff(time.as_millis()) >= u128::from(RETAIN_MS))
}

fn ignore_missing(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

fn collision_name(name: &str, index: u32) -> String {
    if index == 1 {
        return name.into();
    }
    let suffix = format!(" ({index})");
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && name.len() - dot <= 20 => name.split_at(dot),
        _ => (name, ""),
    };
    let mut end = stem.len().min(MAX_NAME_BYTES - suffix.len() - extension.len());
    while !stem.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}{extension}", &stem[..end])
}
