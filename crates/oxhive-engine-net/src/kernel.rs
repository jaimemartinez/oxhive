// Own
// Public: Linux userspace API, <linux/vhost.h> as described in the manual of the kernel ("vhost"), and Virtual I/O Device (VIRTIO) 1.3, OASIS, "Split Virtqueues"
//! The two queues of a pair of a VirtIO card served by the kernel itself (`/dev/vhost-net`), straight between the memory of the guest and a tap.
//!
//! - The kernel gets only the memory that a guest may write, and each part of a queue has to be whole inside of one piece of it. What a buffer says is looked at by the kernel against that same table.
//! - The memory that it was given lives as long as this, so nothing else can come to be in its place.
//! - When [`Served::stop`] returns the kernel has ended with both queues, and it says how far each one got. The same when this is dropped.
//! - It does not note what it writes: whoever has to know that takes the queues back first.
#![allow(unsafe_code)]
use oxhive_engine_base::{Lent, Memory, Shared};
use rustix::io::Errno;
use rustix::ioctl::{Getter, NoArg, Opcode, Setter, Updater, ioctl, opcode};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};

const OF: u8 = 0xaf;
/// A number and what goes with it: how many places, how far, or a file.
type Pair = [u32; 2];
/// Which queue (with no flags), and where its table, what is given back, what the guest offers and the notes are.
type Places = [u64; 5];
/// The kernel takes no more pieces than these unless whoever administers it says so.
pub const PIECES: usize = 64;
/// How many there are, nothing, and for each one: where the guest has it, how long it is, where it is here, and nothing.
type Table = [u64; 1 + 4 * PIECES];

const GET_FEATURES: Opcode = opcode::read::<u64>(OF, 0x00);
const SET_FEATURES: Opcode = opcode::write::<u64>(OF, 0x00);
const SET_OWNER: Opcode = opcode::none(OF, 0x01);
/// Its number has the length of the two counts, without the pieces.
const SET_TABLE: Opcode = opcode::write::<u64>(OF, 0x03);
const SET_SIZE: Opcode = opcode::write::<Pair>(OF, 0x10);
const SET_PLACES: Opcode = opcode::write::<Places>(OF, 0x11);
const SET_NEXT: Opcode = opcode::write::<Pair>(OF, 0x12);
const GET_NEXT: Opcode = opcode::read_write::<Pair>(OF, 0x12);
const SET_RANG: Opcode = opcode::write::<Pair>(OF, 0x20);
const SET_GAVE: Opcode = opcode::write::<Pair>(OF, 0x21);
const SET_LOOK: Opcode = opcode::write::<Pair>(OF, 0x23);
const SET_TAP: Opcode = opcode::write::<Pair>(OF, 0x30);

/// The kernel puts the header before each packet by itself. This is of the talk with it, and not of the guest.
const HEADER: u64 = 1 << 27;
/// What is of the queues or of their header, and so has to be known by the kernel. The rest is between the guest and the tap.
const TRANSLATED: u64 = 1 << 33;
const ITS_OWN: u64 = 1 << 15 | 1 << 24 | 1 << 28 | 1 << 29 | 1 << 30 | 1 << 32 | TRANSLATED | 1 << 34 | 1 << 35;

/// One that the kernel does not serve yet.
pub struct Kernel {
    file: File,
    can: u64,
}
/// While the kernel has them.
pub struct Served {
    kernel: Option<Kernel>,
    /// What it uses is here at least until this goes.
    _memory: Memory,
}

/// The two files of a queue: the guest rang, and something was given back.
pub struct Files<'a> {
    pub rang: BorrowedFd<'a>,
    pub gave: BorrowedFd<'a>,
}

/// The first one of two numbers of 32 bits, that are here as one of 64. The other one is 0.
fn first(n: u32) -> u64 {
    let [a, b, c, d] = n.to_ne_bytes();
    u64::from_ne_bytes([a, b, c, d, 0, 0, 0, 0])
}
fn no(why: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, why)
}

impl Kernel {
    pub fn open() -> io::Result<Kernel> {
        Kernel::given(OpenOptions::new().read(true).write(true).open("/dev/vhost-net")?)
    }
    /// One that somebody else opened.
    pub fn given(file: File) -> io::Result<Kernel> {
        // SAFETY: it writes one number of 64 bits, that is what it is given.
        let can = unsafe { ioctl(&file, Getter::<GET_FEATURES, u64>::new()) }?;
        // SAFETY: it takes nothing.
        unsafe { ioctl(&file, NoArg::<SET_OWNER>::new()) }?;
        Ok(Kernel { file, can })
    }
    /// Those of a card that it can serve. One whose addresses are of an IOMMU would need to ask for each one, and it is not done here.
    pub fn can(&self, features: u64) -> u64 {
        features & (self.can & !TRANSLATED | !ITS_OWN)
    }

