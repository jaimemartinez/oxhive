// Public: memfd_create(2), mmap(2), pwrite(2)
//! Where the code that is written lives. It is a file without a name, mapped once to be read and executed. **No mapping of it can be written**: what is new goes in with `pwrite`, in a place that was never executed. The words that the
//! jumps go through are data, in pages apart that cannot be executed.
#![allow(unsafe_code)]
use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicU64, Ordering};

pub const CODE: usize = 512 << 20;
const WORDS: usize = 64 << 20;

pub struct CodeMemory {
    file: File,
    base: usize,
}

impl CodeMemory {
    pub fn new() -> io::Result<CodeMemory> {
        // SAFETY: a name that ends in 0, and flags; what it gives is a new descriptor of nobody else.
        let file = unsafe {
            let fd = libc::memfd_create(c"translated".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            // Up, where a program does not notice it: the first ones are those that it counts on.
            let mut most = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::getrlimit(libc::RLIMIT_NOFILE, &mut most);
            let high = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, most.rlim_cur.clamp(16, 1024) as i32 - 8);
            if high >= 0 {
                libc::close(fd);
            }
            File::from_raw_fd(if high >= 0 { high } else { fd })
        };
        file.set_len(CODE as u64)?;
        // SAFETY: a new place chosen by the kernel, and then two halves of it changed for others.
        let base = unsafe {
            let all = libc::mmap(std::ptr::null_mut(), CODE + WORDS, libc::PROT_NONE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0);
            if all == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            let code = libc::mmap(all, CODE, libc::PROT_READ | libc::PROT_EXEC, libc::MAP_SHARED | libc::MAP_FIXED, std::os::fd::AsRawFd::as_raw_fd(&file), 0);
            let words = libc::mmap(all.byte_add(CODE), WORDS, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_FIXED | libc::MAP_NORESERVE, -1, 0);
            if code == libc::MAP_FAILED || words == libc::MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            all as usize
        };
        Ok(CodeMemory { file, base })
    }

    /// In the child of a `fork`: the file is shared with the father, that goes on writing in it. This one takes a copy of what there is, up to `used`, in the same place.
    pub fn part_ways(&self, used: usize) -> io::Result<()> {
        // SAFETY: a new file, whose pages take the place of those of the other with the same bytes. Only this thread is left, and it is not in them.
        unsafe {
            let fd = libc::memfd_create(c"translated".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            let new = File::from_raw_fd(fd);
            new.set_len(CODE as u64)?;
            new.write_all_at(std::slice::from_raw_parts(self.base as *const u8, used), 0)?;
            if libc::mmap(self.base as *mut _, CODE, libc::PROT_READ | libc::PROT_EXEC, libc::MAP_SHARED | libc::MAP_FIXED, fd, 0) == libc::MAP_FAILED || libc::dup3(fd, std::os::fd::AsRawFd::as_raw_fd(&self.file), libc::O_CLOEXEC) < 0 {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(())
    }

    pub fn descriptor(&self) -> i32 {
        std::os::fd::AsRawFd::as_raw_fd(&self.file)
    }

    pub fn base(&self) -> u64 {
        self.base as u64
    }

    pub fn has(&self, address: u64) -> bool {
        (self.base as u64..self.base as u64 + CODE as u64).contains(&address)
    }

    /// All of it, words too: the guest may not have anything there.
    pub fn whole(&self) -> std::ops::Range<u64> {
        self.base as u64..(self.base + CODE + WORDS) as u64
    }

    pub fn write(&self, at: usize, code: &[u8]) -> io::Result<()> {
        assert!(at + code.len() <= CODE);
        self.file.write_all_at(code, at as u64)
    }

    pub fn words(&self) -> usize {
        WORDS / 8
    }

    pub fn word_address(&self, n: usize) -> u64 {
        (self.base + CODE + n * 8) as u64
    }

    pub fn word(&self, n: usize) -> &AtomicU64 {
        assert!(n < WORDS / 8);
        // SAFETY: it is inside of what was mapped in `new`, that stays until the end of the program, and it is only used by way of atomics and of the code.
        unsafe { &*(self.word_address(n) as *const AtomicU64) }
    }

    pub fn set_word(&self, n: usize, to: u64) {
        self.word(n).store(to, Ordering::Release);
    }
}
