// Public: Intel, "PCI/PCI-X Family of Gigabit Ethernet Controllers Software Developer's Manual" (317453); "82574 GbE Controller Family Datasheet" (317694)
// Spec: docs/engine-specs/e1000.md
// Spec: docs/engine-specs/e1000e.md
//! What the gigabit cards of Intel have in common: their registers, which packets are for them, and what a guest asks for with the descriptors that it sends.
use crate::later::Later;
use oxhive_engine_base::{Buffer, Cutting, Memory, Order, Work, state};
use oxhive_engine_net::cut;
use oxhive_engine_net::heads::{self, word};
use oxhive_engine_net::sum;
use std::sync::Arc;

/// Where each register is. The names are those of the manual.
#[rustfmt::skip]
pub mod regs {
    pub const CTRL: u32 = 0x0000;
    /// The same one again.
    pub const CTRL_DUP: u32 = 0x0004;
    pub const STATUS: u32 = 0x0008;
    pub const EECD: u32 = 0x0010;
    pub const EERD: u32 = 0x0014;
    pub const CTRL_EXT: u32 = 0x0018;
    pub const MDIC: u32 = 0x0020;
    pub const FCAL: u32 = 0x0028;
    pub const FCAH: u32 = 0x002c;
    pub const FCT: u32 = 0x0030;
    pub const VET: u32 = 0x0038;
    pub const ICR: u32 = 0x00c0;
    pub const ITR: u32 = 0x00c4;
    pub const ICS: u32 = 0x00c8;
    pub const IMS: u32 = 0x00d0;
    pub const IMC: u32 = 0x00d8;
    pub const RCTL: u32 = 0x0100;
    pub const FCTTV: u32 = 0x0170;
    pub const TXCW: u32 = 0x0178;
    pub const RXCW: u32 = 0x0180;
    pub const TCTL: u32 = 0x0400;
    pub const TIPG: u32 = 0x0410;
    pub const AIT: u32 = 0x0458;
    pub const LEDCTL: u32 = 0x0e00;
    pub const PBA: u32 = 0x1000;
    pub const FCRTL: u32 = 0x2160;
    pub const FCRTH: u32 = 0x2168;
    pub const RDFH: u32 = 0x2410;
    pub const RDFPC: u32 = 0x2430;
    pub const RDBAL: u32 = 0x2800;
    pub const RDBAH: u32 = 0x2804;
    pub const RDLEN: u32 = 0x2808;
    pub const RDH: u32 = 0x2810;
    pub const RDT: u32 = 0x2818;
    pub const RDTR: u32 = 0x2820;
    pub const RXDCTL: u32 = 0x2828;
    pub const RADV: u32 = 0x282c;
    pub const TDFH: u32 = 0x3410;
    pub const TDFPC: u32 = 0x3430;
    pub const TDBAL: u32 = 0x3800;
    pub const TDBAH: u32 = 0x3804;
    pub const TDLEN: u32 = 0x3808;
    pub const TDH: u32 = 0x3810;
    pub const TDT: u32 = 0x3818;
    pub const TIDV: u32 = 0x3820;
    pub const TXDCTL: u32 = 0x3828;
    pub const TADV: u32 = 0x382c;
    pub const TSPMT: u32 = 0x3830;
    /// The counters, from the first to the last one.
    pub const CRCERRS: u32 = 0x4000;
    pub const MPC: u32 = 0x4010;
    pub const PRC64: u32 = 0x405c;
    pub const GPRC: u32 = 0x4074;
    pub const BPRC: u32 = 0x4078;
    pub const MPRC: u32 = 0x407c;
    pub const GPTC: u32 = 0x4080;
    pub const GORCL: u32 = 0x4088;
    pub const GORCH: u32 = 0x408c;
    pub const GOTCL: u32 = 0x4090;
    pub const GOTCH: u32 = 0x4094;
    pub const RNBC: u32 = 0x40a0;
    pub const RUC: u32 = 0x40a4;
    pub const ROC: u32 = 0x40ac;
    pub const TORL: u32 = 0x40c0;
    pub const TORH: u32 = 0x40c4;
    pub const TOTL: u32 = 0x40c8;
    pub const TOTH: u32 = 0x40cc;
    pub const TPR: u32 = 0x40d0;
    pub const TPT: u32 = 0x40d4;
    pub const PTC64: u32 = 0x40d8;
    pub const MPTC: u32 = 0x40f0;
    pub const BPTC: u32 = 0x40f4;
    pub const TSCTC: u32 = 0x40f8;
    pub const TSCTFC: u32 = 0x40fc;
    pub const RXCSUM: u32 = 0x5000;
    pub const MTA: u32 = 0x5200;
    pub const RA: u32 = 0x5400;
    pub const VFTA: u32 = 0x5600;
    pub const WUC: u32 = 0x5800;
    pub const WUFC: u32 = 0x5808;
    pub const WUS: u32 = 0x5810;
    pub const MANC: u32 = 0x5820;
    pub const IPAV: u32 = 0x5838;
    pub const IP4AT: u32 = 0x5840;
    pub const IP6AT: u32 = 0x5880;
    pub const WUPL: u32 = 0x5900;
    pub const WUPM: u32 = 0x5a00;
    pub const FFLT: u32 = 0x5f00;
    pub const FFMT: u32 = 0x9000;
    pub const FFVT: u32 = 0x9800;
    /// The memory where packets wait.
    pub const PBM: u32 = 0x10000;
}
use regs::*;

