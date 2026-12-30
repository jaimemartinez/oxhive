// Spec: docs/engine-specs/vhost-user-front.md
// Own
//! The pages that another process writes in the memory of the guest: a bit for each 4 KiB, in a memory that both see.
#![allow(unsafe_code)]
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, ftruncate, memfd_create};
use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU64, Ordering};

pub const PAGE: u64 = 4096;

pub struct Log {
    file: OwnedFd,
    at: NonNull<AtomicU64>,
    words: usize,
}
// SAFETY: it is memory of its own, that is only touched with atomic accesses, and it goes with this.
unsafe impl Send for Log {}
// SAFETY: the same.
unsafe impl Sync for Log {}

impl Log {
    /// For a guest whose memory ends there.
    pub fn new(end: u64) -> io::Result<Log> {
        let words = usize::try_from(end.div_ceil(PAGE).div_ceil(64)).unwrap_or(usize::MAX).max(1);
        let len = words.checked_mul(8).filter(|n| *n < 1 << 40).ok_or(io::ErrorKind::OutOfMemory)?.next_multiple_of(PAGE as usize);
        let file = memfd_create("oxhive-written", MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING)?;
        ftruncate(&file, len as u64)?;
        // The other one could make it shorter, and then to look at it would end this program.
        fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        // SAFETY: a new mapping, wherever the system wants.
        let at = unsafe { mmap(std::ptr::null_mut(), len, ProtFlags::READ | ProtFlags::WRITE, MapFlags::SHARED, &file, 0) }?;
        let at = NonNull::new(at.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Log { file, at, words: len / 8 })
    }
    pub fn len(&self) -> u64 {
        self.words as u64 * 8
    }
    /// Says each page that was written since the last time, and forgets it.
    pub fn take(&self, mut wrote: impl FnMut(u64)) {
        // SAFETY: `words` of them are there while this is, at a multiple of 4096, and everybody touches them with atomic accesses.
        let all = unsafe { std::slice::from_raw_parts(self.at.as_ptr(), self.words) };
        for (n, word) in all.iter().enumerate() {
            if word.load(Ordering::Relaxed) == 0 {
                continue;
            }
            // In that of the protocol the first page is the lowest bit of the first byte.
            let mut bits = u64::from_le(word.swap(0, Ordering::AcqRel));
            while bits != 0 {
                wrote((n as u64 * 64 + u64::from(bits.trailing_zeros())) * PAGE);
                bits &= bits - 1;
            }
        }
    }
}
impl AsFd for Log {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.file.as_fd()
    }
}
impl Drop for Log {
    fn drop(&mut self) {
        // SAFETY: what `new` mapped, and nobody has it any more.
        let _ = unsafe { munmap(self.at.as_ptr().cast(), self.words * 8) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustix::io::pwrite;

    #[test]
    fn pages_are_told_once() {
        let log = Log::new(1 << 30).unwrap();
        assert_eq!(log.len(), 32768);
        // As another process would: page 1, page 8 and the last one.
        pwrite(&log, &[2, 1], 0).unwrap();
        pwrite(&log, &[0x80], 32767).unwrap();
        let taken = || {
            let mut all = Vec::new();
            log.take(|p| all.push(p));
            all
        };
        assert_eq!(taken(), [4096, 8 * 4096, (1 << 30) - 4096]);
        assert!(taken().is_empty());
        assert!(ftruncate(&log, 0).is_err(), "nobody makes it shorter");
    }
}
