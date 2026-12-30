// Public: OpenBSD, sys/dev/pci/if_vmxreg.h 1.10, Copyright (c) 2013 Tsubai Masanari (ISC)
// Spec: docs/engine-specs/vmxnet3.md
//! The rings of the card: descriptors of 16 bytes, whose turn changes each time that the ring begins again.
use super::ready;
use oxhive_engine_base::{Memory, Packet, state};
use oxhive_engine_net::MOST;

state! {
    #[derive(Copy, Default, Eq)]
    pub struct Ring: "vmxnet3 ring", version 1 {
        pub base: u64,
        pub len: u32,
        pub next: u32,
        pub turn: bool,
    }
}

pub fn long(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
pub fn quad(b: &[u8], at: usize) -> u64 {
    u64::from(long(b, at)) | u64::from(long(b, at + 4)) << 32
}

/// Where a piece of what comes may go.
#[derive(Clone, Copy)]
pub struct Buffer {
    pub at: u64,
    pub len: usize,
    /// It is for what is after the first piece.
    pub rest: bool,
}
pub struct Goes {
    /// `None` if the guest gave something that cannot go.
    pub packet: Option<Packet>,
    /// The place of its last descriptor.
    pub last: u32,
}

impl Ring {
    pub fn new(base: u64, len: u32) -> Ring {
        Ring { base, len, next: 0, turn: true }
    }
    pub fn check(&self, most: u32) -> bool {
        self.len <= most && (self.next < self.len || self.next == 0)
    }
    /// Where the next one is, and its turn.
    pub fn place(&self) -> (u64, bool) {
        (self.base.wrapping_add(16 * u64::from(self.next)), self.turn)
    }
    pub fn step(&mut self) {
        self.next += 1;
        if self.next >= self.len {
            self.next = 0;
            self.turn = !self.turn;
        }
    }
    /// The next one, if the bit of its third word says that it is of the card. That word is read before the rest.
    fn load(&self, bit: u32, memory: &Memory) -> Option<(u64, u32, u32)> {
        let (at, turn) = self.place();
        let third = memory.load_u32(at.checked_add(8)?).ok().filter(|_| self.len > 0)?;
        if third >> bit & 1 != u32::from(turn) {
            return None;
        }
        let mut b = [0; 16];
        memory.read(at, &mut b).ok()?;
        Some((quad(&b, 0), third, long(&b, 12)))
    }
    pub fn buffer(&self, memory: &Memory) -> Option<Buffer> {
        let (at, how, _) = self.load(31, memory)?;
        Some(Buffer { at, len: (how & 0x3fff) as usize, rest: how >> 14 & 1 == 1 })
    }
    /// The next packet that goes out, and the ring goes on after it. `None` if it is not whole yet.
    pub fn packet(&mut self, memory: &Memory) -> Option<Goes> {
        let mut ring = *self;
        let (mut bytes, mut good, mut first) = (Vec::new(), true, None);
        // Each one is of the card only once: its turn would be another one the second time.
        loop {
            let (at, how, more) = ring.load(14, memory)?;
            let last = ring.next;
            ring.step();
            let (second, third) = *first.get_or_insert((how, more));
            let len = match how as usize & 0x3fff {
                0 => 0x4000,
                n => n,
            };
            let had = bytes.len();
            good = good && had + len <= MOST;
            if good {
                bytes.resize(had + len, 0);
                good = memory.read(at, &mut bytes[had..]).is_ok();
            }
            if more >> 12 & 1 == 1 {
                *self = ring;
                let packet = if good { ready(bytes, second, third) } else { None };
                return Some(Goes { packet, last });
            }
        }
    }
}
