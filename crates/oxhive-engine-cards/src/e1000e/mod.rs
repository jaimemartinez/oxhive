// Public: Intel, "82574 GbE Controller Family Datasheet" (317694); Microsoft, "Receive-side scaling"; PCI Express Base Specification
// Spec: docs/engine-specs/e1000e.md
//! Intel's 82574L, the card of a machine with PCI Express: two queues each way, five messages, and the sums of what comes already looked at.
//!
//! What goes in and out is as in `e1000`; what is new are the queues, the longer descriptors of what comes, and who is told of what.
use crate::intel::regs::*;
use crate::intel::{self, Regs, Ring, SPACE, Sending, bits::*};
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::hash::{self, kinds};
use oxhive_engine_net::heads::{self, Carried, Heads, Ip};
use oxhive_engine_net::{cut, sum};
use oxhive_engine_pci::{About, Bar, Cap, Cx, Extended, Function, Messages, Pci, Seat, Wide};
use std::sync::Arc;

mod phy;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<E1000e>>();

state! {
    pub struct E1000eState: "e1000e", version 1 {
        regs: Regs,
        phy: [u16; 224],
        words: [u16; 64],
        /// The register that the window of ports shows.
        port: u32,
        wire: Wire,
        sending: [Sending; 2],
        /// The queue that sends next.
        turn: u8,
        /// The queue where there was no room for the first of those that wait, and its tail then: nobody looks again until it moves.
        short: Option<u32>,
        short_in: u8,
        /// When the two ends will have agreed.
        agrees: Option<Ns>,
        /// Interrupts that come before this wait for it: that of the pin and of the only message, and those of each of the five.
        window: Option<Ns>,
        windows: [Option<Ns>; 5],
        /// The pin is up, or was the message sent.
        high: bool,
        /// The causes of which a message was sent, while they last.
        told: u32,
        later: bool,
        /// Its clock was `time` at `timed`.
        time: u64,
        timed: Ns,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    /// The kind of the tags of VLAN when it is turned on.
    pub tag: u16,
    /// Vendor and device of the card.
    pub subsystem: (u16, u16),
}
impl Default for Setup {
    fn default() -> Self {
        Setup { mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56], tag: heads::TAG, subsystem: (0x8086, 0) }
    }
}

pub struct E1000e {
    setup: Setup,
    s: E1000eState,
    writes: Later,
}

/// Its timers. From the last one on, one for each message.
const AGREES: u16 = 0;
const WINDOW: u16 = 1;
const WINDOWS: u16 = 2;

const TO_AGREE: u64 = 500_000_000;
/// The interrupts are never nearer than this, in units of 256 ns.
const NEAREST: u32 = 500;
/// What its clock takes.
const TICK: u64 = 40;

const REGISTERS: u16 = 0;
const FLASH: u16 = 1;

/// The registers that the older ones have not.
#[rustfmt::skip]
mod own {
    pub const FLA: u32 = 0x001c;
    pub const EIAC: u32 = 0x00dc;
    pub const IAM: u32 = 0x00e0;
    pub const IVAR: u32 = 0x00e4;
    pub const EITR: u32 = 0x00e8;
    pub const PBS: u32 = 0x1008;
    pub const EEMNGCTL: u32 = 0x1010;
    pub const EEWR: u32 = 0x102c;
    pub const PSRCTL: u32 = 0x2170;
    pub const TARC: u32 = 0x3840;
    /// The last of the counters.
    pub const ICRXOC: u32 = 0x4124;
    pub const RFCTL: u32 = 0x5008;
    pub const MRQC: u32 = 0x5818;
    pub const SWSM: u32 = 0x5b50;
    pub const RETA: u32 = 0x5c00;
    pub const RSSRK: u32 = 0x5c80;
    pub const SYSTIML: u32 = 0xb600;
    pub const SYSTIMH: u32 = 0xb604;
    pub const TIMINCA: u32 = 0xb608;
    pub const TIMADJL: u32 = 0xb60c;
    pub const TIMADJH: u32 = 0xb610;
    pub const RXCFGL: u32 = 0xb634;
    pub const RXUDP: u32 = 0xb638;
    /// From the registers of a queue to those of the other one.
    pub const QUEUE: u32 = 0x100;

    pub const CTRL_NO_MASTER: u32 = 1 << 2;
    pub const CTRL_SPEED: u32 = 3 << 8;
    pub const CTRL_FORCES_SPEED: u32 = 1 << 11;
    pub const CTRL_FORCES_DUPLEX: u32 = 1 << 12;
    pub const CTRL_FLOW: u32 = 3 << 27;
    pub const STATUS_PHY_RESET: u32 = 1 << 10;
    pub const STATUS_MASTER: u32 = 1 << 19;
    /// Of `CTRL_EXT`: a message, or looking at the causes, masks what `IAM` says.
    pub const MASKS_AT_MESSAGE: u32 = 1 << 24;
    pub const MASKS_AT_READ: u32 = 1 << 27;
    /// Of `IVAR`: every descriptor that is done interrupts.
    pub const TELL_ALL: u32 = 1 << 31;

    /// Causes: of each queue, and of the others.
    pub const RXQ0: u32 = 1 << 20;
    pub const TXQ0: u32 = 1 << 22;
    pub const OTHER: u32 = 1 << 24;
    pub const ASSERTED: u32 = 1 << 31;