/// Bits of the registers that all of them have in the same place.
#[rustfmt::skip]
pub mod bits {
    pub const CTRL_FD: u32 = 1;
    pub const CTRL_SLU: u32 = 1 << 6;
    pub const CTRL_RST: u32 = 1 << 26;
    /// The tags of VLAN go apart.
    pub const CTRL_VME: u32 = 1 << 30;
    pub const CTRL_PHY_RST: u32 = 1 << 31;

    pub const STATUS_FD: u32 = 1;
    pub const STATUS_LU: u32 = 1 << 1;

    pub const TXDW: u32 = 1 << 0;
    pub const TXQE: u32 = 1 << 1;
    pub const LSC: u32 = 1 << 2;
    pub const RXDMT0: u32 = 1 << 4;
    pub const RXO: u32 = 1 << 6;
    pub const RXT0: u32 = 1 << 7;
    pub const MDAC: u32 = 1 << 9;

    pub const RCTL_EN: u32 = 1 << 1;
    pub const RCTL_SBP: u32 = 1 << 2;
    pub const RCTL_UPE: u32 = 1 << 3;
    pub const RCTL_MPE: u32 = 1 << 4;
    pub const RCTL_LPE: u32 = 1 << 5;
    pub const RCTL_LBM: u32 = 3 << 6;
    pub const RCTL_BAM: u32 = 1 << 15;
    pub const RCTL_VFE: u32 = 1 << 18;
    pub const RCTL_BSEX: u32 = 1 << 25;
    pub const RCTL_SECRC: u32 = 1 << 26;

    pub const TCTL_EN: u32 = 1 << 1;
    pub const TCTL_PSP: u32 = 1 << 3;

    pub const MDIC_WRITE: u32 = 1 << 26;
    pub const MDIC_READ: u32 = 2 << 26;
    pub const MDIC_READY: u32 = 1 << 28;
    pub const MDIC_INT: u32 = 1 << 29;
    pub const MDIC_ERROR: u32 = 1 << 30;
}
use bits::*;

/// All the registers take this.
pub const SPACE: u32 = 0x20000;

state! {
    /// They are in pieces so that what each call changes is near: only that is copied.
    pub struct Regs: "registers of intel", version 1 {
        first: Buffer,
        receive: Buffer,
        send: Buffer,
        counts: Buffer,
        tables: Buffer,
        rest: Buffer,
    }
}

const EDGES: [u32; 7] = [0, 0x2800, 0x3000, 0x4000, 0x5000, 0x8000, SPACE];

