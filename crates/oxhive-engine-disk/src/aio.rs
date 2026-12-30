// Public: Linux manual pages io_setup(2), io_submit(2), io_getevents(2), io_destroy(2); include/uapi/linux/aio_abi.h (names and numbers of the interface)
//! Reads and writes that the kernel does by itself while nobody waits for them. It is only for files opened without cache: with it, the kernel would do them before returning.
//!
//! `io_uring` could do the same and more, and it is for this that it is not here: it is the part of the kernel with most to attack, and many forbid it. These four calls do what a disk needs.
//!
//! The memory is of this module from the moment in which it is given until the kernel ends, so that nobody can free it or look at it meanwhile.
#![allow(unsafe_code)]
use std::collections::HashMap;
use std::io;
use std::fs::File;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd};
use std::ptr::NonNull;
use std::sync::{Mutex, PoisonError};

/// Memory that begins at a page, for a drive without cache. It is asked of the system by itself, so that it goes back whole when it is not wanted, whatever else there is.
pub struct Buffer {
    memory: NonNull<u8>,
    room: usize,
    len: usize,
}
// SAFETY: it is memory that nobody else knows, as that of a `Vec`.
unsafe impl Send for Buffer {}
impl Buffer {
    pub fn new(len: usize) -> io::Result<Buffer> {
        let room = len.max(1);
        // SAFETY: new memory, without asking where, takes the place of nothing.
        let at = unsafe { libc::mmap(std::ptr::null_mut(), room, libc::PROT_READ | libc::PROT_WRITE, libc::MAP_PRIVATE | libc::MAP_ANONYMOUS, -1, 0) };
        if at == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        let memory = NonNull::new(at.cast()).ok_or(io::ErrorKind::OutOfMemory)?;
        Ok(Buffer { memory, room, len })
    }
    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: there are `room` bytes, that the system gave as zeros, and `len` is never more.
        unsafe { std::slice::from_raw_parts(self.memory.as_ptr(), self.len) }
    }
    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: as above, and nobody else has it.
        unsafe { std::slice::from_raw_parts_mut(self.memory.as_ptr(), self.len) }
    }
    /// How many bytes it can have.
    pub fn room(&self) -> usize {
        self.room
    }
    /// The same memory for another request. Not more than `room`.
    pub fn resize(&mut self, len: usize) {
        self.len = len.min(self.room);
    }
}
impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: it was given to us with this length, and whoever looked at it had it borrowed.
        unsafe { libc::munmap(self.memory.as_ptr().cast(), self.room) };
    }
}
/// `struct iocb`, with the lowest byte first.
#[repr(C)]
#[derive(Default)]
struct Order {
    data: u64,
    key: u32,
    rw_flags: i32,
    what: u16,
    priority: i16,
    file: u32,
    memory: u64,
    len: u64,
    at: i64,
    reserved: u64,
    flags: u32,
    event: u32,
}
/// `struct io_event`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct End {
    data: u64,
    order: u64,
    how: i64,
    how2: i64,
}
const _: () = assert!(size_of::<Order>() == 64 && size_of::<End>() == 32 && cfg!(target_endian = "little"));

const READ: u16 = 0;
const WRITE: u16 = 1;
/// It ends when there is something to read in a file; `memory` says what is looked at.
const POLL: u16 = 5;
/// It is safe before it ends.
const SAFE: i32 = 2;
/// It fails with EAGAIN instead of waiting here.
const NO_WAIT: i32 = 8;

struct Flights<T> {
    all: HashMap<u64, (T, Buffer)>,
    next: u64,
}

/// Requests that the kernel has, and with each one something of whoever asked for it.
pub struct Aio<T> {
    context: libc::c_ulong,
    flights: Mutex<Flights<T>>,
    /// Something to read in it ends the wait of who waits. Its order is number 0.
    bell: File,
}

fn call(result: libc::c_long) -> io::Result<usize> {
    usize::try_from(result).map_err(|_| io::Error::last_os_error())
}

