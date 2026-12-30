// Own
//! What there is of each processor of the guest, where the generated code finds it: **RSP points at it** while it runs, and the functions of ours that it calls use what is below as their stack.
use std::mem::offset_of;

/// How many addresses the table of jumps of a thread has.
pub const JUMPS: usize = 1 << 16;
pub const SPILLS: usize = 32;
/// The words of the state that are for the architecture, for what is not a register that programs see.
pub const MORES: usize = 1 << 10;
/// In a machine: how many pages each table has, and how large each entry is (its logarithm): the page that can be read, the one that can be written, what has to be added, and where it is in the memory of the machine.
pub const PAGES: usize = 1 << 10;
pub const ENTRY_BITS: u8 = 5;
/// In a machine: how many addresses each table of jumps has, each one with where its code is.
pub const WAY: usize = 1 << 12;
/// The bits of `access`, that has the logarithm of the size below and the space from 8 on.
pub const WRITES: u32 = 1 << 4;
pub const AT_ONCE: u32 = 1 << 5;

#[repr(C, align(64))]
pub struct State {
    /// The registers of the guest. While its code runs, those that have a home in the node are there and not here.
    pub regs: [u64; 64],
    pub vecs: [[u64; 2]; 64],
    /// What an access that is not done by the code itself reads or writes.
    pub(crate) bounce: [u64; 2],
    pub(crate) keep_v: [[u64; 2]; 3],
    /// The flags as `lahf; seto al` leave them.
    pub flags: u32,
    pub why: u32,
    /// Which jump it came out by.
    pub link: u32,
    pub n: u32,
    pub pc: u64,
    /// Asked by a function of ours: leave the region when it ends, for `why`.
    pub leave: u32,
    /// A signal came while a function of ours ran.
    pub pending: u32,
    /// MXCSR of the guest, and ours.
    pub round: u32,
    pub round_ours: u32,
    /// The least number of 32 bits, to give flags by comparing.
    pub least: u32,
    /// It goes on by single steps of the node until a whole instruction.
    pub(crate) stepping: u32,
    /// Where the operation that was not valid is, while it is done again: see [`crate::Guest::POSITIVE`].
    pub(crate) turning: u64,
    /// Its thread is between the going in and the coming out of [`crate::Engine::run`].
    pub(crate) inside: core::sync::atomic::AtomicU32,
    pub(crate) unused: [u32; 3],
    /// Its two operands, as they were.
    pub(crate) before: [[u32; 4]; 2],
    pub(crate) ours: u64,
    pub(crate) go: u64,
    pub(crate) keep_ax: u64,
    pub(crate) keep_bx: u64,
    pub(crate) args: [u64; 4],
    /// The registers of the node, but for its stack, while the page of an access is looked for.
    pub(crate) keep: [u64; 16],
    /// In a machine: the table of pages of each space, that of jumps, the function that looks for a page, and who has all that.
    pub(crate) tables: [u64; 8],
    pub(crate) ways: u64,
    /// All the tables of jumps of this thread, for whoever throws code away. They only change with the lock of the engine.
    pub(crate) all_ways: [u64; 32],
    pub(crate) slow: u64,
    pub(crate) core: *mut core::ffi::c_void,
    /// The access that is not done by the code itself.
    pub(crate) address: u64,
    pub(crate) access: u32,
    pub(crate) did: u32,
    /// So that the vectors after it are at a multiple of 16.
    pub(crate) room: u64,
    pub more: [u64; MORES],
    /// What the node said of a fault.
    pub fault: Fault,
    pub(crate) spill: [u64; SPILLS],
    pub(crate) spill_v: [[u64; 2]; SPILLS],
    /// For whoever runs it: the thread of the guest.
    pub owner: *mut core::ffi::c_void,
    /// The addresses, with their sign changed, and where their code is.
    pub tags: [u64; JUMPS],
    pub hosts: [u64; JUMPS],
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Fault {
    pub signal: i32,
    pub code: i32,
    pub address: u64,
    /// Whether it was a write, as the processor says it.
    pub write: bool,
}

pub(crate) const fn of(g: u8) -> i32 {
    if g < 64 { g as i32 * 8 } else { offset_of!(State, vecs) as i32 + (g as i32 - 64) * 16 }
}

macro_rules! places { ($($name:ident $field:ident),*) => { $(pub(crate) const $name: i32 = offset_of!(State, $field) as i32;)* } }
places!(FLAGS flags, WHY why, LINK link, N n, PC pc, LEAVE leave, PENDING pending, ROUND round, ROUND_OURS round_ours, LEAST least, OURS ours, GO go, KEEP_AX keep_ax, KEEP_BX keep_bx, ARGS args, SPILL spill, SPILL_V spill_v, BOUNCE bounce, KEEP_V keep_v, KEEP keep, TABLES tables, WAYS ways, SLOW slow, ADDRESS address, ACCESS access, DID did, MORE more, TAGS tags, HOSTS hosts);

// They are moved with the instructions that ask for it.
const _: () = assert!(of(64) % 16 == 0 && SPILL_V % 16 == 0 && BOUNCE % 16 == 0 && KEEP_V % 16 == 0);

/// The flags, from the register of the processor to the form of the state.
pub fn from_eflags(e: u64) -> u32 {
    ((e & 0xd5 | 2) << 8 | e >> 11 & 1) as u32
}

/// And back, only those six.
pub fn to_eflags(f: u32) -> u64 {
    (f >> 8 & 0xd5 | 2 | (f & 1) << 11) as u64
}

impl State {
    /// Forgets where the code of an address is.
    pub fn forget(&mut self, pc: u64, shift: u8) {
        let i = (pc >> shift) as usize & (JUMPS - 1);
        if self.tags[i] == pc.wrapping_neg() {
            self.tags[i] = !(pc.wrapping_neg());
        }
    }

    pub fn forget_all(&mut self) {
        self.tags.fill(0);
        self.tags[0] = 1;
    }

    pub fn learn(&mut self, pc: u64, shift: u8, host: u64) {
        let i = (pc >> shift) as usize & (JUMPS - 1);
        self.hosts[i] = host;
        self.tags[i] = pc.wrapping_neg();
    }
}