impl Regs {
    pub fn new() -> Regs {
        let [first, receive, send, counts, tables, rest] = std::array::from_fn(|n| Buffer::new((EDGES[n + 1] - EDGES[n]) as usize));
        Regs { first, receive, send, counts, tables, rest }
    }
    pub fn check(&self) -> bool {
        let all = [&self.first, &self.receive, &self.send, &self.counts, &self.tables, &self.rest];
        all.iter().zip(EDGES.windows(2)).all(|(b, e)| b.as_slice().len() == (e[1] - e[0]) as usize)
    }
    #[inline]
    pub fn get(&self, at: u32) -> u32 {
        let (b, from) = match at {
            ..0x2800 => (&self.first, 0),
            0x2800..0x3000 => (&self.receive, 0x2800),
            0x3000..0x4000 => (&self.send, 0x3000),
            0x4000..0x5000 => (&self.counts, 0x4000),
            0x5000..0x8000 => (&self.tables, 0x5000),
            0x8000..SPACE => (&self.rest, 0x8000),
            _ => return 0,
        };
        b.as_slice()[(at - from) as usize & !3..].first_chunk().map_or(0, |b| u32::from_le_bytes(*b))
    }
    #[inline]
    pub fn set(&mut self, at: u32, value: u32) {
        let (b, from) = match at {
            ..0x2800 => (&mut self.first, 0),
            0x2800..0x3000 => (&mut self.receive, 0x2800),
            0x3000..0x4000 => (&mut self.send, 0x3000),
            0x4000..0x5000 => (&mut self.counts, 0x4000),
            0x5000..0x8000 => (&mut self.tables, 0x5000),
            0x8000..SPACE => (&mut self.rest, 0x8000),
            _ => return,
        };
        if let Some(b) = b.piece((at - from) as usize & !3, 4) {
            b.copy_from_slice(&value.to_le_bytes());
        }
    }
    pub fn turn(&mut self, at: u32, off: u32, on: u32) {
        self.set(at, self.get(at) & !off | on);
    }
    pub fn has(&self, at: u32, bits: u32) -> bool {
        self.get(at) & bits != 0
    }
    /// An address in two registers.
    pub fn wide(&self, low: u32) -> u64 {
        u64::from(self.get(low + 4)) << 32 | u64::from(self.get(low))
    }

    /// A counter stops at its end.
    pub fn count(&mut self, at: u32, more: u32) {
        self.set(at, self.get(at).saturating_add(more));
    }
    /// One of 64 bits.
    pub fn count_wide(&mut self, low: u32, more: u64) {
        let n = self.wide(low).saturating_add(more);
        self.set(low, n as u32);
        self.set(low + 4, (n >> 32) as u32);
    }
    /// Those of `packets` that came or went, all as long as `len` with its CRC. `first` is the one of 64 bytes.
    pub fn count_lengths(&mut self, first: u32, len: usize, packets: u32) {
        let n = match len {
            ..=64 => 0,
            65..=127 => 1,
            128..=255 => 2,
            256..=511 => 3,
            512..=1023 => 4,
            _ => 5,
        };
        self.count(first + 4 * n, packets);
    }
    pub fn count_received(&mut self, p: &[u8], len: usize) {
        self.count_lengths(PRC64, len, 1);
        self.count(TPR, 1);
        self.count(GPRC, 1);
        self.count_wide(TORL, len as u64);
        self.count_wide(GORCL, len as u64);
        match Cast::of(p) {
            Cast::All => self.count(BPRC, 1),
            Cast::Many => self.count(MPRC, 1),
            Cast::One => {}
        }
    }
    /// A packet that goes in `pieces`, with these many bytes in all, CRC included.
    pub fn count_sent(&mut self, p: &[u8], pieces: u32, bytes: u64) {
        if pieces == 0 {
            return;
        }
        self.count_lengths(PTC64, (bytes / u64::from(pieces)) as usize, pieces);
        self.count(TPT, pieces);
        self.count(GPTC, pieces);
        self.count_wide(TOTL, bytes);
        self.count_wide(GOTCL, bytes);
        match Cast::of(p) {
            Cast::All => self.count(BPTC, pieces),
            Cast::Many => self.count(MPTC, pieces),
            Cast::One => {}
        }
    }

    /// How long the buffers are.
    pub fn buffer(&self) -> usize {
        let r = self.get(RCTL);
        match (r & RCTL_BSEX != 0, r >> 16 & 3) {
            (true, 1) => 16384,
            (true, 2) => 8192,
            (true, 3) => 4096,
            (false, 1) => 1024,
            (false, 2) => 512,
            (false, 3) => 256,
            _ => 2048,
        }
    }