    pub const LONG_DESCRIPTORS: u32 = 1 << 15;
    /// Of `RXCSUM`.
    pub const LOOKS_IP: u32 = 1 << 8;
    pub const LOOKS_CARRIED: u32 = 1 << 9;
    pub const HASH_AND_NOT_SUM: u32 = 1 << 13;
}
use own::*;

/// Those that are seen as [`OTHER`]: the cable, an overrun, the PHY, and three of what this one has not.
const OTHERS: u32 = LSC | RXO | MDAC | 1 << 16 | 1 << 17 | 1 << 18;

/// The place of a register that answers also where the 82540 had it.
fn known(at: u32) -> u32 {
    match at {
        CTRL_DUP => CTRL,
        0x40..=0xbc => at - 0x40 + RA,
        0x108 => RDTR,
        0x110..=0x118 => at - 0x110 + RDBAL,
        0x120 => RDH,
        0x128 => RDT,
        0x160 | 0x168 => at + 0x2000,
        0x200..=0x3fc => at - 0x200 + MTA,
        0x420..=0x428 => at - 0x420 + TDBAL,
        0x430 => TDH,
        0x438 => TDT,
        0x440 => TIDV,
        0x600..=0x7fc => at - 0x600 + VFTA,
        0x8000 | 0x8008 => at - 0x8000 + RDFH,
        0x8010 | 0x8018 => at - 0x8010 + TDFH,
        _ => at,
    }
}

/// The bits that a guest can write in a register that does nothing more. 0 for one that is not there.
fn plain(at: u32) -> u32 {
    match at {
        CTRL_EXT | FLA | FCAL | FCAH | FCT | VET | IAM | IVAR => !0,
        EIAC => 0x1f << 20,
        ITR | EITR..=0xf8 | AIT => 0xffff,
        FCTTV | TXCW | RCTL | TCTL | 0x404 | TIPG | LEDCTL | 0xf00 | 0xf08 | FCRTL | FCRTH => !0,
        PBA | PBS | 0x1024 | 0x1028 | 0x1030..=0x103c => !0,
        RDFH..=RDFPC | TDFH..=TDFPC => 0x1fff,
        RDBAL | RDBAH | RXDCTL | TDBAL | TDBAH | TXDCTL => !0,
        0x2900 | 0x2904 | 0x2928 | 0x3900 | 0x3904 | 0x3928 => !0,
        RDLEN | TDLEN | 0x2908 | 0x3908 => 0xf_ff80,
        RDH | RDT | TDH | TDT | 0x2910 | 0x2918 | 0x3910 | 0x3918 => 0xffff,
        // Their highest bit, that sends what waits, does nothing: nothing waits.
        RDTR | RADV | TIDV | TADV | 0x2c08 => 0xffff,
        0x2c00 => 0xfff,
        0x2c10 | 0x3004 | TARC | 0x3940 => !0,
        RXCSUM | RFCTL | MTA..=0x53fc | RA..=0x547c | VFTA..=0x57fc => !0,
        WUC | WUFC | WUS | MRQC | MANC | 0x5824 | 0x5828 | IPAV | IP4AT..=0x585c | 0x5860..=0x5868 => !0,
        IP6AT..=0x58ac | WUPL | WUPM..=0x5a7c => !0,
        0x5b00..=0x5b2c | 0x5b54..=0x5b64 | RETA..=0x5ca4 | FFLT..=0x5f18 | 0x5f40 => !0,
        FFMT..=0x93fc | FFVT..=0x9bfc => !0,
        0xb614 | 0xb620 | TIMINCA | TIMADJL | RXCFGL | RXUDP | PBM..SPACE => !0,
        _ => 0,
    }
}

