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
use std::sync::{Mutex, OnceLock, PoisonError};

use oxhive_engine_base::{Lent, Memory};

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
/// `struct iovec`.
#[repr(C)]
pub struct Piece {
    at: u64,
    len: u64,
}
/// Where the bytes of a request are.
pub enum Room {
    Ours(Buffer),
    /// In the memory of the guest, with no copy. It is kept while this lives, also if the machine lets it go. The guest may change it meanwhile, and nobody here looks at what it has.
    Lent {
        pieces: Box<[Piece]>,
        of: Vec<Lent>,
        len: usize,
    },
}
impl Room {
    /// The most pieces that the kernel takes in one request.
    pub const MOST: usize = 1024;
    /// None if there are too many, or the drive cannot use memory that begins or ends where one of them does.
    pub fn lent(of: Vec<Lent>, align: u32) -> Option<Room> {
        let align = u64::from(align.max(1));
        let pieces: Box<[Piece]> = of.iter().map(|l| Piece { at: l.address() as u64, len: l.len() as u64 }).collect();
        let good = !of.is_empty() && of.len() <= Self::MOST && pieces.iter().all(|p| p.at.is_multiple_of(align) && p.len.is_multiple_of(align));
        good.then(|| Room::Lent { len: of.iter().map(Lent::len).sum(), pieces, of })
    }
    pub fn len(&self) -> usize {
        match self {
            Room::Ours(b) => b.len,
            Room::Lent { len, .. } => *len,
        }
    }
    /// The kernel has ended, also if badly, and may have written in it: before the guest is told of anything.
    pub fn written(&self) {
        if let Room::Lent { of, .. } = self {
            Memory::take_back(of);
        }
    }
    /// What is told to the kernel: what to do, where, and how much of it.
    fn said(&self, write: bool) -> (u16, u64, u64) {
        match self {
            Room::Ours(b) => (if write { WRITE } else { READ }, b.memory.as_ptr() as u64, b.len as u64),
            Room::Lent { pieces, .. } => (if write { WRITE_ALL } else { READ_ALL }, pieces.as_ptr() as u64, pieces.len() as u64),
        }
    }
}
const _: () = assert!(size_of::<Piece>() == size_of::<libc::iovec>() && size_of::<usize>() == 8);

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
/// The same with a list of pieces of memory.
const READ_ALL: u16 = 7;
const WRITE_ALL: u16 = 8;
/// It ends when there is something to read in a file; `memory` says what is looked at.
const POLL: u16 = 5;
/// A file is told when it ends.
const TELLS: u32 = 1;
/// It is safe before it ends.
const SAFE: i32 = 2;
/// It fails with EAGAIN instead of waiting here.
const NO_WAIT: i32 = 8;

struct Flights<T> {
    all: HashMap<u64, (T, Room)>,
    /// Those of `all` that the kernel does not have yet.
    ready: Vec<Order>,
    /// How many bytes those have.
    bytes: usize,
    next: u64,
}

/// Requests that the kernel has, and with each one something of whoever asked for it.
pub struct Aio<T> {
    context: libc::c_ulong,
    flights: Mutex<Flights<T>>,
    /// Something to read in it ends the wait of who waits. Its order is number 0.
    bell: File,
    /// Somebody else hears of the ends, by this file.
    ends: OnceLock<File>,
}

fn call(result: libc::c_long) -> io::Result<usize> {
    usize::try_from(result).map_err(|_| io::Error::last_os_error())
}

/// What goes with a request. It is kept until the request ends, and with it its file: so the number of the file is of no other one.
pub trait Holds {
    fn file(&self) -> Option<BorrowedFd<'_>>;
}