    /// Whether a packet has the tag of VLAN that the guest chose.
    pub fn is_tagged(&self, p: &[u8]) -> bool {
        p.len() >= 18 && u32::from(word(p, 12)) == self.get(VET) & 0xffff
    }
    /// Whether it is longer than what the guest wants.
    pub fn is_too_long(&self, p: &[u8]) -> bool {
        let most = if self.has(RCTL, RCTL_LPE) { 16384 } else { 1518 + if self.is_tagged(p) { 4 } else { 0 } };
        p.len() + 4 > most && !self.has(RCTL, RCTL_SBP) || p.len() > 16384
    }
    /// Whether a packet is for this card.
    pub fn is_for_us(&self, p: &[u8]) -> bool {
        let Some(to) = p.first_chunk::<6>() else { return false };
        let r = self.get(RCTL);
        if r & RCTL_VFE != 0 && self.is_tagged(p) {
            let vlan = u32::from(word(p, 14)) & 0xfff;
            if self.get(VFTA + (vlan >> 5) * 4) >> (vlan & 31) & 1 == 0 {
                return false;
            }
        }
        let wanted = match Cast::of(p) {
            Cast::One => r & RCTL_UPE != 0,
            Cast::Many => r & RCTL_MPE != 0,
            Cast::All => r & (RCTL_MPE | RCTL_BAM) != 0,
        };
        wanted || self.has_address(to) || to[0] & 1 == 1 && self.has_group(to)
    }
    fn has_address(&self, to: &[u8; 6]) -> bool {
        let low = u32::from_le_bytes([to[0], to[1], to[2], to[3]]);
        let high = u32::from(to[4]) | u32::from(to[5]) << 8;
        // The two bits above the address say what it is compared with: only the destination is.
        (0..16).any(|n| self.get(RA + 8 * n) == low && self.get(RA + 8 * n + 4) & 0x8003_ffff == 0x8000_0000 | high)
    }
    fn has_group(&self, to: &[u8; 6]) -> bool {
        let shift = [4, 3, 2, 0][self.get(RCTL) as usize >> 12 & 3];
        let n = (u32::from(to[5]) << 8 | u32::from(to[4])) >> shift & 0xfff;
        self.get(MTA + (n >> 5) * 4) >> (n & 31) & 1 == 1
    }
    /// The first of the addresses of the card.
    pub fn set_address(&mut self, mac: &[u8; 6]) {
        self.set(RA, u32::from_le_bytes([mac[0], mac[1], mac[2], mac[3]]));
        self.set(RA + 4, u32::from(mac[4]) | u32::from(mac[5]) << 8 | 1 << 31);
    }
}
impl Default for Regs {
    fn default() -> Self {
        Regs::new()
    }
}

/// For how many a packet is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cast {
    One,
    Many,
    All,
}
impl Cast {
    pub fn of(p: &[u8]) -> Cast {
        match p.first_chunk::<6>() {
            Some([0xff, 0xff, 0xff, 0xff, 0xff, 0xff]) => Cast::All,
            Some([first, ..]) if first & 1 == 1 => Cast::Many,
            _ => Cast::One,
        }
    }
}

/// The most that a packet to be cut has: 64 KiB of IP, with what goes before it.
pub const MOST: usize = 0xffff + 18;
/// What a descriptor takes.
pub const STEP: u64 = 16;

/// Bits of the order of a descriptor, in the last byte of its third word.
pub mod order {
    pub const LAST: u32 = 1 << 24;
    /// In an old one, that it has a sum; in one of data, that it is cut.
    pub const SUM: u32 = 1 << 26;
    pub const CUT: u32 = 1 << 26;
    /// It wants to know when it is done.
    pub const TELL: u32 = 1 << 27;
    /// It is not one of the old ones.
    pub const NEW: u32 = 1 << 29;
    pub const TAG: u32 = 1 << 30;
    /// It can wait.
    pub const LATER: u32 = 1 << 31;
}

state! {
    /// What a descriptor of context says: where the headers are, for all the packets after it.
    #[derive(Copy, Eq, Default)]
    pub struct Context: "context of intel", version 1 {
        ip_start: u8,
        ip_at: u8,
        ip_end: u16,
        start: u8,
        at: u8,
        end: u16,
        /// Of the headers and of each piece.
        head: u8,
        size: u16,
        tcp: bool,
    }
}
impl Context {
    /// And whether it is for packets that are cut.
    fn of(d: &[u8; 16]) -> (Context, bool) {
        let two = |at: usize| u16::from_le_bytes([d[at], d[at + 1]]);
        (Context { ip_start: d[0], ip_at: d[1], ip_end: two(2), start: d[4], at: d[5], end: two(6), head: d[13], size: two(14), tcp: d[11] & 1 != 0 }, d[11] & 4 != 0)
    }
}

