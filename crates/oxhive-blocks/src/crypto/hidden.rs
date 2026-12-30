// Own
//! Memory for keys and passwords.

use std::fmt;
use std::ops::{Deref, DerefMut};
use zeroize::Zeroize;

/// Bytes that nobody else should see. Wiped when they are let go, also after an error.
pub struct Hidden {
    room: Room,
    len: usize,
}

impl Hidden {
    /// Zeros.
    pub fn new(len: usize) -> Self {
        Self { room: Room::new(len), len }
    }

    pub fn of(bytes: &[u8]) -> Self {
        let mut h = Self::new(bytes.len());
        h.copy_from_slice(bytes);
        h
    }

    /// Of the random numbers of the system.
    pub fn random(len: usize) -> crate::Result<Self> {
        let mut h = Self::new(len);
        random(&mut h)?;
        Ok(h)
    }
}

pub(super) fn random(into: &mut [u8]) -> crate::Result<()> {
    getrandom::fill(into).map_err(|_| crate::Error::new(crate::error::code::EIO, "Unable to read random bytes"))
}

impl Deref for Hidden {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.room.bytes()[..self.len]
    }
}

impl DerefMut for Hidden {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.room.bytes_mut()[..self.len]
    }
}

impl Drop for Hidden {
    fn drop(&mut self) {
        self.room.bytes_mut().zeroize();
        debug_assert!(self.room.bytes().iter().all(|&b| b == 0));
    }
}

impl fmt::Debug for Hidden {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("***")
    }
}

#[cfg(target_os = "linux")]
mod room {
    /// Pages of its own, so that what is said of them is not said of anything else.
    pub struct Room {
        at: *mut u8,
        len: usize,
    }

    // SAFETY: the pages are only of this value, and are reached through it as any slice.
    unsafe impl Send for Room {}
    // SAFETY: the same.
    unsafe impl Sync for Room {}

    impl Room {
        /// Out of swap and of dumps.
        pub fn new(len: usize) -> Self {
            let new = Self::plain(len);
            // There is a limit to what can be held in memory. Beyond it, it is wiped all the same.
            keep_in_memory(new.at, new.len);
            new
        }
        /// For what is not secret.
        pub fn plain(len: usize) -> Self {
            let len = len.max(1).next_multiple_of(4096);
            // SAFETY: new pages, wherever the system wants, that nobody else knows. Whoever gets none cannot go on, as with any other memory.
            unsafe {
                let at = libc::mmap(std::ptr::null_mut(), len, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0);
                assert!(at != libc::MAP_FAILED, "there is no memory left");
                Self { at: at.cast(), len }
            }
        }
        pub fn bytes(&self) -> &[u8] {
            // SAFETY: `new` made these pages, and they are there until it is dropped.
            unsafe { std::slice::from_raw_parts(self.at, self.len) }
        }
        pub fn bytes_mut(&mut self) -> &mut [u8] {
            // SAFETY: the same, and nobody else has them now.
            unsafe { std::slice::from_raw_parts_mut(self.at, self.len) }
        }
    }

    impl Drop for Room {
        fn drop(&mut self) {
            // SAFETY: they are the pages of `new`, and nobody uses them any more.
            unsafe { libc::munmap(self.at.cast(), self.len) };
        }
    }

    /// The same for memory of a library, which cannot be moved: its pages stay out of swap and of dumps, with whatever else they have.
    pub fn keep_in_memory(at: *const u8, len: usize) {
        let first = at as usize & !4095;
        let len = (at as usize + len).next_multiple_of(4096) - first;
        // SAFETY: neither changes what the pages have, and an error only leaves them as they were.
        unsafe {
            libc::mlock(first as *const _, len);
            libc::madvise(first as *mut _, len, libc::MADV_DONTDUMP);
        }
    }
}

#[cfg(not(target_os = "linux"))]
mod room {
    pub struct Room(Box<[u8]>);

    impl Room {
        pub fn new(len: usize) -> Self {
            Self(vec![0; len].into())
        }
        pub fn plain(len: usize) -> Self {
            Self::new(len)
        }
        pub fn bytes(&self) -> &[u8] {
            &self.0
        }
        pub fn bytes_mut(&mut self) -> &mut [u8] {
            &mut self.0
        }
    }

    pub fn keep_in_memory(_at: *const u8, _len: usize) {}
}

pub(super) use room::{Room, keep_in_memory};