impl Setup {
    fn begin(&self, wire: Wire) -> E1000eState {
        let mut regs = Regs::new();
        for (at, v) in [
            (CTRL, 1 << 20 | 1 << 18 | 2 << 8 | CTRL_SLU | CTRL_FD),
            (STATUS, STATUS_MASTER | 2 << 8 | 2 << 6 | STATUS_LU | STATUS_FD),
            (PBA, 0x0014_0014),
            (PBS, 0x28),
            (LEDCTL, 0x0006_8302),
            // What a real one has, as a running QEMU 10.0.16 shows it.
            (EERD, 2),
            (EEWR, 2),
            (TIPG, 0x0060_2008),
            (0x0f00, 8),
            (0x0f10, 0x30d),
            (0x1028, 2),
            (0x1030, 3 << 30),
            (0x1050, 1),
            (RXDCTL, 1 << 16),
            (RXDCTL + QUEUE, 1 << 16),
            (TDFH, 0x600),
            (TDFH + 8, 0x600),
            (TDFH + 0x10, 0x600),
            (TDFH + 0x18, 0x600),
            (MANC, 1 << 28),
            (0x5b00, 0x0680_0200),
            (0x5b30, 1 << 29 | 4),
            (PSRCTL, 0x0004_0402),
            (SWSM, 1),
            (RXCSUM, LOOKS_IP | LOOKS_CARRIED),
            (RXCFGL, 0x88f7),
            (RXUDP, 0x0319),
            (TARC, 0x403),
            (TARC + QUEUE, 0x403),
            (VET, self.tag.into()),
        ] {
            regs.set(at, v);
        }
        regs.set_address(&self.mac);
        E1000eState {
            regs,
            phy: phy::begin(),
            words: self.words(),
            port: 0,
            wire,
            sending: Default::default(),
            turn: 0,
            short: None,
            short_in: 0,
            agrees: None,
            window: None,
            windows: [None; 5],
            high: false,
            told: 0,
            later: false,
            time: 0,
            timed: Ns(0),
        }
    }
    #[rustfmt::skip]
    fn words(&self) -> [u16; 64] {
        let mut words = [
            0, 0, 0, 0x0420, 0xf746, 0x2010, 0xffff, 0xffff, 0, 0, 0x026b, 0x10d3, 0x8086, 0x10d3, 0, 0x8058,
            0, 0x2001, 0x7e7c, 0xffff, 0x1000, 0x00c8, 0, 0x2704, 0x6cc9, 0x3150, 0x070e, 0x460b, 0x2d84, 0x0100, 0xf000, 0x0706,
            0x6000, 0x0080, 0x0f04, 0x7fff, 0x4f01, 0xc600, 0, 0x20ff, 0x0028, 0x0003, 0, 0, 0, 0x0003, 0, 0xffff,
            0x0100, 0xc000, 0x121c, 0xc007, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0, 0x0120, 0xffff, 0,
        ];
        for (w, b) in words.iter_mut().zip(self.mac.as_chunks::<2>().0) {
            *w = u16::from_le_bytes(*b);
        }
        words[63] = 0xbabau16.wrapping_sub(words[..63].iter().fold(0, |a, w| a.wrapping_add(*w)));
        words
    }
}

/// A packet that is about to be written, and what is said of it in each of its descriptors.
struct Coming {
    bytes: Arc<[u8]>,
    /// With its CRC, if the guest wants it.
    len: usize,
    tag: Option<u16>,
    state: u32,
    errors: u32,
    /// The kind of its hash and its queue, and the hash.
    kind: u32,
    hash: u32,
    /// How much of it is headers, if they go apart.
    head: Option<usize>,
}

/// The form of the descriptors of what comes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    Old,
    Long,
    /// With four buffers.
    Split([usize; 4]),
}

