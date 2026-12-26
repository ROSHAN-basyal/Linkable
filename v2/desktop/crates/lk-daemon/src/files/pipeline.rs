//! The disk side of a transfer. It runs on a blocking thread and is joined to the network side by a short queue of
//! large buffers, so reading, hashing and the network overlap.

use std::fs::{File, Metadata};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Result, bail};
use lk_proto::MAX_PAYLOAD;
use lk_proto::ipc::TransferState;
use lk_proto::msg::{BadFile, Control, FileMsg};
use ring::digest::{Context, SHA256};
use tokio::sync::{mpsc, oneshot, watch};

use super::space::Claim;
use super::{DISK_ERROR, Lease, NO_SPACE_ERROR, Push, Receipt, bad_file, disk, hex, safe_name};

const HEADER_SIZE: usize = 5;
const CHUNK: usize = MAX_PAYLOAD;
pub(super) const QUEUE_DEPTH: usize = 2;
const WRITEBACK_STEP: u64 = 16 * 1024 * 1024;
pub(super) const MAX_FILE_SIZE: u64 = i64::MAX as u64;

#[derive(Clone)]
pub(super) struct Source {
    path: PathBuf,
    stamp: Stamp,
    pub(super) name: String,
    pub(super) size: u64,
    mime: &'static str,
    mtime: u64,
}

/// Recognises the file again when the phone fetches it, which can be days later.
#[derive(Clone, Eq, PartialEq)]
struct Stamp {
    device: u64,
    inode: u64,
    length: u64,
    mtime: (i64, i64),
}

impl Stamp {
    fn new(meta: &Metadata) -> Self {
        Self { device: meta.dev(), inode: meta.ino(), length: meta.len(), mtime: (meta.mtime(), meta.mtime_nsec()) }
    }
}

impl Source {
    pub(super) fn inspect(path: PathBuf) -> Result<Self> {
        let leaf = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        if !path.is_absolute() {
            bail!("“{leaf}” needs its full path.");
        }
        let metadata = disk::open_source(&path).and_then(|file| file.metadata()).map_err(|error| {
            anyhow::anyhow!(match error.kind() {
                io::ErrorKind::NotFound => format!("“{leaf}” does not exist."),
                io::ErrorKind::PermissionDenied => format!("“{leaf}” may not be read."),
                _ => format!("“{leaf}” could not be opened."),
            })
        })?;
        if metadata.is_dir() {
            bail!("“{leaf}” is a folder. Only files can be sent.");
        }
        if !metadata.is_file() {
            bail!("“{leaf}” is not a normal file.");
        }
        let name = safe_name(&leaf);
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .and_then(|age| u64::try_from(age.as_millis()).ok())
            .unwrap_or_default();
        let mime = media_type(&path);
        Ok(Self { stamp: Stamp::new(&metadata), name, size: metadata.len(), mime, mtime, path })
    }

    pub(super) fn offer(&self, id: String) -> Control {
        Control::FileOffer { id, name: self.name.clone(), size: self.size, mime: self.mime.into(), mtime: self.mtime }
    }

    pub(super) fn info(&self, id: String, offset: u64) -> FileMsg {
        FileMsg::FileInfo {
            id,
            name: self.name.clone(),
            size: self.size,
            mime: self.mime.into(),
            mtime: self.mtime,
            offset,
        }
    }

    /// The very file the user chose, or an error if something else is at its path by now.
    fn open(&self) -> io::Result<File> {
        let file = disk::open_source(&self.path)?;
        self.check(&file)?;
        Ok(file)
    }

    fn check(&self, file: &File) -> io::Result<()> {
        if self.stamp == Stamp::new(&file.metadata()?) { Ok(()) } else { Err(io::Error::other("Source changed")) }
    }
}

pub(super) enum Upload {
    Data(Vec<u8>),
    End(String),
}

pub(super) fn receive(
    lease: Lease,
    push: Push,
    ready: oneshot::Sender<u64>,
    mut commands: mpsc::Receiver<Upload>,
    recycle: mpsc::Sender<Vec<u8>>,
) -> io::Result<FileMsg> {
    let name = push.partial_name(&lease.key);
    let prepared = prepare_receive(&lease, &push, &name);
    let Prepared { destination, mut file, mut claim, total, hash } = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            lease.fail(disk_message(&error));
            return Err(error);
        }
    };
    let mut incoming = Incoming { total, hash, bad: None, message: "" };
    let mut flushed = total;
    lease.progress(total);
    if ready.send(total).is_err() {
        return Err(io::Error::from(io::ErrorKind::Interrupted));
    }
    while let Some(command) = commands.blocking_recv() {
        if *lease.stopped.borrow() {
            break;
        }
        match command {
            Upload::Data(chunk) => {
                incoming.write(&mut file, &chunk, push.size, &mut claim);
                lease.progress(incoming.total);
                let _ = recycle.try_send(chunk);
                if incoming.total - flushed >= WRITEBACK_STEP {
                    disk::start_writeback(&file, flushed, incoming.total - flushed);
                    flushed = incoming.total;
                }
            }
            Upload::End(expected) => {
                return finish_receive(&lease, &destination, &file, &name, &push, incoming, expected);
            }
        }
    }
    Err(io::Error::from(io::ErrorKind::Interrupted))
}

