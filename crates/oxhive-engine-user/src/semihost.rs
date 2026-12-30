// Public: "Semihosting for AArch32 and AArch64" of the ABI of Arm (github.com/ARM-software/abi-aa)
//! What a program asks of whoever looks after it, by an instruction that stops: files, the console and the clock. **It gives nothing that a program of Linux does not have already by its calls**: it runs with the rights of this user.
#![allow(unsafe_code)]
use crate::arch::Arch;
use crate::process::Process;
use crate::sys;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::Instant;

pub enum Did {
    Answer(u64),
    End(i32),
}

static ERROR: AtomicI32 = AtomicI32::new(0);
/// What says that some extensions are there: that a program may end with any number, and that its output and its errors go apart.
const FEATURES: &[u8] = b"SHFB\x03";
/// The file with that, that is no file: a number that the kernel never gives.
const FEATURES_FILE: i32 = 0x7fff_0000;
static AT: AtomicI32 = AtomicI32::new(0);

fn said(r: i64) -> i64 {
    if r < 0 {
        // SAFETY: the number of the last fault of this thread.
        ERROR.store(unsafe { *libc::__errno_location() }, Ordering::Relaxed);
    }
    r
}

/// Reads or writes all that it can; what was left.
fn all(file: i32, at: u64, len: u64, reads: bool) -> u64 {
    let mut b = vec![0u8; 64 << 10];
    let mut left = len;
    while left != 0 {
        let here = at + (len - left);
        let n = left.min(b.len() as u64) as usize;
        // SAFETY: `n` bytes that are ours.
        let r = unsafe {
            if reads {
                let r = said(libc::read(file, b.as_mut_ptr().cast(), n) as i64);
                if r > 0 && !sys::write_bytes(here, &b[..r as usize]) { -1 } else { r }
            } else {
                let n = sys::read_bytes(here, &mut b[..n]);
                said(libc::write(file, b.as_ptr().cast(), n) as i64)
            }
        };
        if r <= 0 {
            break;
        }
        left -= r as u64;
        // A terminal gives a line, and that is what was asked for.
        if reads && (r as usize) < n {
            break;
        }
    }
    left
}