impl E1000e {
    /// What the guest does with `CTRL`: all but the cable, the PHY, and what lasts.
    fn restart(&mut self, cx: &mut Cx<'_, '_>) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.forget_sent(cx);
        wire.held.clear();
        let old = &self.s;
        let mut new = E1000eState { phy: old.phy, words: old.words, agrees: old.agrees, ..self.setup.begin(wire) };
        for at in [PBA, PBS, FLA] {
            new.regs.set(at, old.regs.get(at));
        }
        new.regs.turn(STATUS, STATUS_PHY_RESET, old.regs.get(STATUS) & STATUS_PHY_RESET);
        if new.phy[phy::STATUS] & phy::LINK == 0 {
            new.regs.turn(STATUS, STATUS_LU, 0);
        }
        self.s = new;
    }

    fn has_link(&self) -> bool {
        self.s.regs.has(STATUS, STATUS_LU)
    }
    fn set_link(&mut self, up: bool, cx: &mut Cx<'_, '_>) {
        let had = self.has_link();
        self.s.regs.turn(STATUS, STATUS_LU, if up { STATUS_LU } else { 0 });
        phy::set_link(&mut self.s.phy, up);
        if had != up {
            self.raise(LSC, cx);
        }
    }
    /// Begins to agree with the other end, if the guest wants it and there is one.
    fn agree(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.is_up() && self.s.phy[phy::CONTROL] & phy::AGREE != 0 {
            self.s.regs.turn(STATUS, STATUS_LU, 0);
            phy::set_link(&mut self.s.phy, false);
            self.s.agrees = Some(cx.now().after(TO_AGREE));
        }
    }

    /// Something happened.
    fn raise(&mut self, causes: u32, cx: &mut Cx<'_, '_>) {
        let more = if causes & OTHERS != 0 { OTHER } else { 0 };
        self.s.regs.turn(ICR, 0, (causes | more) & !ASSERTED);
        // Also one that was told: something new came after it.
        self.s.told &= !(causes | more);
        self.notify(cx);
    }
    /// Tells the guest of the causes that it wants to know. The first one goes at once, and those after it wait until its window ends.
    fn notify(&mut self, cx: &mut Cx<'_, '_>) {
        let regs = &mut self.s.regs;
        if let Messages::Msix(count) = cx.messages() {
            self.s.high = false;
            for n in 0..5 {
                let bit = RXQ0 << n;
                if regs.get(ICR) & regs.get(IMS) & bit == 0 {
                    self.s.told &= !bit;
                    continue;
                }
                let entry = regs.get(IVAR) >> (4 * n);
                let to = entry & 7;
                if self.s.told & bit != 0 || entry & 8 == 0 || to >= count.min(5) || self.s.windows[to as usize].is_some() {
                    continue;
                }
                cx.message(to);
                self.s.told |= bit;
                self.s.windows[to as usize] = Some(cx.now().after(u64::from(regs.get(EITR + 4 * to).max(NEAREST)) * 256));
                if regs.has(CTRL_EXT, MASKS_AT_MESSAGE) {
                    regs.turn(IMS, regs.get(IAM) & bit, 0);
                }
                if regs.has(EIAC, bit) {
                    regs.turn(ICR, bit, 0);
                }
            }
            return;
        }
        let wanted = regs.get(ICR) & regs.get(IMS) != 0;
        if wanted && !self.s.high {
            if self.s.window.is_some() {
                return;
            }
            let of = |at: u32, times: u32| Some(regs.get(at).saturating_mul(times)).filter(|n| *n > 0);
            let all = [of(ITR, 1), of(RADV, 4).filter(|_| regs.get(RDTR) != 0), of(TADV, 4).filter(|_| self.s.later)];
            let units = all.into_iter().flatten().min().unwrap_or(0).max(NEAREST);
            self.s.window = Some(cx.now().after(u64::from(units) * 256));
            self.s.later = false;
            if let Messages::Msi(_) = cx.messages() {
                cx.message(0);
            }
        }
        self.s.high = wanted;
    }
    /// The guest looks at the causes, or takes them off: what masks itself then does it only if there was an interrupt.
    fn looked(&mut self) {
        let regs = &mut self.s.regs;
        if regs.has(CTRL_EXT, MASKS_AT_READ) && regs.get(ICR) & regs.get(IMS) != 0 {
            regs.turn(IMS, regs.get(IAM), 0);
        }
    }

    fn comes(&self, queue: u32) -> Ring {
        Ring::of(&self.s.regs, RDBAL + queue * QUEUE)
    }
    /// Whether packets can come.
    fn listens(&self, cx: &mut Cx<'_, '_>) -> bool {
        self.has_link() && self.s.regs.has(RCTL, RCTL_EN) && (0..2).any(|q| self.comes(q).free() > 0) && cx.memory().is_ok()
    }

    /// Goes on with what goes out until something has to be waited for.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        let mut causes = 0;
        // The queues that have nothing more, one after the other.
        let mut empty = 0;
        while empty < 2 && !self.s.wire.is_sending() && self.s.regs.has(TCTL, TCTL_EN) {
            let s = &mut self.s;
            let queue = u32::from(s.turn);
            s.turn ^= 1;
            let base = TDBAL + queue * QUEUE;
            let ring = Ring::of(&s.regs, base);
            if ring.left() == 0 || !s.regs.has(TARC + queue * QUEUE, 1 << 10) {
                empty += 1;
                continue;
            }
            empty = 0;
            let Ok(memory) = cx.memory() else { break };
            let all = s.regs.has(IVAR, TELL_ALL);
            let found = s.sending[queue as usize].round(&ring, s.regs.get(VET) as u16, s.regs.has(TCTL, TCTL_PSP), all, memory);
            intel::tell(&ring, &found.tell, &mut self.writes);
            s.later |= found.later;
            causes |= if found.tell.is_empty() { 0 } else { TXDW | TXQ0 << queue };
            s.regs.set(base + 16, found.next);
            causes |= if found.next == ring.tail { TXQE } else { 0 };
            let Some(ready) = found.packet else { continue };
            s.regs.count_sent(&ready.bytes, ready.pieces, ready.total);
            s.regs.count(TSCTC, u32::from(ready.pieces > 1));
            let packet = Packet { bytes: ready.bytes, work: ready.work };
            if self.s.phy[phy::CONTROL] & phy::LOOP != 0 || self.s.regs.has(RCTL, RCTL_LBM) {
                self.back(&packet, cx);
            } else if self.has_link() {
                self.s.wire.send(packet, cx);
            }
        }
        if causes != 0 {
            self.raise(causes, cx);
        }
    }
    fn back(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) {
        let mut all = Vec::new();
        cut::done(&packet.bytes, &packet.work, |p| all.push(Packet { bytes: p.into(), work: Work::default() }));
        for p in all {
            if self.s.regs.has(RCTL, RCTL_EN) && cx.memory().is_ok() {
                // Without room it is lost: there is no cable where it could wait.
                self.receive(&p, cx);
            }
        }
    }

    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        let still = self.s.short.is_some_and(|tail| tail == self.comes(self.s.short_in.into()).tail);
        if self.s.wire.held.is_empty() || still || !self.listens(cx) {
            return;
        }
        self.s.short = None;
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }
    fn form(&self) -> Form {
        let regs = &self.s.regs;
        if regs.get(RCTL) >> 10 & 3 == 1 {
            let p = regs.get(PSRCTL);
            let large = |n: u32| (p >> n & 0x3f) as usize * 1024;
            Form::Split([(p & 0x7f) as usize * 128, large(8), large(16), large(24)])
        } else if regs.has(RFCTL, LONG_DESCRIPTORS) {
            Form::Long
        } else {
            Form::Old
        }
    }
    /// All that is said of a packet, and its queue.
    fn look(&self, packet: &Packet) -> (Coming, u32) {
        let (regs, p) = (&self.s.regs, &packet.bytes);
        let heads = Heads::of(p);
        // The tag goes apart if the guest wants it so.
        let tag = (regs.has(CTRL, CTRL_VME) && regs.is_tagged(p)).then(|| heads::word(p, 14));
        let bytes: Arc<[u8]> = if tag.is_some() { [&p[..12], &p[16..]].concat().into() } else { p.clone() };
        // That the guest does not know what the last 4 are is no matter: it was told that they are there.
        let len = bytes.len() + if regs.has(RCTL, RCTL_SECRC) { 0 } else { 4 };
        let sums = regs.get(RXCSUM);
        let (mut state, mut errors) = (if tag.is_some() { 1 << 3 } else { 0 }, 0);
        if sums & (LOOKS_IP | LOOKS_CARRIED) == 0 {
            state |= 1 << 2;
        }
        let mut head = None;
        if let Some(ip) = &heads.ip {
            if sums & LOOKS_IP != 0 && ip.ip == Ip::V4 {
                state |= 1 << 6;
                let right = p.get(ip.at..ip.data).is_some_and(|b| sum::end(sum::add(0, b)) == 0);
                errors |= if right { 0 } else { 1 << 30 };
            }
            if sums & LOOKS_CARRIED != 0 && !ip.fragment && matches!(ip.carried, Carried::Tcp | Carried::Udp) {
                // Whoever gives it may know already.
                let right = if packet.work.good { Some(true) } else { sum::Right::of(p, &heads).carried };
                if let Some(right) = right {
                    state |= 1 << 5 | if ip.carried == Carried::Udp { 1 << 4 } else { 0 };
                    errors |= if right { 0 } else { 1 << 29 };
                }
            }
            let end = if ip.fragment { ip.data } else { ip.after(p).unwrap_or(ip.data) };
            head = Some(end - if tag.is_some() { 4 } else { 0 });
        }
        let (mut kind, mut hash, mut queue) = (0, 0, 0);
        if regs.get(MRQC) & 3 == 1 && regs.has(RXCSUM, HASH_AND_NOT_SUM) && self.form() != Form::Old
            && let Some((h, k)) = self.hash(p, &heads)
        {
            (kind, hash) = (k, h);
            let n = h & 0x7f;
            queue = regs.get(RETA + (n & !3)) >> (8 * (n & 3) + 7) & 1;
            kind |= queue << 8;
        }
        (Coming { bytes, len, tag, state, errors, kind, hash, head }, queue)
    }
    /// The hash of a packet and the number that its kind has here.
    fn hash(&self, p: &[u8], heads: &Heads) -> Option<(u32, u32)> {
        let regs = &self.s.regs;
        let on = regs.get(MRQC) >> 16;
        let mut wanted = 0;
        for (bit, kinds) in [kinds::TCP4, kinds::IP4, kinds::TCP6 | kinds::TCP6_EXTENDED, kinds::IP6 | kinds::IP6_EXTENDED, kinds::IP6].into_iter().enumerate() {
            wanted |= if on >> bit & 1 == 1 { kinds } else { 0 };
        }
        let mut key = [0; 40];
        for (n, b) in key.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *b = regs.get(RSSRK + 4 * n as u32).to_le_bytes();
        }
        let (hash, kind) = hash::of(p, heads, &key, wanted)?;
        let kind = match kind {
            kinds::TCP4 => 1,
            kinds::IP4 => 2,
            kinds::TCP6 | kinds::TCP6_EXTENDED => 3,
            _ if on >> 3 & 1 == 1 => 4,
            _ => 5,
        };
        Some((hash, kind))
    }
    /// Gives a packet to the guest. False if there is no room for it: it is not lost.
    fn receive(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) -> bool {
        let regs = &mut self.s.regs;
        if regs.is_too_long(&packet.bytes) {
            regs.count(ROC, 1);
            return true;
        }
        if !regs.is_for_us(&packet.bytes) {
            return true;
        }
        let (coming, queue) = self.look(packet);
        let form = self.form();
        let ring = self.comes(queue);
        // Those with four buffers take the place of two.
        let step = if let Form::Split(_) = form { 2 } else { 1 };
        let sizes = match (form, self.s.regs.get(RCTL) >> 27 & 15) {
            (Form::Split(all), _) => all,
            (_, 0) => [self.s.regs.buffer(), 0, 0, 0],
            (_, thousands) => [thousands as usize * 1024, 0, 0, 0],
        };
        // The headers go apart only if all of them are there and fit.
        let head = coming.head.filter(|h| step == 2 && *h <= sizes[0] && *h < coming.bytes.len());
        let first = head.unwrap_or(sizes[0]) + sizes[1] + sizes[2] + sizes[3];
        let each: usize = sizes.iter().sum();
        let regs = &mut self.s.regs;
        let needs = if each == 0 { u32::MAX } else { 1 + coming.len.saturating_sub(first).div_ceil(each) as u32 };
        if needs > ring.free() / step {
            let never = needs >= ring.len / step;
            regs.count(if never { MPC } else { RNBC }, 1);
            (self.s.short, self.s.short_in) = ((!never).then_some(ring.tail), queue as u8);
            self.raise(RXO, cx);
            return never;
        }
        let Ok(memory) = cx.memory() else { return false };
        let (mut from, mut at_head) = (0, ring.head);
        for n in 0..needs {
            let at = ring.at(at_head);
            at_head = (0..step).fold(at_head, |h, _| ring.after(h));
            let mut to = [0; 32];
            let _ = memory.read(at, &mut to[..if step == 2 { 32 } else { 8 }]);
            let mut lens = [0u16; 4];
            for (k, to) in to.as_chunks::<8>().0.iter().enumerate() {
                let room = if n == 0 && k == 0 { head.unwrap_or(sizes[0]) } else { sizes[k] };
                let end = coming.len.min(from + room);
                let most = coming.bytes.len();
                self.writes.part(u64::from_le_bytes(*to), &coming.bytes, from.min(most), end.min(most));
                lens[k] = (end - from) as u16;
                from = end;
            }
            let last = n + 1 == needs;
            let apart = head.filter(|_| n == 0).map_or(0, |h| h as u16 & 0x3ff | 1 << 15);
            self.describe(at, form, &coming, lens, last, apart);
        }
        let regs = &mut self.s.regs;
        regs.set(RDBAL + queue * QUEUE + 16, at_head);
        let p = &packet.bytes;
        regs.count_received(p, p.len() + 4);
        let few = self.comes(queue).free() <= ring.len >> (1 + (self.s.regs.get(RCTL) >> 8 & 3));
        self.raise(RXT0 | RXQ0 << queue | if few { RXDMT0 } else { 0 }, cx);
        true
    }
    /// What a descriptor says when it is done: first all, and then that it is.
    fn describe(&mut self, at: u64, form: Form, p: &Coming, lens: [u16; 4], last: bool, apart: u16) {
        let state = if last { p.state | 2 } else { 0 };
        let errors = if last { p.errors } else { 0 };
        let tag = p.tag.filter(|_| last).unwrap_or(0).to_le_bytes();
        let len = lens[0].to_le_bytes();
        let done = |all: u32| all | 1;
        match form {
            Form::Old => {
                let second = [len[0], len[1], 0, 0, state as u8, (errors >> 24) as u8, tag[0], tag[1]];
                self.writes.small(at.wrapping_add(8), &second);
                self.writes.byte(at.wrapping_add(12), done(state) as u8);
            }
            _ => {
                let mut all = [0; 32];
                all[..4].copy_from_slice(&p.kind.to_le_bytes());
                all[4..8].copy_from_slice(&p.hash.to_le_bytes());
                all[8..12].copy_from_slice(&(state | errors).to_le_bytes());
                all[12..14].copy_from_slice(&len);
                all[14..16].copy_from_slice(&tag);
                all[16..18].copy_from_slice(&apart.to_le_bytes());
                for (to, n) in all[18..24].as_chunks_mut::<2>().0.iter_mut().zip(&lens[1..]) {
                    *to = n.to_le_bytes();
                }
                self.writes.small(at, &all[..if form == Form::Long { 16 } else { 32 }]);
                self.writes.long(at.wrapping_add(8), done(state | errors));
            }
        }
    }

    /// Its clock: so much more in each so many ticks.
    fn time(&self, now: Ns) -> u64 {
        let t = self.s.regs.get(TIMINCA);
        let every = u64::from(t >> 24) * TICK;
        let ticks = now.since(self.s.timed).checked_div(every).unwrap_or(0);
        self.s.time.wrapping_add(ticks.wrapping_mul((t & 0xff_ffff).into()))
    }
    fn set_time(&mut self, time: u64, now: Ns) {
        (self.s.time, self.s.timed) = (time, now);
    }

    fn read_register(&mut self, at: u32, cx: &mut Cx<'_, '_>) -> u32 {
        let regs = &mut self.s.regs;
        match at {
            // It has its memory, has read it, and lets the guest in when it asks.
            EECD => regs.get(at) & !(1 << 7) | 1 << 9 | 1 << 8 | (regs.get(at) & 1 << 6) << 1,
            FLA => regs.get(at) & !(1 << 5) | (regs.get(at) & 1 << 4) << 1,
            // What the firmware of a real one does has ended.
            EEMNGCTL => 1 << 31 | 1 << 18,
            ICR => {
                let (was, on) = (regs.get(ICR), regs.get(IMS));
                let several = matches!(cx.messages(), Messages::Msix(_));
                self.looked();
                if on == 0 || !several || was & on != 0 {
                    self.s.regs.set(ICR, 0);
                }
                self.notify(cx);
                was | if was & on != 0 { ASSERTED } else { 0 }
            }
            ICS => regs.get(ICR),
            SWSM => {
                let was = regs.get(at);
                regs.set(at, was | 1);
                was
            }
            CRCERRS..=ICRXOC => {
                let was = regs.get(at);
                match at {
                    TORL | TOTL | GORCL | GOTCL => {}
                    TORH | TOTH | GORCH | GOTCH => {
                        regs.set(at - 4, 0);
                        regs.set(at, 0);
                    }
                    _ if was != 0 => regs.set(at, 0),
                    _ => {}
                }
                was
            }
            // Its highest half is kept until it is read.
            SYSTIML => {
                let now = self.time(cx.now());
                self.s.regs.set(SYSTIMH, (now >> 32) as u32);
                now as u32
            }
            _ => regs.get(at),
        }
    }
    fn write_register(&mut self, at: u32, value: u32, cx: &mut Cx<'_, '_>) {
        let regs = &mut self.s.regs;
        match at {
            CTRL => {
                if value & CTRL_PHY_RST != 0 {
                    self.reset_phy(cx);
                }
                if value & CTRL_RST != 0 {
                    self.restart(cx);
                    return;
                }
                let regs = &mut self.s.regs;
                regs.set(CTRL, value & !CTRL_PHY_RST);
                // The bus stops when the guest says so, and its speed is the one that the guest forces.
                regs.turn(STATUS, STATUS_MASTER, if value & CTRL_NO_MASTER == 0 { STATUS_MASTER } else { 0 });
                if value & CTRL_FORCES_SPEED != 0 {
                    regs.turn(STATUS, 3 << 6, (value & CTRL_SPEED) >> 2);
                }
                if value & CTRL_FORCES_DUPLEX != 0 {
                    regs.turn(STATUS, STATUS_FD, value & CTRL_FD);
                }
            }
            STATUS => regs.turn(STATUS, STATUS_PHY_RESET & !value, 0),
            EECD => regs.set(at, value & 0x0030_f84f),
            EERD | EEWR => {
                let n = (value >> 2 & 0x3fff) as usize;
                let mut data = value >> 16;
                if value & 1 != 0 && let Some(w) = self.s.words.get_mut(n) {
                    if at == EEWR {
                        *w = data as u16;
                    } else {
                        data = (*w).into();
                    }
                }
                regs.set(at, data << 16 | (n as u32) << 2 | if value & 1 != 0 { 2 } else { 0 });
            }
            MDIC => self.write_phy(value, cx),
            ICR => {
                self.looked();
                let more = if value & OTHER != 0 { OTHERS } else { 0 };
                self.s.regs.turn(ICR, value | more, 0);
                self.notify(cx);
            }
            ICS => self.raise(value, cx),
            IMS | IMC => {
                let (off, on) = if at == IMS { (0, value & !ASSERTED) } else { (value, 0) };
                regs.turn(IMS, off, on);
                self.notify(cx);
            }
            RCTL => {
                regs.set(at, value);
                self.s.short = None;
            }
            // One whose first two buffers have no size is not taken.
            PSRCTL if value & 0x7f != 0 && value >> 8 & 0x3f != 0 => regs.set(at, value & 0x3f3f_3f7f),
            SWSM => regs.set(at, value & 0xf),
            SYSTIML => self.set_time(self.time(cx.now()) & !0xffff_ffff | u64::from(value), cx.now()),
            SYSTIMH => {
                regs.set(at, value);
                self.set_time(self.time(cx.now()) & 0xffff_ffff | u64::from(value) << 32, cx.now());
            }
            TIMINCA => {
                self.set_time(self.time(cx.now()), cx.now());
                self.s.regs.set(at, value);
            }
            TIMADJH => {
                let by = u64::from(value & 0x7fff_ffff) << 32 | u64::from(regs.get(TIMADJL));
                let now = self.time(cx.now());
                self.set_time(if value >> 31 == 1 { now.wrapping_sub(by) } else { now.wrapping_add(by) }, cx.now());
            }
            _ => {
                let mask = plain(at);
                if mask != 0 {
                    regs.set(at, value & mask);
                }
            }
        }
    }
    fn reset_phy(&mut self, cx: &mut Cx<'_, '_>) {
        self.s.phy = phy::begin();
        self.s.regs.turn(STATUS, 0, STATUS_PHY_RESET);
        if !self.s.wire.is_up() {
            phy::set_link(&mut self.s.phy, false);
        }
        self.agree(cx);
    }
    /// The PHY is another chip, and all is said to it by one register.
    fn write_phy(&mut self, value: u32, cx: &mut Cx<'_, '_>) {
        let n = value as usize >> 16 & 31;
        let mut done = value & !MDIC_ERROR | MDIC_READY;
        let found = phy::place(&self.s.phy, n).filter(|_| value >> 21 & 31 == 1);
        match found {
            Some((at, _)) if value & MDIC_READ != 0 => done = done & !0xffff | u32::from(self.s.phy[at]),
            Some((at, true)) if value & MDIC_WRITE != 0 => {
                let data = value as u16;
                match at {
                    phy::CONTROL => {
                        // The lowest 6 are for nobody, and these two go off by themselves.
                        self.s.phy[at] = data & !(0x3f | phy::RESET | phy::AGAIN);
                        if data & phy::RESET != 0 {
                            self.reset_phy(cx);
                        } else if data & phy::AGAIN != 0 {
                            self.agree(cx);
                        }
                    }
                    phy::PAGE => self.s.phy[at] = data & 0x7f,
                    phy::OEM => {
                        self.s.phy[at] = data & !phy::OEM_AGAIN;
                        if data & phy::OEM_AGAIN != 0 {
                            self.agree(cx);
                        }
                    }
                    _ => self.s.phy[at] = data,
                }
            }
            _ if value & (MDIC_READ | MDIC_WRITE) != 0 => done |= MDIC_ERROR,
            _ => {}
        }
        self.s.regs.set(MDIC, done);
        if value & MDIC_INT != 0 {
            self.raise(MDAC, cx);
        }
    }

    /// The end of each call: what follows from what is now in the registers.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.listens(cx);
        self.s.wire.listen(listens, Takes::default(), cx);
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.s.high);
        cx.wake(AGREES, self.s.agrees);
        cx.wake(WINDOW, self.s.window);
        for (n, at) in self.s.windows.iter().enumerate() {
            cx.wake(WINDOWS + n as u16, *at);
        }
    }
}