    /// `queues`: the one that hears, and the one that sends. `look`: how many microseconds it looks before it sleeps. With an error nothing is served, and this can be tried again.
    pub fn serve(self, memory: &Memory, features: u64, queues: [&Shared; 2], files: [Files<'_>; 2], tap: BorrowedFd<'_>, look: u32) -> Result<Served, (Kernel, io::Error)> {
        match self.begin(memory, features, queues, files, tap, look) {
            Ok(()) => Ok(Served { kernel: Some(self), _memory: memory.clone() }),
            Err(e) => {
                self.end();
                Err((self, e))
            }
        }
    }
    fn begin(&self, memory: &Memory, features: u64, queues: [&Shared; 2], files: [Files<'_>; 2], tap: BorrowedFd<'_>, look: u32) -> io::Result<()> {
        if self.can(features) != features {
            return Err(no("the kernel does not know how to serve those queues"));
        }
        // SAFETY: it reads one number of 64 bits, that is what it is given.
        unsafe { ioctl(&self.file, Setter::<SET_FEATURES, u64>::new(features & self.can & !HEADER)) }?;
        let mut table: Table = [0; 1 + 4 * PIECES];
        // The memory that the guest cannot write is not of here: the kernel would write it without knowing that.
        for (n, (start, lent, _)) in memory.pieces().filter(|p| !p.2 && !p.1.is_empty()).enumerate() {
            let to = table.get_mut(1 + 4 * n..5 + 4 * n).ok_or_else(|| no("the memory is in more pieces than the kernel takes"))?;
            to[..3].copy_from_slice(&[start, lent.len() as u64, lent.address() as u64]);
            table[0] = first(n as u32 + 1);
        }
        // SAFETY: it reads the two counts and as many pieces as the first one says, which are inside of `table`. Those pieces are of `memory`, that is kept while the kernel has them.
        unsafe { ioctl(&self.file, Setter::<SET_TABLE, Table>::new(table)) }?;
        for ((n, queue), files) in (0u32..).zip(queues).zip(files) {
            self.pair::<SET_SIZE>([n, queue.size.into()])?;
            self.pair::<SET_NEXT>([n, queue.next])?;
            let size = usize::from(queue.size);
            let whole = |at: u64, len: usize| -> io::Result<Lent> { memory.lend(at, len, true).map_err(|_| no("a queue is not in the memory of the guest")) };
            let at = |at: u64, len: usize| whole(at, len).map(|l| l.address() as u64);
            let places = [first(n), at(queue.table, 16 * size)?, at(queue.device, 6 + 8 * size)?, at(queue.driver, 6 + 2 * size)?, 0];
            // SAFETY: it reads a number of 32 bits, another one that is 0, and four of 64, as they are here. What it says is of `memory` too.
            unsafe { ioctl(&self.file, Setter::<SET_PLACES, Places>::new(places)) }?;
            self.pair::<SET_RANG>([n, files.rang.as_raw_fd() as u32])?;
            self.pair::<SET_GAVE>([n, files.gave.as_raw_fd() as u32])?;
            if look > 0 {
                self.pair::<SET_LOOK>([n, look])?;
            }
        }
        // From here on it works.
        (0..2).try_for_each(|n| self.pair::<SET_TAP>([n, tap.as_raw_fd() as u32]))
    }
    /// The kernel waits for what it had under way.
    fn end(&self) {
        for n in 0..2 {
            let _ = self.pair::<SET_TAP>([n, u32::MAX]);
        }
    }
    fn pair<const CODE: Opcode>(&self, what: Pair) -> io::Result<()> {
        // SAFETY: each one that is called with this reads two numbers of 32 bits. The files that they name are kept by the kernel on its own.
        Ok(unsafe { ioctl(&self.file, Setter::<CODE, Pair>::new(what)) }?)
    }
    fn next(&self, queue: u32) -> Result<u32, Errno> {
        let mut what: Pair = [queue, 0];
        // SAFETY: it reads and writes two numbers of 32 bits.
        unsafe { ioctl(&self.file, Updater::<GET_NEXT, Pair>::new(&mut what)) }?;
        Ok(what[1])
    }
}

impl Served {
    /// It ends with both, and says how far each one got.
    pub fn stop(mut self) -> (Option<Kernel>, io::Result<[u32; 2]>) {
        let Some(kernel) = self.kernel.take() else { return (None, Err(no("it was not served"))) };
        kernel.end();
        let next = kernel.next(0).and_then(|a| Ok([a, kernel.next(1)?]));
        (Some(kernel), next.map_err(io::Error::from))
    }
}
impl Drop for Served {
    fn drop(&mut self) {
        if let Some(kernel) = &self.kernel {
            kernel.end();
        }
    }
}