impl<T> Aio<T> {
    /// For so many at once.
    pub fn new(most: u32) -> io::Result<Aio<T>> {
        let mut context: libc::c_ulong = 0;
        // SAFETY: it writes one number where it is told, that is ours.
        call(unsafe { libc::syscall(libc::SYS_io_setup, libc::c_ulong::from(most), &raw mut context) })?;
        // SAFETY: it makes a file, or fails.
        let bell = call(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) }.into());
        // SAFETY: it has just been made and is of nobody else.
        let bell = bell.map(|n| unsafe { File::from_raw_fd(n as i32) });
        let bell = match bell {
            Ok(bell) => bell,
            Err(e) => {
                // SAFETY: it has just been made, and nothing is under way.
                unsafe { libc::syscall(libc::SYS_io_destroy, context) };
                return Err(e);
            }
        };
        let aio = Aio { context, flights: Mutex::new(Flights { all: HashMap::new(), next: 0 }), bell };
        aio.order(&mut Order { what: POLL, file: aio.bell.as_raw_fd() as u32, memory: libc::POLLIN as u64, ..Order::default() })?;
        Ok(aio)
    }
    /// Who waits comes back, now and each time from now on.
    pub fn stop(&self) -> io::Result<()> {
        io::Write::write_all(&mut &self.bell, &1u64.to_ne_bytes())
    }
    fn order(&self, order: &mut Order) -> io::Result<()> {
        let list = [&raw mut *order];
        // SAFETY: the kernel copies the order before it returns. The memory that it names is in `flights`, where nobody touches it until the kernel says that it ended: a `Buffer` does not move
        // what it has when it moves itself. The kernel keeps the file open by itself.
        match call(unsafe { libc::syscall(libc::SYS_io_submit, self.context, 1 as libc::c_long, list.as_ptr()) })? {
            1 => Ok(()),
            _ => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    fn flights(&self) -> std::sync::MutexGuard<'_, Flights<T>> {
        self.flights.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Begins it. It never waits for the drive: if the kernel would have to, it is an error. With any error it has not begun, and what was given comes back.
    pub fn begin(&self, file: BorrowedFd<'_>, write: bool, safe: bool, at: u64, buffer: Buffer, with: T) -> Result<(), (T, Buffer)> {
        let Ok(place) = i64::try_from(at) else { return Err((with, buffer)) };
        let mut order = Order {
            rw_flags: NO_WAIT | if safe { SAFE } else { 0 },
            what: if write { WRITE } else { READ },
            file: file.as_raw_fd() as u32,
            memory: buffer.memory.as_ptr() as u64,
            len: buffer.len as u64,
            at: place,
            ..Order::default()
        };
        // It is noted before: it may end before the call returns.
        let number = {
            let mut f = self.flights();
            f.next += 1;
            let number = f.next;
            f.all.insert(number, (with, buffer));
            number
        };
        order.data = number;
        if self.order(&mut order).is_ok() {
            return Ok(());
        }
        match self.flights().all.remove(&number) {
            Some(back) => Err(back),
            // It cannot be: nobody ends one that has not begun.
            None => Ok(()),
        }
    }

    /// Waits until one ends at least, or `stop`, and puts in `out` those that have: with what it came, its memory, and how many bytes were done or the number of the error.
    /// False once `stop` was called, and there may be more.
    pub fn wait(&self, out: &mut Vec<(T, Buffer, Result<usize, i32>)>) -> bool {
        let mut ends = [End::default(); 64];
        // SAFETY: it writes up to as many as it is told, that is how many there are. Without a time it waits.
        let n = call(unsafe { libc::syscall(libc::SYS_io_getevents, self.context, 1 as libc::c_long, ends.len() as libc::c_long, ends.as_mut_ptr(), std::ptr::null_mut::<libc::timespec>()) });
        let mut goes_on = true;
        let mut f = self.flights();
        for end in &ends[..n.unwrap_or(0).min(ends.len())] {
            goes_on &= end.data != 0;
            if let Some((with, buffer)) = f.all.remove(&end.data) {
                out.push((with, buffer, usize::try_from(end.how).map_err(|_| -end.how as i32)));
            }
        }
        goes_on
    }
    pub fn len(&self) -> usize {
        self.flights().all.len()
    }
}

impl<T> Drop for Aio<T> {
    fn drop(&mut self) {
        // SAFETY: it is ours and nobody else uses it. The call waits for what is under way, so that the memory of `flights` is freed after.
        unsafe { libc::syscall(libc::SYS_io_destroy, self.context) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsFd;

    #[test]
    fn it_reads_what_it_wrote() {
        // Also without the direct way, where the kernel does it at once.
        let path = std::env::temp_dir().join(format!("oxhive-aio-{}", std::process::id()));
        let file = std::fs::File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::io::Write::write_all(&mut &file, &[7; 3 * 4096]).unwrap();
        file.sync_all().unwrap();
        let aio = Aio::new(8).unwrap();
        let mut buffer = Buffer::new(4096).unwrap();
        buffer.as_mut_slice().fill(9);
        let mut out = Vec::new();
        // A kernel may refuse to write without waiting: then it is given back whole.
        let wrote = match aio.begin(file.as_fd(), true, false, 4096, buffer, "one") {
            Ok(()) => {
                assert!(aio.wait(&mut out));
                let (with, _, how) = out.pop().unwrap();
                assert_eq!(with, "one");
                how == Ok(4096)
            }
            Err((with, buffer)) => {
                assert_eq!((with, buffer.as_slice()[0]), ("one", 9));
                false
            }
        };
        let expected = if wrote { 9 } else { 7 };
        if aio.begin(file.as_fd(), false, false, 4096, Buffer::new(8192).unwrap(), "two").is_ok() {
            assert!(aio.wait(&mut out));
            let (_, buffer, how) = out.pop().unwrap();
            if how == Ok(8192) {
                assert_eq!((buffer.as_slice()[4095], buffer.as_slice()[4096]), (expected, 7));
            }
        }
        // One that cannot be.
        let none = std::fs::File::open("/dev/null").unwrap();
        if aio.begin(none.as_fd(), true, false, 0, Buffer::new(512).unwrap(), "three").is_ok() {
            assert!(aio.wait(&mut out));
            assert!(out.pop().unwrap().2.is_err());
        }
        assert_eq!(aio.len(), 0);
        aio.stop().unwrap();
        assert!(!aio.wait(&mut out) && out.is_empty());
    }
}
