// Public: https://github.com/NetworkBlockDevice/nbd/blob/master/doc/proto.md, and its branch extension-ext-header
//! The numbers of the protocol. Everything in it goes with the most significant byte first.

pub const PORT: u16 = 10809;
/// The most data of a request, and the longest option.
pub const MAX_DATA: u32 = 32 << 20;
/// The longest name, description or name of a context.
pub const MAX_TEXT: usize = 4096;
/// Requests under way in a connection.
pub const MAX_DEPTH: usize = 16;
pub const MAX_EXTENTS: usize = 128 << 10;

pub const GREETING: u64 = u64::from_be_bytes(*b"NBDMAGIC");
/// Before the flags in the new style, and before each option.
pub const OPTION: u64 = u64::from_be_bytes(*b"IHAVEOPT");
pub const OLD_STYLE: u64 = 0x0000_4202_8186_1253;
pub const OPTION_REPLY: u64 = 0x0003_e889_0455_65a9;
pub const REQUEST: u32 = 0x2560_9513;
pub const LONG_REQUEST: u32 = 0x21e4_1c71;
pub const SIMPLE_REPLY: u32 = 0x6744_6698;
pub const PART: u32 = 0x668e_33ef;
pub const LONG_PART: u32 = 0x6e8a_278c;

/// Of the greeting, on both sides.
pub const FIXED: u32 = 1;
pub const NO_ZEROES: u32 = 2;

pub mod opt {
    pub const EXPORT_NAME: u32 = 1;
    pub const ABORT: u32 = 2;
    pub const LIST: u32 = 3;
    pub const STARTTLS: u32 = 5;
    pub const INFO: u32 = 6;
    pub const GO: u32 = 7;
    pub const STRUCTURED: u32 = 8;
    pub const LIST_CONTEXTS: u32 = 9;
    pub const SET_CONTEXTS: u32 = 10;
    pub const EXTENDED: u32 = 11;

    pub fn name(option: u32) -> &'static str {
        match option {
            EXPORT_NAME => "export name",
            ABORT => "abort",
            LIST => "list",
            STARTTLS => "starttls",
            INFO => "info",
            GO => "go",
            STRUCTURED => "structured reply",
            LIST_CONTEXTS => "list meta context",
            SET_CONTEXTS => "set meta context",
            EXTENDED => "extended headers",
            _ => "<unknown>",
        }
    }
}

pub mod rep {
    pub const ACK: u32 = 1;
    pub const SERVER: u32 = 2;
    pub const INFO: u32 = 3;
    pub const CONTEXT: u32 = 4;
    pub const ERROR: u32 = 1 << 31;
    pub const UNSUP: u32 = ERROR | 1;
    pub const POLICY: u32 = ERROR | 2;
    pub const INVALID: u32 = ERROR | 3;
    pub const PLATFORM: u32 = ERROR | 4;
    pub const TLS_REQD: u32 = ERROR | 5;
    pub const UNKNOWN: u32 = ERROR | 6;
    pub const SHUTDOWN: u32 = ERROR | 7;
    pub const BLOCK_SIZE_REQD: u32 = ERROR | 8;
    pub const EXT_HEADER_REQD: u32 = ERROR | 10;
}

pub mod info {
    pub const EXPORT: u16 = 0;
    pub const NAME: u16 = 1;
    pub const DESCRIPTION: u16 = 2;
    pub const BLOCK_SIZE: u16 = 3;
}

/// What an export can do.
pub mod can {
    pub const HAS_FLAGS: u16 = 1;
    pub const READ_ONLY: u16 = 1 << 1;
    pub const FLUSH: u16 = 1 << 2;
    pub const FUA: u16 = 1 << 3;
    pub const TRIM: u16 = 1 << 5;
    pub const ZEROES: u16 = 1 << 6;
    pub const DF: u16 = 1 << 7;
    pub const MULTI: u16 = 1 << 8;
    pub const CACHE: u16 = 1 << 10;
    pub const FAST_ZERO: u16 = 1 << 11;
    pub const STATUS_PAYLOAD: u16 = 1 << 12;
    /// In the order of their bits.
    pub const NAMES: [(u16, &str); 12] = [
        (READ_ONLY, "readonly"),
        (FLUSH, "flush"),
        (FUA, "fua"),
        (1 << 4, "rotational"),
        (TRIM, "trim"),
        (ZEROES, "zeroes"),
        (DF, "df"),
        (MULTI, "multi"),
        (1 << 9, "resize"),
        (CACHE, "cache"),
        (FAST_ZERO, "fast-zero"),
        (STATUS_PAYLOAD, "block-status-payload"),
    ];
}

pub mod cmd {
    pub const READ: u16 = 0;
    pub const WRITE: u16 = 1;
    pub const DISC: u16 = 2;
    pub const FLUSH: u16 = 3;
    pub const TRIM: u16 = 4;
    pub const CACHE: u16 = 5;
    pub const ZEROES: u16 = 6;
    pub const STATUS: u16 = 7;

    pub fn name(kind: u16) -> &'static str {
        match kind {
            READ => "read",
            WRITE => "write",
            DISC => "disconnect",
            FLUSH => "flush",
            TRIM => "trim",
            CACHE => "cache",
            ZEROES => "write zeroes",
            STATUS => "block status",
            _ => "<unknown>",
        }
    }
}