/// `wide`: whether the words of the guest have 64 bits.
pub fn asked<A: Arch>(p: &'static Process<A>, op: u32, at: u64, wide: bool) -> Did {
    let word = |i: u64| if wide { sys::read::<u64>(at + 8 * i) } else { sys::read::<u32>(at + 4 * i).map(u64::from) }.unwrap_or(0);
    let put = |at: u64, i: u64, v: u64| if wide { sys::write(at + 8 * i, v) } else { sys::write(at + 4 * i, v as u32) };
    let no = u64::MAX;
    let path = |i: u64| {
        let mut b = vec![0; word(i + 1).min(4096) as usize];
        let n = sys::read_bytes(word(i), &mut b);
        b.truncate(n);
        std::ffi::CString::new(b).ok()
    };
    let file = word(0) as i32;
    // SAFETY: each one gets numbers, or texts and structures of ours that are there while it runs.
    Did::Answer(unsafe {
        match op {
            // open: the modes of `fopen`, in their order.
            0x01 => {
                let (at, mode, len) = (word(0), word(1) as usize, word(2).min(4096) as usize);
                let mut b = vec![0; len];
                let n = sys::read_bytes(at, &mut b);
                b.truncate(n);
                match &b[..] {
                    b":semihosting-features" => {
                        AT.store(0, Ordering::Relaxed);
                        FEATURES_FILE as u64
                    }
                    // The console, that is read or written by how it is opened.
                    b":tt" => [0, 1, 2][(mode / 4).min(2)],
                    _ => {
                        use libc::{O_APPEND, O_CREAT, O_RDONLY, O_RDWR, O_TRUNC, O_WRONLY};
                        let how = [O_RDONLY, O_RDWR, O_WRONLY | O_CREAT | O_TRUNC, O_RDWR | O_CREAT | O_TRUNC, O_WRONLY | O_CREAT | O_APPEND, O_RDWR | O_CREAT | O_APPEND];
                        match (std::ffi::CString::new(b), how.get(mode / 2)) {
                            (Ok(name), Some(how)) => said(libc::open(name.as_ptr(), *how | libc::O_CLOEXEC, 0o644) as i64) as u64,
                            _ => no,
                        }
                    }
                }
            }
            0x02 if file == FEATURES_FILE => 0,
            0x02 => said(libc::close(file) as i64) as u64,
            0x03 => {
                all(2, at, 1, false);
                0
            }
            0x04 => {
                let t = sys::text(at).unwrap_or_default();
                libc::write(2, t.as_ptr().cast(), t.len());
                0
            }
            0x05 => all(file, word(1), word(2), false),
            0x06 if file == FEATURES_FILE => {
                let from = AT.load(Ordering::Relaxed) as usize;
                let n = (FEATURES.len() - from).min(word(2) as usize);
                sys::write_bytes(word(1), &FEATURES[from..from + n]);
                AT.store((from + n) as i32, Ordering::Relaxed);
                word(2) - n as u64
            }
            0x06 => all(file, word(1), word(2), true),
            0x07 => {
                let mut b = [0u8];
                if libc::read(0, b.as_mut_ptr().cast(), 1) == 1 { b[0] as u64 } else { no }
            }
            0x08 => ((file as i64) < 0) as u64,
            0x09 => (libc::isatty(file) == 1) as u64,
            0x0a if file == FEATURES_FILE => {
                AT.store(word(1).min(FEATURES.len() as u64) as i32, Ordering::Relaxed);
                0
            }
            0x0a => if said(libc::lseek(file, word(1) as i64, libc::SEEK_SET)) < 0 { no } else { 0 },
            0x0c if file == FEATURES_FILE => FEATURES.len() as u64,
            0x0c => {
                let mut s: libc::stat = std::mem::zeroed();
                if said(libc::fstat(file, &mut s) as i64) < 0 { no } else { s.st_size as u64 }
            }
            0x0d => {
                let name = format!("/tmp/oxhive-{:x}{:02x}\0", libc::getpid(), word(1) & 0xff);
                if name.len() as u64 <= word(2) && sys::write_bytes(word(0), name.as_bytes()) { 0 } else { no }
            }
            0x0e => path(0).map_or(no, |f| said(libc::remove(f.as_ptr()) as i64) as u64),
            0x0f => match (path(0), path(2)) {
                (Some(a), Some(b)) => said(libc::rename(a.as_ptr(), b.as_ptr()) as i64) as u64,
                _ => no,
            },
            // Hundredths of a second that it has run.
            0x10 => (began().elapsed().as_millis() / 10) as u64,
            0x11 => libc::time(std::ptr::null_mut()) as u64,
            0x12 => path(0).map_or(no, |c| said(libc::system(c.as_ptr()) as i64) as u64),
            0x13 => ERROR.load(Ordering::Relaxed) as u64,
            0x15 => {
                let mut t: Vec<u8> = p.args.iter().map(|a| std::os::unix::ffi::OsStrExt::as_bytes(a.as_os_str())).collect::<Vec<_>>().join(&b' ');
                t.push(0);
                if t.len() as u64 <= word(1) && sys::write_bytes(word(0), &t) && put(at, 1, t.len() as u64 - 1) { 0 } else { no }
            }
            0x16 => {
                // The stack grows by itself: no limit is known.
                let (heap, len) = heap(p);
                let good = [heap, heap + len, p.stack.1, 0].iter().enumerate().all(|(i, v)| put(word(0), i as u64, *v));
                if good { 0 } else { no }
            }
            // The end: by itself, or for something else. In 32 bits the first one has no number.
            0x18 | 0x20 => {
                let (why, code) = if op == 0x20 || wide { (word(0), word(1) as i32) } else { (at, 0) };
                return Did::End(if why == 0x2_0026 { code } else { 1 });
            }
            0x30 => {
                let t = began().elapsed().as_nanos() as u64;
                if wide { put(at, 0, t) } else { sys::write(at, t) };
                0
            }
            0x31 => 1_000_000_000,
            _ => no,
        }
    })
}

fn began() -> Instant {
    static BEGAN: OnceLock<Instant> = OnceLock::new();
    *BEGAN.get_or_init(Instant::now)
}

/// Some memory for who has no `brk`: always the same.
fn heap<A: Arch>(p: &Process<A>) -> (u64, u64) {
    static HEAP: OnceLock<u64> = OnceLock::new();
    const LEN: u64 = 64 << 20;
    let at = *HEAP.get_or_init(|| {
        let rw = libc::PROT_READ | libc::PROT_WRITE;
        // SAFETY: a new place.
        let at = unsafe { sys::map(0, LEN, rw, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_NORESERVE, -1, 0) };
        if at < 0 {
            return 0;
        }
        p.maps.lock().put(at as u64, at as u64 + LEN, rw);
        at as u64
    });
    (at, if at == 0 { 0 } else { LEN })
}