impl Function for E1000e {
    const NAME: &'static str = "e1000e";
    type Setup = Setup;
    type State = E1000eState;

    /// What the guest wrote in its small memory.
    const OUTLIVES_RESET: bool = true;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" },
        Opt { name: "subsys_ven", kind: "number", about: "the vendor of the card" },
        Opt { name: "subsys", kind: "number", about: "the device of the card" },
        Opt { name: "init-vet", kind: "yes", about: "the kind of the tags of VLAN is there from the beginning" },
        Opt { name: "disable_vnet_hdr", kind: "yes", about: "it changes nothing: what the net cannot do is done before it" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let new = Setup::default();
        let word = |name: &str, or: u16| match options.number(name)? {
            None => Ok(or),
            Some(n) => u16::try_from(n).map_err(|_| Refused::new(format!("{name}={n}: it has 16 bits"))),
        };
        options.yes("disable_vnet_hdr")?;
        Ok(Setup {
            mac: address_of(options)?,
            tag: if options.yes("init-vet")?.unwrap_or(true) { new.tag } else { 0 },
            subsystem: (word("subsys_ven", new.subsystem.0)?, word("subsys", new.subsystem.1)?),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = setup.begin(Wire::default());
        Ok(E1000e { setup, s, writes: Later::default() })
    }
    fn about(&self, _: &Seat) -> About {
        let [a, b, c, d, e, f] = self.setup.mac;
        // Errors of the bus, that never happen: what the guest writes in their masks stays.
        let (mut errors, mut masks) = (vec![0; 0x3c], vec![0; 0x3c]);
        for (at, value, mask) in [(4, 0, 0x003f_f030u32), (8, 0x0006_2030u32, 0x003f_f030), (0x10, 0x2000, 0x31c1)] {
            errors[at..at + 4].copy_from_slice(&value.to_le_bytes());
            masks[at..at + 4].copy_from_slice(&mask.to_le_bytes());
        }
        About {
            vendor: 0x8086,
            device: 0x10d3,
            class: 0x02_00_00,
            subsystem: Some(self.setup.subsystem),
            pin: Some(0),
            express: true,
            bars: vec![
                Bar::new(0, Wide::Memory, Area::new("e1000e-mmio", SPACE.into()).works(Size::Four, Size::Four)),
                Bar::new(1, Wide::Memory, Area::new("e1000e-flash", SPACE.into())),
                Bar::new(2, Wide::Ports, Area::new("e1000e-io", 32).works(Size::Four, Size::Four)),
                Bar { number: 3, wide: Wide::Memory, size: 0x4000, parts: Vec::new() },
            ],
            caps: vec![
                Cap::Msix { at: Some(0xa0), count: 5, table: (3, 0), pending: (3, 0x2000) },
                Cap::Express { at: Some(0xe0), version: 1, resets: false, link: 0 },
                Cap::Msi { at: Some(0xd0), count: 1, wide: true, masks: false },
                Cap::Power { at: Some(0xc8) },
            ],
            extended: vec![
                Extended { id: 1, version: 1, at: 0x100, bytes: errors, mask: masks, clears: Vec::new() },
                Extended { id: 3, version: 1, at: 0x140, bytes: vec![f, e, d, 0xff, 0xff, c, b, a], mask: Vec::new(), clears: Vec::new() },
            ],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut E1000eState {
        &mut self.s
    }
    fn check(&self, s: &E1000eState) -> Result<(), Refused> {
        if !s.regs.check() || !s.sending.iter().all(Sending::check) || s.turn > 1 || s.short_in > 1 {
            return Err(Refused::new("the registers of the card are not as many as they are"));
        }
        s.wire.check()
    }

    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        let words = if why == Reset::On { self.setup.words() } else { self.s.words };
        self.s = E1000eState { words, ..self.setup.begin(wire) };
        self.say(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (REGISTERS, at) => at as u32,
            (FLASH, _) => return 0,
            (_, 0) => return self.s.port.into(),
            (_, 4) => self.s.port,
            _ => return 0,
        };
        let value = self.read_register(known(at), cx);
        if at == ICR {
            self.say(cx);
        }
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (REGISTERS, at) => at as u32,
            (FLASH, _) => return,
            (_, 0) => {
                self.s.port = value as u32 & (SPACE - 4);
                return;
            }
            (_, 4) => self.s.port,
            _ => return,
        };
        self.write_register(known(at), value as u32, cx);
        self.end(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        match timer {
            AGREES => {
                self.s.agrees = None;
                if self.s.wire.is_up() {
                    phy::agreed(&mut self.s.phy);
                    self.s.regs.turn(CTRL, 0, if self.s.phy[phy::OFFERS] & 1 << 10 != 0 { CTRL_FLOW } else { 0 });
                    self.set_link(true, cx);
                }
            }
            WINDOW => {
                self.s.window = None;
                self.notify(cx);
            }
            n => {
                if let Some(w) = self.s.windows.get_mut(usize::from(n - WINDOWS)) {
                    *w = None;
                }
                self.notify(cx);
            }
        }
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if let News::Cable(up) = self.s.wire.answered(ask, answer, cx) {
            if !up {
                self.s.agrees = None;
                self.set_link(false, cx);
            } else if self.s.phy[phy::CONTROL] & phy::AGREE != 0 {
                self.agree(cx);
            } else {
                self.set_link(true, cx);
            }
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        // It may be master of the bus now, or be told in another way.
        if at < 8 || (0xa0..0xe0).contains(&at) {
            self.notify(cx);
            self.end(cx);
        }
    }
}