fn disk_message(error: &io::Error) -> &'static str {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => NO_SPACE_ERROR,
        _ => DISK_ERROR,
    }
}

struct Prepared {
    destination: disk::Destination,
    file: File,
    claim: Claim,
    total: u64,
    hash: Context,
}

fn prepare_receive(lease: &Lease, push: &Push, name: &str) -> io::Result<Prepared> {
    let files = &lease.files;
    let destination = disk::Destination::open(&files.0.downloads, true)?;
    let mut file = {
        let _partials = files.partials();
        let file = destination.open_partial(name, files.0.clock.now_ms())?;
        // Cancelling removes the partial file. If that came first, this has just made a new one.
        if lease.usable(&mut files.state()).is_none() {
            if files.is_cancelled(&lease.key) {
                destination.remove_partial(name)?;
            }
            return Err(io::Error::from(io::ErrorKind::Interrupted));
        }
        files.limit_partials(&destination, &lease.key.phone, name)?;
        file
    };
    let mut total = file.metadata()?.len();
    if total > push.size.unwrap_or(MAX_FILE_SIZE) {
        file.set_len(0)?;
        total = 0;
    }
    let mut claim = files.0.space.claim(destination.folder())?;
    let remaining = push.remaining(total);
    // The file system needs a little for itself. Better to refuse now than to stop just before the end.
    if let Err(error) = claim.need(remaining.saturating_add(remaining / 256)) {
        if total == 0 {
            let _ = destination.remove_partial(name);
        }
        return Err(error);
    }
    let hash = hash_prefix(&mut file, total, &lease.stopped)?;
    Ok(Prepared { destination, file, claim, total, hash })
}

struct Incoming {
    total: u64,
    hash: Context,
    bad: Option<BadFile>,
    message: &'static str,
}

impl Incoming {
    fn write(&mut self, file: &mut impl Write, chunk: &[u8], size: Option<u64>, claim: &mut Claim) {
        if self.bad.is_some() {
            // The phone reads the answer only after its last byte. Take the rest and drop it.
            return;
        }
        let length = self.total.saturating_add(chunk.len() as u64);
        if length > size.unwrap_or(MAX_FILE_SIZE) {
            self.fail(BadFile::Size, bad_file(BadFile::Size));
        } else if let Err(error) = claim.need(chunk.len() as u64).and_then(|()| file.write_all(chunk)) {
            self.fail(BadFile::Disk, disk_message(&error));
        } else {
            claim.used(chunk.len() as u64);
            self.total = length;
            self.hash.update(chunk);
        }
    }

    fn fail(&mut self, reason: BadFile, message: &'static str) {
        self.bad = Some(reason);
        self.message = message;
    }
}

fn finish_receive(
    lease: &Lease,
    destination: &disk::Destination,
    file: &File,
    name: &str,
    push: &Push,
    mut incoming: Incoming,
    expected: String,
) -> io::Result<FileMsg> {
    let sha256 = hex(incoming.hash.clone().finish().as_ref());
    let total = incoming.total;
    if incoming.bad.is_none() {
        if push.size.is_some_and(|size| size != total) {
            incoming.fail(BadFile::Size, bad_file(BadFile::Size));
        } else if !expected.eq_ignore_ascii_case(&sha256) {
            incoming.fail(BadFile::Hash, bad_file(BadFile::Hash));
        } else if let Err(error) = store(file, push.mtime) {
            incoming.fail(BadFile::Disk, disk_message(&error));
        }
    }
    if let Some(reason) = incoming.bad {
        // What is on the disk is not a prefix of the file that can be trusted, so it cannot be resumed.
        let removed = destination.remove_partial(name);
        lease.bad(reason, incoming.message);
        return Ok(FileMsg::FileBad { reason: if removed.is_err() { BadFile::Disk } else { reason } });
    }
    match lease.publish(destination, file, name, push, Receipt { name: String::new(), sha256, size: total }) {
        Some(Ok(path)) => {
            destination.sync();
            let published = path.file_name().map(|name| name.to_string_lossy().into_owned());
            (lease.files.0.received)(&lease.key.phone, path);
            Ok(FileMsg::FileDone { name: published })
        }
        Some(Err(error)) => {
            lease.fail(disk_message(&error));
            Ok(FileMsg::FileBad { reason: BadFile::Disk })
        }
        // Cancelled, or the phone is not allowed to send files any more.
        None => Err(io::Error::from(io::ErrorKind::Interrupted)),
    }
}