state! {
    /// What the queue of those that go out remembers between two packets, and inside of one.
    #[derive(Default)]
    pub struct Sending: "sending of intel", version 1 {
        sums: Context,
        cuts: Context,
        /// Part of a packet whose last descriptor is not there yet.
        half: Option<Half>,
        /// The rest of a packet that cannot be sent, up to its last descriptor.
        skips: bool,
    }
}
state! {
    #[derive(Default)]
    pub struct Half: "half a packet of intel", version 1 {
        bytes: Vec<u8>,
        /// What its first descriptor of data says of all.
        sums: u8,
        cut: bool,
        first: bool,
    }
}

/// What a round through the descriptors found.
#[derive(Default)]
pub struct Found {
    /// Where the next one is, and which ones want to be told.
    pub next: u32,
    pub tell: Vec<u32>,
    /// One of those can be told later.
    pub later: bool,
    /// The packet that is whole now. `None` if there is none, or if it is lost.
    pub packet: Option<Ready>,
}
pub struct Ready {
    pub bytes: Arc<[u8]>,
    pub work: Work,
    pub pieces: u32,
    /// All that goes in the cable, with the CRC of each piece.
    pub total: u64,
}

/// A ring of descriptors.
#[derive(Clone, Copy, Debug)]
pub struct Ring {
    pub base: u64,
    /// How many there are.
    pub len: u32,
    pub head: u32,
    pub tail: u32,
}
impl Ring {
    /// Its registers are together, from the lowest half of its address on.
    pub fn of(regs: &Regs, at: u32) -> Ring {
        Ring { base: regs.wide(at) & !15, len: regs.get(at + 8) / STEP as u32, head: regs.get(at + 16), tail: regs.get(at + 24) }
    }
    pub fn at(&self, n: u32) -> u64 {
        self.base.wrapping_add(u64::from(n) * STEP)
    }
    pub fn after(&self, n: u32) -> u32 {
        if n + 1 >= self.len { 0 } else { n + 1 }
    }
    /// How many the guest gave and are not used. None if what it wrote makes no sense: a head would never get there.
    pub fn left(&self) -> u32 {
        if self.head >= self.len || self.tail >= self.len {
            0
        } else if self.tail >= self.head {
            self.tail - self.head
        } else {
            self.len - self.head + self.tail
        }
    }
    /// The same for the ring of those that come, where a tail after the end gives them all.
    pub fn free(&self) -> u32 {
        if self.head < self.len && self.tail >= self.len { self.len } else { self.left() }
    }
}

impl Sending {
    pub fn check(&self) -> bool {
        self.half.as_ref().is_none_or(|h| h.bytes.len() <= MOST)
    }
    /// Goes on from the head up to the end of the first packet, or up to the tail. It writes nothing. `tag` is the kind of the tags of VLAN, `fill` whether what is short is filled, `all` whether each descriptor is told and not only those that want it.
    pub fn round(&mut self, ring: &Ring, tag: u16, fill: bool, all: bool, memory: &Memory) -> Found {
        let mut out = Found { next: ring.head, ..Found::default() };
        let mut half = self.half.take().unwrap_or_else(|| Half { first: true, ..Half::default() });
        for _ in 0..ring.left() {
            let mut d = [0; 16];
            // One that is nowhere says nothing.
            let _ = memory.read(ring.at(out.next), &mut d);
            let (at, second) = d.split_at(8);
            let at = number(at);
            let low = number(&second[..4]) as u32;
            if all || low & order::TELL != 0 {
                out.tell.push(out.next);
                out.later |= low & order::LATER != 0;
            }
            out.next = ring.after(out.next);
            let is_new = low & order::NEW != 0;
            if is_new && low >> 20 & 15 == 0 {
                let (context, cuts) = Context::of(&d);
                *(if cuts { &mut self.cuts } else { &mut self.sums }) = context;
                continue;
            }
            let len = (low & if is_new { 0xf_ffff } else { 0xffff }) as usize;
            if half.first {
                half.first = false;
                if is_new {
                    (half.sums, half.cut) = (d[13] & 3, low & order::CUT != 0);
                }
            }
            if !self.skips {
                let from = half.bytes.len();
                if from + len > MOST {
                    self.skips = true;
                } else {
                    half.bytes.resize(from + len, 0);
                    // What cannot be read makes the packet worth nothing.
                    self.skips = memory.read(at, &mut half.bytes[from..]).is_err();
                }
                if self.skips {
                    half.bytes = Vec::new();
                }
            }
            if low & order::LAST == 0 {
                continue;
            }
            if !std::mem::take(&mut self.skips) {
                let special = u16::from_le_bytes([d[14], d[15]]);
                // Those of an old one are in itself: where it goes, and from where on.
                let old = (!is_new && low & order::SUM != 0).then(|| (d[13], d[10]));
                let tag = (low & order::TAG != 0).then_some((tag, special));
                out.packet = self.ready(half, old, tag, fill);
            }
            return out;
        }
        if !half.first || self.skips {
            self.half = Some(half);
        }
        out
    }