impl<T: Holds> Aio<T> {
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
        let aio = Aio { context, flights: Mutex::new(Flights { all: HashMap::new(), ready: Vec::new(), bytes: 0, next: 0 }), bell, ends: OnceLock::new() };
        aio.listen()?;
        Ok(aio)
    }
    /// Its end is the end of the wait: once for each time that this is called.
    fn listen(&self) -> io::Result<()> {
        match self.order(&mut [Order { what: POLL, file: self.bell.as_raw_fd() as u32, memory: libc::POLLIN as u64, ..Order::default() }])? {
            1 => Ok(()),
            _ => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    /// From now on the end of each one is told by this file, and nobody waits. Only once, and with nothing under way.
    pub fn tells(&self) -> io::Result<File> {
        // SAFETY: it makes a file, or fails.
        let n = call(unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) }.into())?;
        // SAFETY: it has just been made and is of nobody else.
        let file = unsafe { File::from_raw_fd(n as i32) };
        let other = file.try_clone()?;
        self.ends.set(file).map_err(|_| io::ErrorKind::AlreadyExists)?;
        Ok(other)
    }
    /// Who waits comes back, now and each time from now on.
    pub fn stop(&self) -> io::Result<()> {
        io::Write::write_all(&mut &self.bell, &1u64.to_ne_bytes())
    }
    /// Gives them to the kernel, and says how many it took, from the first one on. An error is of the first one.
    fn order(&self, orders: &mut [Order]) -> io::Result<usize> {
        let list: Vec<*mut Order> = orders.iter_mut().map(|o| &raw mut *o).collect();
        // SAFETY: the kernel copies the orders before it returns. The memory that they name is in `flights`, where nobody touches it until the kernel says that it ended: neither a `Buffer` nor a
        // list of pieces moves what it has when it moves itself. That of the guest is kept by its `Lent`, and nobody has a reference to it. The kernel keeps the files open by itself.
        call(unsafe { libc::syscall(libc::SYS_io_submit, self.context, list.len() as libc::c_long, list.as_ptr()) })
    }
    fn flights(&self) -> std::sync::MutexGuard<'_, Flights<T>> {
        self.flights.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Notes it for the next `go`. If it cannot be, what was given comes back.
    pub fn add(&self, write: bool, safe: bool, at: u64, room: Room, with: T) -> Result<(), (T, Room)> {
        let (Ok(at), Some(file)) = (i64::try_from(at), with.file().map(|f| f.as_raw_fd() as u32)) else { return Err((with, room)) };
        let ends = self.ends.get().map(|f| f.as_raw_fd() as u32);
        let mut f = self.flights();
        f.next += 1;
        let data = f.next;
        let (what, memory, len) = room.said(write);
        f.ready.push(Order {
            data,
            rw_flags: NO_WAIT | if safe { SAFE } else { 0 },
            what,
            file,
            memory,
            len,
            at,
            flags: if ends.is_some() { TELLS } else { 0 },
            event: ends.unwrap_or(0),
            ..Order::default()
        });
        f.bytes += room.len();
        f.all.insert(data, (with, room));
        Ok(())
    }
    /// Takes out one that has not been given to the kernel yet.
    pub fn take(&self, which: impl Fn(&T) -> bool) -> Option<(T, Room)> {
        let mut f = self.flights();
        let n = f.ready.iter().position(|o| f.all.get(&o.data).is_some_and(|(with, _)| which(with)))?;
        let order = f.ready.remove(n);
        let one = f.all.remove(&order.data);
        f.bytes -= one.as_ref().map_or(0, |(_, room)| room.len());
        one
    }
    /// How many bytes are noted and have not begun.
    pub fn noted(&self) -> usize {
        self.flights().bytes
    }
    /// Begins what was noted, with one call if the kernel takes them: all of it, or the first ones up to so many bytes, and one at least. It never waits for the drive: what would have to wait, or
    /// cannot be, comes back in `refused` without having begun. Several may call at once, and each one begins others. How many bytes it saw to.
    pub fn go(&self, most: usize, refused: &mut Vec<(T, Room)>) -> usize {
        // They are in `flights` since they were noted: one may end before the call returns.
        let (mut orders, bytes) = {
            let mut f = self.flights();
            if f.bytes <= most {
                (std::mem::take(&mut f.ready), std::mem::take(&mut f.bytes))
            } else {
                let (mut n, mut bytes) = (0, 0);
                for order in &f.ready {
                    let more = f.all.get(&order.data).map_or(0, |(_, room)| room.len());
                    if n > 0 && bytes + more > most {
                        break;
                    }
                    (n, bytes) = (n + 1, bytes + more);
                }
                f.bytes -= bytes;
                (f.ready.drain(..n).collect(), bytes)
            }
        };
        let mut from = 0;
        while from < orders.len() {
            match self.order(&mut orders[from..]) {
                Ok(n) if n > 0 => from += n,
                _ => {
                    refused.extend(self.flights().all.remove(&orders[from].data));
                    from += 1;
                }
            }
        }
        bytes
    }

    /// Waits until one ends at least, or `stop`, and puts in `out` those that have: with what it came, its memory, and how many bytes were done or the number of the error.
    /// False once `stop` was called, and there may be more.
    pub fn wait(&self, out: &mut Vec<(T, Room, Result<usize, i32>)>) -> bool {
        self.ended(true, out)
    }
    /// The same without waiting: those that have ended already, if there are.
    pub fn look(&self, out: &mut Vec<(T, Room, Result<usize, i32>)>) {
        if !self.ended(false, out) && self.ends.get().is_none() {
            // That was for who waits. The file still says it, so it comes at once; if the kernel does not take it, it did not take anything else either.
            let _ = self.listen();
        }
    }
    fn ended(&self, wait: bool, out: &mut Vec<(T, Room, Result<usize, i32>)>) -> bool {
        let mut ends = [End::default(); 64];
        let mut none = libc::timespec { tv_sec: 0, tv_nsec: 0 };
        let time = if wait { std::ptr::null_mut() } else { &raw mut none };
        // SAFETY: it writes up to as many as it is told, that is how many there are. Without a time it waits, and the time is ours.
        let n = call(unsafe { libc::syscall(libc::SYS_io_getevents, self.context, libc::c_long::from(wait), ends.len() as libc::c_long, ends.as_mut_ptr(), time) });
        let mut goes_on = true;
        let mut f = self.flights();
        for end in &ends[..n.unwrap_or(0).min(ends.len())] {
            goes_on &= end.data != 0;
            if let Some((with, room)) = f.all.remove(&end.data) {
                out.push((with, room, usize::try_from(end.how).map_err(|_| -end.how as i32)));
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
    use std::sync::Arc;

    struct With(&'static str, Arc<File>);
    impl Holds for With {
        fn file(&self) -> Option<BorrowedFd<'_>> {
            Some(self.1.as_fd())
        }
    }

    #[test]
    fn it_reads_what_it_wrote() {
        // Also without the direct way, where the kernel does it at once.
        let path = std::env::temp_dir().join(format!("oxhive-aio-{}", std::process::id()));
        let file = Arc::new(File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap());
        std::fs::remove_file(&path).unwrap();
        std::io::Write::write_all(&mut &*file, &[7; 3 * 4096]).unwrap();
        file.sync_all().unwrap();
        let bytes = |r: &Room| match r {
            Room::Ours(b) => b.as_slice().to_vec(),
            Room::Lent { .. } => unreachable!(),
        };
        let aio = Aio::new(8).unwrap();
        let (mut out, mut refused) = (Vec::new(), Vec::new());
        let buffer = |len: usize, with: u8| {
            let mut b = Buffer::new(len).unwrap();
            b.as_mut_slice().fill(with);
            Room::Ours(b)
        };
        // A kernel may refuse to write without waiting: then it is given back whole.
        assert!(aio.add(true, false, 4096, buffer(4096, 9), With("one", file.clone())).is_ok());
        assert_eq!(aio.len(), 1);
        aio.go(usize::MAX, &mut refused);
        let wrote = match refused.pop() {
            None => {
                assert!(aio.wait(&mut out));
                let (with, _, how) = out.pop().unwrap();
                assert_eq!(with.0, "one");
                how == Ok(4096)
            }
            Some((with, buffer)) => {
                assert_eq!((with.0, bytes(&buffer)[0]), ("one", 9));
                false
            }
        };
        let expected = if wrote { 9 } else { 7 };

        // Several in one call. One in the middle cannot be and one is taken out before: the others are done.
        let none = Arc::new(File::open("/dev/null").unwrap());
        assert!(aio.add(false, false, 0, buffer(4096, 1), With("two", file.clone())).is_ok());
        assert!(aio.add(true, false, 0, buffer(512, 1), With("bad", none)).is_ok());
        assert!(aio.add(true, false, 8192, buffer(4096, 66), With("taken", file.clone())).is_ok());
        assert!(aio.add(false, false, 4096, buffer(8192, 1), With("three", file.clone())).is_ok());
        assert!(aio.add(false, false, u64::MAX, buffer(1, 1), With("beyond", file.clone())).is_err());
        assert_eq!(aio.noted(), 4096 + 512 + 4096 + 8192);
        assert_eq!(bytes(&aio.take(|w| w.0 == "taken").unwrap().1)[0], 66);
        assert!(aio.take(|w| w.0 == "taken").is_none());
        // By parts: one that is longer goes by itself.
        assert_eq!([4608, 1, 1, 1].map(|most| aio.go(most, &mut refused)), [4608, 8192, 0, 0]);
        assert_eq!(aio.noted(), 0);
        while aio.len() > 0 {
            assert!(aio.wait(&mut out));
        }
        assert_eq!(out.len() + refused.len(), 3);
        assert!(refused.iter().any(|(w, _)| w.0 == "bad") || out.iter().any(|(w, _, how)| w.0 == "bad" && how.is_err()));
        for (with, buffer, how) in &out {
            match (with.0, how) {
                ("two", Ok(n)) => assert_eq!((*n, bytes(buffer)[0]), (4096, 7)),
                ("three", Ok(n)) => assert_eq!((*n, bytes(buffer)[4095], bytes(buffer)[4096]), (8192, expected, 7)),
                _ => {}
            }
        }
        out.clear();
        aio.look(&mut out);
        assert!(out.is_empty(), "there is nothing");
        aio.stop().unwrap();
        // Who only looks does not take it from who waits.
        aio.look(&mut out);
        aio.look(&mut out);
        assert!(!aio.wait(&mut out) && out.is_empty());

        // By a file.
        let told = aio.tells().unwrap();
        assert!(aio.tells().is_err());
        let mut n = [0; 8];
        assert!(io::Read::read(&mut &told, &mut n).is_err(), "nothing yet");
        assert!(aio.add(false, false, 0, buffer(4096, 1), With("last", file.clone())).is_ok());
        aio.go(usize::MAX, &mut refused);
        if refused.is_empty() {
            while io::Read::read(&mut &told, &mut n).is_err() {
                std::thread::yield_now();
            }
            aio.look(&mut out);
            assert_eq!((u64::from_ne_bytes(n), out.pop().unwrap().0.0), (1, "last"));
        }
    }
}
