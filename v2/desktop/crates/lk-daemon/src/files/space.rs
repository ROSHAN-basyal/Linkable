//! Keeps the disk from getting too full for the PC to work.
//!
//! Every running upload claims the bytes it is still going to write. A claim is good only if the disk keeps its reserve
//! after everything that is claimed has been written, so uploads that run side by side cannot spend the same space. What
//! has been written leaves the claim and is missing from the free space instead. Other programs write too, so the claims
//! are checked again before every write.

use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::MetadataExt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Files take up whole blocks.
const BLOCK: u64 = 4096;
/// Free bytes on the file system of an open folder.
type Measure = Box<dyn Fn(&File) -> io::Result<u64> + Send + Sync>;

pub(super) struct Space {
    reserve: u64,
    measure: Measure,
    /// Claimed bytes by file system. The folder can move to another one while uploads run.
    claimed: Mutex<HashMap<u64, u64>>,
}

pub(super) struct Claim {
    space: Arc<Space>,
    folder: File,
    device: u64,
    bytes: u64,
}

impl Space {
    pub(super) fn new(reserve: u64) -> Self {
        Self::measured_by(reserve, Box::new(free_bytes))
    }

    pub(super) fn measured_by(reserve: u64, measure: Measure) -> Self {
        Self { reserve, measure, claimed: Mutex::default() }
    }

    /// Start with nothing, for a file in this folder.
    pub(super) fn claim(self: &Arc<Self>, folder: &File) -> io::Result<Claim> {
        Ok(Claim { space: self.clone(), folder: folder.try_clone()?, device: folder.metadata()?.dev(), bytes: 0 })
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, u64>> {
        self.claimed.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Claim {
    /// Fail unless `bytes` more can be written. A failed claim keeps what it had, so that the others stay right.
    pub(super) fn need(&mut self, bytes: u64) -> io::Result<()> {
        let bytes = bytes.div_ceil(BLOCK).saturating_mul(BLOCK).max(self.bytes);
        // Measured under the lock: two claims must not both see the space that only one of them can have.
        let mut claimed = self.space.lock();
        let all = claimed.entry(self.device).or_default();
        let wanted = (*all - self.bytes).saturating_add(bytes);
        if (self.space.measure)(&self.folder)? < wanted.saturating_add(self.space.reserve) {
            return Err(io::Error::from(io::ErrorKind::StorageFull));
        }
        *all = wanted;
        self.bytes = bytes;
        Ok(())
    }

    /// So many bytes have been written.
    pub(super) fn used(&mut self, bytes: u64) {
        let bytes = bytes.min(self.bytes);
        self.bytes -= bytes;
        self.give_back(bytes);
    }

    fn give_back(&self, bytes: u64) {
        let mut claimed = self.space.lock();
        if let Some(all) = claimed.get_mut(&self.device) {
            *all -= bytes;
            if *all == 0 {
                claimed.remove(&self.device);
            }
        }
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        self.give_back(self.bytes);
    }
}

fn free_bytes(folder: &File) -> io::Result<u64> {
    // SAFETY: an all-zero statvfs is valid, and the descriptor stays open during the call.
    let mut info: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::fstatvfs(folder.as_raw_fd(), &mut info) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.f_bavail.saturating_mul(info.f_frsize))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    const RESERVE: u64 = 100 * BLOCK;

    /// A disk with so many free blocks above the reserve. `u64::MAX` cannot be measured.
    fn disk(blocks: u64) -> (Arc<Space>, Arc<AtomicU64>, File) {
        let free = Arc::new(AtomicU64::new(RESERVE + blocks * BLOCK));
        let measured = free.clone();
        let measure = move |_: &File| match measured.load(Ordering::Relaxed) {
            u64::MAX => Err(io::Error::from_raw_os_error(libc::EIO)),
            free => Ok(free),
        };
        (Arc::new(Space::measured_by(RESERVE, Box::new(measure))), free, File::open("/").unwrap())
    }

    #[test]
    fn uploads_side_by_side_cannot_spend_the_same_space() {
        let (space, free, folder) = disk(10);
        let mut first = space.claim(&folder).unwrap();
        let mut second = space.claim(&folder).unwrap();
        first.need(6 * BLOCK).unwrap();
        assert_eq!(second.need(5 * BLOCK).unwrap_err().kind(), io::ErrorKind::StorageFull);
        second.need(3 * BLOCK + 1).unwrap();
        // The disk is spoken for, and both can finish.
        for claim in [&mut first, &mut second] {
            for _ in 0..4 {
                claim.need(1).unwrap();
                free.fetch_sub(BLOCK, Ordering::Relaxed);
                claim.used(BLOCK);
            }
        }
        assert!(second.need(1).is_err());
        // The first one stops early. What it had claimed is free for others.
        drop(first);
        second.need(2 * BLOCK).unwrap();
        assert!(second.need(3 * BLOCK).is_err());
        drop(second);
        assert!(space.lock().is_empty());
    }

    #[test]
    fn other_programs_and_errors_count_too() {
        let (space, free, folder) = disk(10);
        let mut claim = space.claim(&folder).unwrap();
        claim.need(8 * BLOCK).unwrap();
        free.fetch_sub(3 * BLOCK, Ordering::Relaxed);
        assert!(claim.need(BLOCK).is_err(), "somebody else has filled the disk");
        free.store(u64::MAX, Ordering::Relaxed);
        assert_eq!(claim.need(BLOCK).unwrap_err().raw_os_error(), Some(libc::EIO), "not knowing is not enough");
        assert!(space.claim(&folder).unwrap().need(u64::MAX).is_err());
        assert!(free_bytes(&folder).unwrap() > 0);
    }
}