    /// The work that the guest left in a packet, as those outside know it.
    fn ready(&self, half: Half, old: Option<(u8, u8)>, tag: Option<(u16, u16)>, fill: bool) -> Option<Ready> {
        let Half { bytes: mut p, sums, cut, .. } = half;
        if p.len() < 14 {
            return None;
        }
        let mut work = Work::default();
        // How many there will be, and what goes again in each one.
        let (mut pieces, mut again) = (1, 0);
        if cut {
            let c = &self.cuts;
            let v6 = heads::Heads::of_whole(&p).kind == heads::IPV6;
            let kind = match (c.tcp, v6) {
                (true, false) => Cutting::Tcp4,
                (true, true) => Cutting::Tcp6,
                (false, _) => Cutting::Udp,
            };
            work = cut::prepare(&mut p, kind, c.size)?;
            again = usize::from(work.cut.map_or(0, |c| c.head));
            pieces = ((p.len() - again).div_ceil(c.size.max(1).into()) as u32).max(1);
            if pieces == 1 {
                work.cut = None;
            }
        } else {
            if fill && p.len() < 60 {
                p.resize(60, 0);
            }
            let c = &self.sums;
            if sums & 1 != 0 {
                put(&mut p, c.ip_start.into(), c.ip_at.into(), c.ip_end.into());
            }
            let one = if sums & 2 != 0 { Some((c.start, c.at, c.end)) } else { old.map(|(start, at)| (start, at, 0)) };
            if let Some((start, at, end)) = one {
                match at.checked_sub(start) {
                    // The most usual, and those outside may not even need it.
                    Some(at) if end == 0 && usize::from(start) + usize::from(at) + 2 <= p.len() => work.sum = Some((start.into(), at.into())),
                    _ => put(&mut p, start.into(), at.into(), end.into()),
                }
            }
        }
        if let Some((kind, tag)) = tag {
            let [a, b] = kind.to_be_bytes();
            let [c, d] = tag.to_be_bytes();
            p.splice(12..12, [a, b, c, d]);
            if let Some((from, _)) = &mut work.sum {
                *from += 4;
            }
            if let Some(cut) = &mut work.cut {
                cut.head += 4;
            }
            again += if cut { 4 } else { 0 };
        }
        let total = p.len() as u64 + u64::from(pieces - 1) * again as u64 + u64::from(pieces) * 4;
        Some(Ready { bytes: p.into(), work, pieces, total })
    }
}

/// Puts a sum in its place, of what is from `start` to `end`, which is counted in it; with 0 to the end of the packet. What does not fit is not done.
fn put(p: &mut [u8], start: usize, at: usize, end: usize) {
    let end = if end == 0 || end >= p.len() { p.len() } else { end + 1 };
    if start >= end || at + 2 > p.len() {
        return;
    }
    let sum = sum::end(sum::add(0, &p[start..end]));
    p[at..at + 2].copy_from_slice(&sum.to_be_bytes());
}

/// Says in the descriptors of a round that they are done: the first byte of their fourth word.
pub fn tell(ring: &Ring, found: &[u32], later: &mut Later) {
    for n in found {
        later.byte(ring.at(*n).wrapping_add(12), 1);
    }
}

/// Up to eight bytes, the lowest first.
fn number(b: &[u8]) -> u64 {
    Order::Little.number(b)
}
