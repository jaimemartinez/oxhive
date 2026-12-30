// Spec: docs/engine-specs/s390x-virtio-ccw.md
// Public: z/Architecture Principles of Operation (SA22-7832), chapters 14 to 16
//! The bits of the words of the channels, with the highest one first in the book.

/// Of the second word of the block of a path (PMCW).
pub mod pmcw {
    pub const CLASS: u32 = 0x3800_0000;
    pub const CLASS_AT: u32 = 27;
    pub const ENABLED: u32 = 0x0080_0000;
    pub const LIMIT: u32 = 0x0060_0000;
    pub const MEASURED: u32 = 0x0018_0000;
    /// Of those two, the one of the counters.
    pub const COUNTED: u32 = 0x0010_0000;
    pub const MULTIPATH: u32 = 0x0004_0000;
    pub const VALID: u32 = 0x0001_0000;
    /// Of the seventh word: the counters are of its own (form 1), and the sense comes with the answer.
    pub const OWN_COUNTERS: u32 = 4;
    pub const SENSE: u32 = 1;
}
/// Of the first word of a status (SCSW).
pub mod scsw {
    pub const KEY: u32 = 0xf000_0000;
    pub const SUSPENDS: u32 = 0x0800_0000;
    pub const CONDITION: u32 = 0x0300_0000;
    pub const FORM_1: u32 = 0x0080_0000;
    pub const PREFETCH: u32 = 0x0040_0000;
    pub const INITIAL: u32 = 0x0020_0000;
    pub const LIMITED: u32 = 0x0010_0000;
    pub const QUIET: u32 = 0x0008_0000;
    pub const EXTENDED: u32 = 0x0002_0000;
    pub const START: u32 = 0x4000;
    pub const HALT: u32 = 0x2000;
    pub const CLEAR: u32 = 0x1000;
    pub const FUNCTIONS: u32 = START | HALT | CLEAR;
    pub const RESUMES: u32 = 0x800;
    pub const STARTS: u32 = 0x400;
    pub const HALTS: u32 = 0x200;
    pub const CLEARS: u32 = 0x100;
    pub const ACTIVE: u32 = 0x80;
    pub const DEVICE_ACTIVE: u32 = 0x40;
    pub const SUSPENDED: u32 = 0x20;
    pub const ACTIVITY: u32 = 0xfe0;
    pub const ALERT: u32 = 0x10;
    pub const INTERMEDIATE: u32 = 8;
    pub const PRIMARY: u32 = 4;
    pub const SECONDARY: u32 = 2;
    pub const PENDING: u32 = 1;
    pub const STATUS: u32 = 0x1f;
}
/// Of the second word of an order (ORB). The key and those that go as they are to the status are in the same place there.
pub mod orb {
    pub const SUSPENDS: u32 = 0x0800_0000;
    pub const FORM_1: u32 = 0x0080_0000;
    pub const SAME: u32 = 0xf8f8_0000;
    pub const TRANSPORT: u32 = 0x0004_0000;
    pub const LONG_LIST: u32 = 0x0002_0000;
    pub const SMALL_BLOCKS: u32 = 0x0001_0000;
    pub const PATHS_AT: u32 = 8;
    pub const PIECES: u32 = 0x40;
    /// Those that have to be 0.
    pub const NOTHING: u32 = 0x3e;
}
/// The marks of a word of a program (CCW).
pub mod ccw {
    pub const CHAIN_DATA: u8 = 0x80;
    pub const CHAIN: u8 = 0x40;
    pub const ANY_LENGTH: u8 = 0x20;
    pub const SKIP: u8 = 0x10;
    pub const TELLS: u8 = 8;
    pub const LIST: u8 = 4;
    pub const SUSPEND: u8 = 2;
    pub const PIECES: u8 = 1;
}
/// What the device says, and what the channel does.
pub mod device {
    pub const ATTENTION: u8 = 0x80;
    pub const CHANNEL_END: u8 = 8;
    pub const END: u8 = 4;
    pub const CHECK: u8 = 2;
}
pub mod channel {
    pub const TOLD: u8 = 0x80;
    pub const LENGTH: u8 = 0x40;
    pub const PROGRAM: u8 = 0x20;
}
/// The first byte of sense.
pub mod sense {
    pub const REJECT: u8 = 0x80;
    pub const INTERVENTION: u8 = 0x40;
}

/// Whether an order (its first three words) can be started; if not, the instruction is wrong, and not the program.
pub fn orb_is_good(words: [u32; 3]) -> bool {
    words[1] & orb::NOTHING == 0 && words[2] & 0x8000_0000 == 0
}
/// Whether the words of a block can be put with `MODIFY`.
pub fn pmcw_is_good(words: &[u32; 7]) -> bool {
    const NOTHING: u32 = 0xc700_0000;
    words[1] & NOTHING == 0 && words[1] & pmcw::LIMIT != pmcw::LIMIT && words[6] & 0xffff_fff8 == 0
}