impl Lease {
    /// Make the finished file appear, unless the transfer has been stopped or the phone has lost the right to it.
    fn publish(
        &self,
        destination: &disk::Destination,
        file: &File,
        partial: &str,
        push: &Push,
        receipt: Receipt,
    ) -> Option<io::Result<PathBuf>> {
        let publish = || {
            let mut state = self.files.state();
            let entry = self.usable(&mut state)?;
            let name = match destination.publish(partial, &push.name, file) {
                Ok(name) => name,
                Err(error) => return Some(Err(error)),
            };
            let path = destination.path_of(&self.files.0.downloads, &name);
            entry.transfer.name.clone_from(&name);
            entry.transfer.size = Some(receipt.size);
            entry.transfer.path = Some(path.to_string_lossy().into_owned());
            entry.transfer.opens = crate::opens_safely(&path);
            entry.transfer.error = None;
            entry.transfer.state = TransferState::Done;
            entry.receipt = Some(Receipt { name, ..receipt });
            Some(Ok(path))
        };
        self.grant.run(publish).flatten()
    }
}

/// Give the file the time it has on the phone and make sure it is on the disk before anybody is told so.
fn store(file: &File, mtime: u64) -> io::Result<()> {
    if mtime > 0
        && let Some(time) = UNIX_EPOCH.checked_add(Duration::from_millis(mtime))
        && time <= SystemTime::now()
    {
        file.set_modified(time)?;
    }
    file.sync_all()
}

pub(super) enum Download {
    /// The file is open and hashed up to the offset.
    Ready,
    Data(Vec<u8>),
    End(String),
}

pub(super) fn send(
    source: Source,
    offset: u64,
    stopped: watch::Receiver<bool>,
    events: mpsc::Sender<Download>,
    mut recycle: mpsc::Receiver<Vec<u8>>,
) -> io::Result<()> {
    let mut file = source.open()?;
    let mut hash = hash_prefix(&mut file, offset, &stopped)?;
    send_event(&events, Download::Ready)?;
    let mut remaining = source.size - offset;
    while remaining > 0 && !*stopped.borrow() {
        let mut packet = recycle.try_recv().unwrap_or_default();
        let size = CHUNK.min(usize::try_from(remaining).unwrap_or(CHUNK));
        packet.resize(HEADER_SIZE + size, 0);
        file.read_exact(&mut packet[HEADER_SIZE..])?;
        hash.update(&packet[HEADER_SIZE..]);
        packet[..4].copy_from_slice(&(size as u32 + 1).to_be_bytes());
        packet[4] = lk_proto::kind::DATA;
        send_event(&events, Download::Data(packet))?;
        remaining -= size as u64;
    }
    if *stopped.borrow() {
        return Err(io::Error::from(io::ErrorKind::Interrupted));
    }
    source.check(&file)?;
    send_event(&events, Download::End(hex(hash.finish().as_ref())))
}

fn send_event(events: &mpsc::Sender<Download>, event: Download) -> io::Result<()> {
    events.blocking_send(event).map_err(|_| io::Error::from(io::ErrorKind::Interrupted))
}

fn hash_prefix(file: &mut File, offset: u64, stopped: &watch::Receiver<bool>) -> io::Result<Context> {
    let mut hash = Context::new(&SHA256);
    if offset != 0 {
        file.seek(SeekFrom::Start(0))?;
        let mut buffer = vec![0; CHUNK.min(usize::try_from(offset).unwrap_or(CHUNK))];
        let mut remaining = offset;
        while remaining != 0 {
            if *stopped.borrow() {
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            let count = buffer.len().min(usize::try_from(remaining).unwrap_or(CHUNK));
            file.read_exact(&mut buffer[..count])?;
            hash.update(&buffer[..count]);
            remaining -= count as u64;
        }
    }
    Ok(hash)
}

fn media_type(path: &Path) -> &'static str {
    let extension = path.extension().and_then(|ext| ext.to_str()).unwrap_or_default().to_ascii_lowercase();
    match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "avif" => "image/avif",
        "svg" => "image/svg+xml",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        "wav" => "audio/wav",
        "flac" => "audio/flac",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "gz" => "application/gzip",
        "json" => "application/json",
        "txt" => "text/plain",
        "html" | "htm" => "text/html",
        "csv" => "text/csv",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
#[test]
#[allow(clippy::unwrap_used)]
fn reports_disk_full_without_advancing_progress() {
    struct FullDisk;

    impl Write for FullDisk {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from_raw_os_error(libc::ENOSPC))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let mut upload = Incoming { total: 3, hash: Context::new(&SHA256), bad: None, message: "" };
    let mut claim = std::sync::Arc::new(super::space::Space::new(0)).claim(&File::open("/").unwrap()).unwrap();
    upload.write(&mut FullDisk, b"abc", None, &mut claim);
    assert_eq!((upload.bad, upload.message), (Some(BadFile::Disk), NO_SPACE_ERROR));
    assert_eq!(upload.total, 3);
}