/// Of a request.
pub mod flag {
    pub const FUA: u16 = 1;
    pub const NO_HOLE: u16 = 1 << 1;
    pub const DF: u16 = 1 << 2;
    pub const ONE: u16 = 1 << 3;
    pub const FAST: u16 = 1 << 4;
    pub const PAYLOAD: u16 = 1 << 5;
}

/// Of a structured reply.
pub mod part {
    /// The flag of the last one.
    pub const DONE: u16 = 1;
    pub const NONE: u16 = 0;
    pub const DATA: u16 = 1;
    pub const HOLE: u16 = 2;
    pub const STATUS: u16 = 5;
    pub const LONG_STATUS: u16 = 6;
    pub const ERROR: u16 = 1 << 15 | 1;
    pub const ERROR_AT: u16 = 1 << 15 | 2;
}

/// Of `base:allocation`.
pub const STATE_HOLE: u32 = 1;
pub const STATE_ZERO: u32 = 2;

pub const ALLOCATION: &str = "base:allocation";
pub const DEPTH: &str = "qemu:allocation-depth";
pub const BITMAP: &str = "qemu:dirty-bitmap:";

/// How the requests and the replies of a connection are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Mode {
    Simple,
    Structured,
    Extended,
}

/// The numbers that the protocol lets go in an answer.
pub mod errno {
    pub const EPERM: u32 = 1;
    pub const EIO: u32 = 5;
    pub const ENOMEM: u32 = 12;
    pub const EINVAL: u32 = 22;
    pub const ENOSPC: u32 = 28;
    pub const EOVERFLOW: u32 = 75;
    pub const ENOTSUP: u32 = 95;
    pub const ESHUTDOWN: u32 = 108;

    pub fn to_wire(code: i32) -> u32 {
        const EACCES: i32 = 13;
        const EROFS: i32 = 30;
        const EFBIG: i32 = 27;
        const EDQUOT: i32 = 122;
        match code {
            1 | EACCES | EROFS => EPERM,
            28 | EFBIG | EDQUOT => ENOSPC,
            5 | 12 | 75 | 95 | 108 => code as u32,
            _ => EINVAL,
        }
    }

    /// What a server says, which may be anything.
    pub fn from_wire(code: u32) -> i32 {
        match code {
            EPERM | EIO | ENOMEM | ENOSPC | EOVERFLOW | ENOTSUP | ESHUTDOWN => code as i32,
            _ => EINVAL as i32,
        }
    }
}

/// A request without its data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Request {
    pub flags: u16,
    pub kind: u16,
    pub cookie: u64,
    pub at: u64,
    pub len: u64,
}

impl Request {
    pub const SHORT: usize = 28;
    pub const LONG: usize = 32;

    pub fn size(mode: Mode) -> usize {
        if mode == Mode::Extended { Self::LONG } else { Self::SHORT }
    }

    /// `b` is as long as `size` says. The error is the magic number that was there.
    pub fn read(mode: Mode, b: &[u8]) -> Result<Self, u32> {
        let magic = u32_at(b, 0);
        if magic != Self::magic(mode) {
            return Err(magic);
        }
        let len = if mode == Mode::Extended { u64_at(b, 24) } else { u32_at(b, 24) as u64 };
        Ok(Self { flags: u16_at(b, 4), kind: u16_at(b, 6), cookie: u64_at(b, 8), at: u64_at(b, 16), len })
    }

    pub fn magic(mode: Mode) -> u32 {
        if mode == Mode::Extended { LONG_REQUEST } else { REQUEST }
    }

    /// The bytes, and how many of them are used.
    pub fn write(&self, mode: Mode) -> ([u8; Self::LONG], usize) {
        let mut b = Put::<{ Self::LONG }>::default();
        b.u32(Self::magic(mode)).u16(self.flags).u16(self.kind).u64(self.cookie).u64(self.at);
        if mode == Mode::Extended { b.u64(self.len) } else { b.u32(self.len as u32) };
        (b.bytes, b.len)
    }
}

/// A header made in place.
pub struct Put<const N: usize> {
    pub bytes: [u8; N],
    pub len: usize,
}

impl<const N: usize> Default for Put<N> {
    fn default() -> Self {
        Self { bytes: [0; N], len: 0 }
    }
}

impl<const N: usize> Put<N> {
    pub fn all(&mut self, b: &[u8]) -> &mut Self {
        self.bytes[self.len..self.len + b.len()].copy_from_slice(b);
        self.len += b.len();
        self
    }
    pub fn u16(&mut self, n: u16) -> &mut Self {
        self.all(&n.to_be_bytes())
    }
    pub fn u32(&mut self, n: u32) -> &mut Self {
        self.all(&n.to_be_bytes())
    }
    pub fn u64(&mut self, n: u64) -> &mut Self {
        self.all(&n.to_be_bytes())
    }
    pub fn done(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

/// The three that follow are for places that are known to be in `b`.
pub fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

pub fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(std::array::from_fn(|i| b[at + i]))
}

pub fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(std::array::from_fn(|i| b[at + i]))
}
