// Public: Intel, "82576EB Gigabit Ethernet Controller Datasheet" (320961); PCI-SIG, "Single Root I/O Virtualization and Sharing"; Microsoft, "Receive-side scaling"; IEEE 1588
// Spec: docs/engine-specs/igb.md
//! Intel's 82576: sixteen queues each way, a switch inside with eight groups for machines, and eight virtual functions, each a card of its own for the machine that has it.
//!
//! **Whose is each thing.** Queue *n* and queue *n*+8 are of virtual function *n* while it is on, and of the physical one if not. All that a queue reads and writes goes with the identity of whoever has it: [`Igb::owner`] says it, and nothing here
//! reaches the memory without asking there.
use crate::intel::regs::*;
use crate::intel::{Cast, MOST, Regs, Ring, SPACE, bits::*};
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::hash::{self, kinds};
use oxhive_engine_net::heads::{self, Carried, Heads, Ip, word};
use oxhive_engine_net::{cut, sum};
use oxhive_engine_pci::{About, Bar, Cap, Cx, Extended, Function, Messages, Pci, Seat, Virtuals, Wide};
use std::sync::Arc;

mod phy;
mod places;
#[cfg(test)]
mod tests;
use places::*;

pub static KIND: Kind = Kind::of::<Pci<Igb>>();

const QUEUES: usize = 16;
const GROUPS: u32 = 8;
const VECTORS: usize = 25;
/// Its timers. From the second one on, one for each vector.
const AGREES: u16 = 0;
const WINDOWS: u16 = 1;
/// And the one to go on with what goes out.
const GOES_ON: u16 = WINDOWS + VECTORS as u16;
/// The most that goes in one call without anybody else having to take it: what a guest sends to itself could be the whole of 16 rings.
const MOST_AT_ONCE: u32 = 256;
const TO_AGREE: u64 = 500_000_000;

state! {
    /// What a descriptor of context says.
    #[derive(Copy, Eq, Default)]
    pub struct Context: "context of igb", version 1 {
        ip: u16,
        mac: u8,
        tag: u16,
        kind: u8,
        size: u16,
    }
}
state! {
    /// What a queue that sends remembers between two descriptors.
    #[derive(Default)]
    pub struct Sending: "sending of igb", version 1 {
        contexts: [Context; 2],
        /// What came of a packet whose last descriptor is not there yet.
        half: Vec<u8>,
        /// The order and the state of its first descriptor, if it has begun.
        first: Option<(u32, u32)>,
        /// The rest of a packet that cannot go.
        skips: bool,
    }
}
state! {
    pub struct IgbState: "igb", version 1 {
        regs: Regs,
        phy: [u16; 32],
        words: [u16; 64],
        port: u32,
        wire: Wire,
        sending: [Sending; 16],
        /// The queue that sends next.
        turn: u8,
        agrees: Option<Ns>,
        /// There was more to send than what goes in one call.
        goes_on: Option<Ns>,
        /// Until when each vector may not be used again.
        windows: [Option<Ns>; 25],
        /// The pin is up, or was the only message sent.
        high: bool,
        /// Which vector each virtual function chose for its mailbox.
        mailboxes: [u8; 8],
        /// How many virtual functions are on.
        on: u8,
        time: u64,
        timed: Ns,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub mac: [u8; 6],
    /// Each function can be reset by itself.
    pub resets: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { mac: [0x52, 0x54, 0, 0x12, 0x34, 0x56], resets: true }
    }
}

pub struct Igb {
    setup: Setup,
    s: IgbState,
    writes: Later,
}

impl Setup {
    fn begin(&self, wire: Wire) -> IgbState {
        let mut regs = Regs::new();
        for (at, v) in [
            (CTRL, 1 << 20 | 2 << 8 | 1 << 3 | CTRL_FD),
            (STATUS, 1 << 31 | STATUS_RESET_DONE | STATUS_MASTER | STATUS_PHY_RESET | STATUS_READ | 2 << 6 | STATUS_LU | STATUS_FD),
            (EECD, 0x1010),
            (LEDCTL, 0x0706_8302),
            // What a real one has, as a running QEMU 10.0.16 shows it.
            (TCTL, 0xa404_00f8),
            (0x0404, 0x0001_0840),
            (TIPG, 0x0060_1008),
            (0x5b00, 0x0685_0200),
            // Each machine may send and receive, and its mailbox interrupts, until the driver says otherwise.
            (MBVFIMR, 0xff),
            (VFRE, 0xff),
            (VFTE, 0xff),
            (VET, 0x8100_8100),
            (RXPBS, 0x40),
            (TXPBS, 0x28),
            (DTXCTL, 1 << 6 | 1 << 2),
            (RLPML, 0x2600),
            (RXCSUM, LOOKS_IP | LOOKS_CARRIED),
            (RPLOLR, CUTS_CRC),
            (SENDS + CONTROL, QUEUE_ON),
        ] {
            regs.set(at, v);
        }
        for n in 0..GROUPS {
            regs.set(VMOLR + 4 * n, CUTS_CRC | 0x2600);
            // The virtual ones wait until the driver has done its part.
            regs.set(V2PMAILBOX + 4 * n, PF_RESETS);
        }
        for n in 0..QUEUES as u32 {
            regs.set(RECEIVES + n * EACH + SRRCTL, 0x400);
            regs.set(RECEIVES + n * EACH + CONTROL, 1 << 16 | if n == 0 { QUEUE_ON } else { 0 });
            regs.set(SENDS + n * EACH + 0x14, 0x2a00);
        }
        regs.set_address(&self.mac);
        IgbState {
            regs,
            phy: phy::begin(),
            words: self.words(),
            port: 0,
            wire,
            sending: Default::default(),
            turn: 0,
            agrees: None,
            goes_on: None,
            windows: [None; VECTORS],
            high: false,
            mailboxes: [0; 8],
            on: 0,
            time: 0,
            timed: Ns(0),
        }
    }
    /// As a running QEMU 10.0.16 shows them, but for the address and the sum.
    #[rustfmt::skip]
    fn words(&self) -> [u16; 64] {
        let mut words = [
            0, 0, 0, 0x0d34, 0xffff, 0x2010, 0xffff, 0xffff, 0x1040, 0xffff, 0x002b, 0x10c9, 0x8086, 0x10c9, 0, 0x70c3,
            0x0004, 0x10c9, 0x5c00, 0, 0x2880, 0x0014, 0x4a40, 0x0060, 0x6cfb, 0xc7b0, 0x0abe, 0x0403, 0x0783, 0x10a6, 0x0001, 0x0602,
            0x0004, 0x0020, 0, 0x004a, 0x2080, 0x00f5, 0x10ca, 0, 0, 0, 0x4784, 0x4602, 0, 0, 0x1000, 0xffff,
            0x0100, 0x4000, 0x131f, 0x4013, 0x0100, 0x4000, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0x00e0, 0xffff, 0,
        ];
        for (w, b) in words.iter_mut().zip(self.mac.as_chunks::<2>().0) {
            *w = u16::from_le_bytes(*b);
        }
        words[63] = 0xbabau16.wrapping_sub(words[..63].iter().fold(0, |a, w| a.wrapping_add(*w)));
        words
    }
}

/// To whom a packet that came goes.
#[derive(Clone, Copy, Default)]
struct To {
    /// A bit for each queue.
    queues: u16,
    /// By a filter of the kind of what it carries: which one.
    filter: Option<u8>,
    /// Its time was taken.
    stamped: bool,
    hash: u32,
    kind: u32,
}

impl Igb {
    fn has_groups(&self) -> bool {
        matches!(self.s.regs.get(MRQC) & 7, 3 | 5)
    }
    /// The virtual function that has a queue, or a group.
    fn owner(&self, n: u32) -> Option<u16> {
        let n = n % GROUPS;
        (n < u32::from(self.s.on)).then_some(n as u16)
    }
    fn memory<'a>(&self, queue: u32, cx: &'a mut Cx<'_, '_>) -> Result<&'a Memory, Beyond> {
        match self.owner(queue) {
            Some(n) => cx.virtual_memory(n),
            None => cx.memory(),
        }
    }
    /// The highest number of a virtual function is the lowest of the vectors.
    fn first_of(n: u32) -> u32 {
        22 - 3 * n
    }

    /// What the guest does with `CTRL`: all but the cable, the PHY, and what lasts.
    fn restart(&mut self, cx: &mut Cx<'_, '_>) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.forget_sent(cx);
        wire.held.clear();
        let old = &self.s;
        let mut new = IgbState { phy: old.phy, words: old.words, agrees: old.agrees, on: old.on, ..self.setup.begin(wire) };
        for at in [RXPBS, TXPBS, 0x34] {
            new.regs.set(at, old.regs.get(at));
        }
        for n in 0..VECTORS as u32 {
            new.regs.set(EITR + 4 * n, old.regs.get(EITR + 4 * n));
        }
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
    fn agree(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.is_up() && self.s.phy[phy::CONTROL] & phy::AGREE != 0 {
            self.s.regs.turn(STATUS, STATUS_LU, 0);
            phy::set_link(&mut self.s.phy, false);
            self.s.agrees = Some(cx.now().after(TO_AGREE));
        }
    }

    fn has_vectors(&self) -> bool {
        self.s.regs.has(GPIE, SEVERAL)
    }
    /// Something happened that is of no queue.
    fn raise(&mut self, causes: u32, cx: &mut Cx<'_, '_>) {
        let regs = &mut self.s.regs;
        regs.turn(CAUSES, 0, causes & !ASSERTED);
        if regs.has(GPIE, SEVERAL) {
            let entry = regs.get(IVAR_MISC) >> 8;
            if causes & regs.get(CAUSES_ON) != 0 && entry & 0x80 != 0 {
                self.vector(entry & 0x1f);
            }
        }
        self.notify(cx);
    }
    /// Something happened in a queue.
    fn raise_queue(&mut self, queue: u32, sent: bool, causes: u32, cx: &mut Cx<'_, '_>) {
        if self.has_vectors() || self.owner(queue).is_some() {
            let entry = self.s.regs.get(IVAR + (queue % 8) * 4) >> (queue / 8 * 16 + if sent { 8 } else { 0 });
            if entry & 0x80 != 0 {
                self.vector(entry & 0x1f);
            }
        }
        if self.owner(queue).is_none() {
            self.s.regs.turn(CAUSES, 0, causes);
        }
        self.notify(cx);
    }
    fn vector(&mut self, n: u32) {
        if n < VECTORS as u32 {
            self.s.regs.turn(EICR, 0, 1 << n);
        }
    }
    /// Tells of what the guests want to know now, each vector not before its window ends.
    fn notify(&mut self, cx: &mut Cx<'_, '_>) {
        let messages = cx.messages();
        let mut wanted = self.s.regs.get(EICR) & self.s.regs.get(EIMS) & ((1 << VECTORS) - 1);
        while wanted != 0 {
            let n = wanted.trailing_zeros();
            wanted &= wanted - 1;
            if self.s.windows[n as usize].is_some() {
                continue;
            }
            // Vectors 22 to 24 are of the first virtual function, and so down to 1.
            let its = if n == 0 { None } else { self.owner((24 - n) / 3).map(|f| (f, n - Self::first_of(f.into()))) };
            match (its, messages) {
                (Some((function, vector)), _) => cx.virtual_message(function, vector),
                (None, Messages::Msix(count)) if self.has_vectors() && n < count => cx.message(n),
                _ => continue,
            }
            let regs = &mut self.s.regs;
            // One message is enough for it, whether the guest asked for it to go off by itself or not: with a message for each thing nobody looks here.
            regs.turn(EICR, 1 << n, 0);
            if regs.has(EIAM, 1 << n) {
                regs.turn(EIMS, 1 << n, 0);
            }
            // Its interval is in microseconds, from bit 2 to bit 14.
            let every = u64::from(regs.get(EITR + 4 * n) >> 2 & 0x1fff) * 1000;
            self.s.windows[n as usize] = (every > 0).then(|| cx.now().after(every));
        }
        if self.has_vectors() {
            self.s.high = false;
            return;
        }
        let high = self.s.regs.get(CAUSES) & self.s.regs.get(CAUSES_ON) != 0;
        if high && !self.s.high {
            if self.s.windows[0].is_some() {
                return;
            }
            let every = u64::from(self.s.regs.get(EITR) >> 2 & 0x1fff) * 1000;
            self.s.windows[0] = (every > 0).then(|| cx.now().after(every));
            if let Messages::Msi(_) | Messages::Msix(_) = messages {
                cx.message(0);
            }
        }
        self.s.high = high;
    }

    fn ring(&self, base: u32, queue: u32) -> Ring {
        let regs = &self.s.regs;
        let at = base + queue * EACH;
        Ring { base: regs.wide(at) & !127, len: regs.get(at + LEN) / 16, head: regs.get(at + HEAD), tail: regs.get(at + TAIL) }
    }
    fn is_on(&self, base: u32, queue: u32) -> bool {
        self.s.regs.has(base + queue * EACH + CONTROL, QUEUE_ON)
    }
    /// The only queue where packets can go, if there is only one: only then can a packet wait for room without stopping others.
    fn only_queue(&self) -> Option<u32> {
        let mut on = (0..QUEUES as u32).filter(|q| self.is_on(RECEIVES, *q));
        let first = on.next()?;
        (!self.has_groups() && on.next().is_none()).then_some(first)
    }
    fn listens(&self, cx: &mut Cx<'_, '_>) -> bool {
        if !self.has_link() || !self.s.regs.has(RCTL, RCTL_EN) {
            return false;
        }
        match self.only_queue() {
            Some(q) => self.ring(RECEIVES, q).left() > 0 && self.memory(q, cx).is_ok(),
            None => true,
        }
    }

    // ------------------------------------------------------------------ what goes out

    /// Goes on with what goes out until something has to be waited for.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        let (mut empty, mut most) = (0, MOST_AT_ONCE);
        self.s.goes_on = None;
        while empty < QUEUES && !self.s.wire.is_sending() && self.s.regs.has(TCTL, TCTL_EN) {
            if most == 0 {
                self.s.goes_on = Some(cx.now().after(1000));
                return;
            }
            let queue = u32::from(self.s.turn);
            self.s.turn = (self.s.turn + 1) % QUEUES as u8;
            let ring = self.ring(SENDS, queue);
            let group_on = !self.has_groups() || self.s.on == 0 || self.s.regs.has(VFTE, 1 << (queue % GROUPS));
            if ring.left() == 0 || !self.is_on(SENDS, queue) || !group_on {
                empty += 1;
                continue;
            }
            empty = 0;
            let who = self.owner(queue);
            let mut sending = std::mem::take(&mut self.s.sending[queue as usize]);
            let found = match self.memory(queue, cx) {
                Ok(memory) => sending.round(&ring, memory),
                Err(_) => {
                    // Its bus is closed: nothing goes, and nobody looks again before something changes.
                    self.s.sending[queue as usize] = sending;
                    empty += 1;
                    continue;
                }
            };
            self.s.sending[queue as usize] = sending;
            let base = SENDS + queue * EACH;
            self.s.regs.set(base + HEAD, found.next);
            if !found.tell.is_empty() {
                self.writes.of(who);
                let told = self.s.regs.wide(base + TOLD_AT);
                if told & 1 != 0 {
                    self.writes.long(told & !3, found.next);
                } else {
                    for n in &found.tell {
                        self.writes.long(ring.at(*n).wrapping_add(12), 1);
                    }
                }
                self.raise_queue(queue, true, TXDW, cx);
            }
            if let Some(ready) = found.packet.and_then(|p| self.ready(queue, p)) {
                most = most.saturating_sub(self.goes(queue, ready, cx));
            }
        }
    }
    /// The packet with the work that its descriptors say.
    fn ready(&self, queue: u32, p: Whole) -> Option<(Packet, bool)> {
        let Whole { mut bytes, order, state, context } = p;
        if bytes.len() < 14 {
            return None;
        }
        let regs = &self.s.regs;
        let mut work = Work::default();
        let (ip, data) = (usize::from(context.mac), usize::from(context.mac) + usize::from(context.ip));
        if order & CUT != 0 {
            let kind = match (context.kind & 3, heads::Heads::of_whole(&bytes).kind == heads::IPV6) {
                (0, _) => Cutting::Udp,
                (1, false) => Cutting::Tcp4,
                (1, true) => Cutting::Tcp6,
                _ => return None,
            };
            work = cut::prepare(&mut bytes, kind, context.size)?;
            let head = usize::from(work.cut.map_or(0, |c| c.head));
            if bytes.len() - head <= usize::from(context.size) {
                work.cut = None;
            }
        } else {
            if regs.has(TCTL, TCTL_PSP) && bytes.len() < 60 {
                bytes.resize(60, 0);
            }
            if state & SUM_IP != 0 && ip + 20 <= bytes.len() && data <= bytes.len() && ip + 12 <= data {
                bytes[ip + 10..ip + 12].fill(0);
                let sum = sum::end(sum::add(0, &bytes[ip..data]));
                bytes[ip + 10..ip + 12].copy_from_slice(&sum.to_be_bytes());
            }
            if state & SUM_CARRIED != 0 {
                match context.kind & 3 {
                    2 if data + 12 <= bytes.len() => {
                        let sum = sum::sctp(&bytes[data..]);
                        bytes[data + 8..data + 12].copy_from_slice(&sum);
                    }
                    kind @ (0 | 1) => {
                        let at = if kind == 1 { 16 } else { 6 };
                        if data + at + 2 <= bytes.len() {
                            work.sum = Some((data as u16, at as u16));
                        }
                    }
                    _ => {}
                }
            }
        }
        // The tag that the packet asks for, or that its group always has.
        let own = regs.get(VMVIR + 4 * (queue % GROUPS));
        let tag = match own >> 30 {
            1 if self.has_groups() => Some(own as u16),
            0 if order & TAGGED != 0 => Some(context.tag),
            _ => None,
        };
        if let Some(tag) = tag {
            // Inside of the outer one, if there is one.
            let at = if regs.has(CTRL_EXT, TWO_TAGS) && u32::from(word(&bytes, 12)) == regs.get(VET) >> 16 { 16 } else { 12 };
            if at > bytes.len() {
                return None;
            }
            let ([a, b], [c, d]) = ((regs.get(VET) as u16).to_be_bytes(), tag.to_be_bytes());
            bytes.splice(at..at, [a, b, c, d]);
            if let Some((from, _)) = &mut work.sum {
                *from += 4;
            }
            if let Some(cut) = &mut work.cut {
                cut.head += 4;
            }
        }
        Some((Packet { bytes: bytes.into(), work }, order & STAMPED != 0))
    }
    /// Out by the cable, to the groups of here, or to both. In how many pieces.
    fn goes(&mut self, queue: u32, (packet, stamped): (Packet, bool), cx: &mut Cx<'_, '_>) -> u32 {
        let (mut pieces, mut total) = (0, 0u64);
        if let (Some(cut), len) = (packet.work.cut, packet.bytes.len()) {
            let head = usize::from(cut.head);
            pieces = len.saturating_sub(head).div_ceil(usize::from(cut.size.max(1))).max(1) as u32;
            total = len as u64 + u64::from(pieces - 1) * head as u64 + u64::from(pieces) * 4;
        }
        if pieces == 0 {
            (pieces, total) = (1, packet.bytes.len() as u64 + 4);
        }
        let regs = &mut self.s.regs;
        regs.count_sent(&packet.bytes, pieces, total);
        if stamped && regs.get(TSYNCTXCTL) & 0x11 == 0x10 {
            let now = self.time(cx.now());
            let regs = &mut self.s.regs;
            regs.set(TXSTMPL, now as u32);
            regs.set(TXSTMPH, (now >> 32) as u32);
            regs.turn(TSYNCTXCTL, 0, 1);
        }
        let group = queue % GROUPS;
        if let Some(n) = self.owner(queue) {
            let at = OF_MACHINES + 0x100 * u32::from(n);
            self.s.regs.count(at + 4, pieces);
            self.s.regs.count(at + 0x24, total as u32);
        }
        if self.s.phy[phy::CONTROL] & phy::LOOP != 0 || self.s.regs.has(RCTL, RCTL_LBM) {
            self.back(&packet, None, cx);
            return pieces;
        }
        let mut leaves = true;
        if self.has_groups() && self.s.regs.has(DTXSWC, 1 << 31) {
            leaves = !self.back(&packet, Some(group), cx);
        }
        if leaves && self.has_link() {
            self.s.wire.send(packet, cx);
        }
        pieces
    }
    /// To those of here. Whether it was of one of them, and of nobody else.
    fn back(&mut self, packet: &Packet, from: Option<u32>, cx: &mut Cx<'_, '_>) -> bool {
        let its = Cast::of(&packet.bytes) == Cast::One && from.is_some() && packet.bytes.first_chunk::<6>().is_some_and(|to| self.groups_of(to) != 0);
        if !self.s.regs.has(RCTL, RCTL_EN) {
            return its;
        }
        let mut all = Vec::new();
        cut::done(&packet.bytes, &packet.work, |p| all.push(Packet { bytes: p.into(), work: Work { good: true, ..Work::default() } }));
        for p in all {
            self.receive(&p, from, cx);
        }
        its
    }

    // ------------------------------------------------------------------ what comes in

    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.wire.held.is_empty() || !self.has_link() || !self.s.regs.has(RCTL, RCTL_EN) {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, None, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }
    /// The 24 addresses, each with its groups. `None` for the group: it is that of nobody.
    fn groups_of(&self, to: &[u8; 6]) -> u32 {
        let (low, high) = (u32::from_le_bytes([to[0], to[1], to[2], to[3]]), u32::from(to[4]) | u32::from(to[5]) << 8);
        let regs = &self.s.regs;
        (0..24).map(|n| if n < 16 { RA + 8 * n } else { RA2 + 8 * (n - 16) }).fold(0, |all, at| {
            let its = regs.get(at + 4);
            // Without groups, one with none is of the card all the same.
            if its >> 31 == 1 && its & 0xffff == high && regs.get(at) == low { all | its >> 18 & 0xff | 1 << 8 } else { all }
        })
    }
    fn is_in(&self, table: u32, to: &[u8; 6]) -> bool {
        let shift = [4, 3, 2, 0][self.s.regs.get(RCTL) as usize >> 12 & 3];
        let n = (u32::from(to[5]) << 8 | u32::from(to[4])) >> shift & 0xfff;
        self.s.regs.get(table + (n >> 5) * 4) >> (n & 31) & 1 == 1
    }
    /// The tag of VLAN of a packet, and where it is.
    fn tag(&self, p: &[u8]) -> Option<(u16, usize)> {
        let regs = &self.s.regs;
        let kind = regs.get(VET);
        let at = if regs.has(CTRL_EXT, TWO_TAGS) && u32::from(word(p, 12)) == kind >> 16 { 16 } else { 12 };
        (p.len() >= at + 6 && u32::from(word(p, at)) == kind & 0xffff).then(|| (word(p, at + 2), at))
    }
    /// The groups for whom a packet is. `from` is the one that sent it, if it was one of here.
    fn groups(&self, p: &[u8], from: Option<u32>) -> u32 {
        let (Some(to), regs) = (p.first_chunk::<6>(), &self.s.regs) else { return 0 };
        let with = |bit: u32| (0..GROUPS).fold(0, |all, n| if regs.has(VMOLR + 4 * n, bit) { all | 1 << n } else { all });
        let exact = self.groups_of(to) & 0xff;
        let mut groups = match Cast::of(p) {
            Cast::All => with(EVERYONE),
            Cast::Many => exact | with(ALL_GROUPS) | if self.is_in(MTA, to) { with(GROUP_OF_TABLE) } else { 0 },
            Cast::One if exact != 0 => exact,
            Cast::One => {
                if self.is_in(UTA, to) {
                    with(ONE_OF_TABLE)
                } else {
                    0
                }
            }
        };
        let control = regs.get(VT_CTL);
        if groups & (groups.wrapping_sub(1)) != 0 && control & COPIES == 0 {
            groups &= groups.wrapping_neg();
        }
        let tag = self.tag(p);
        if regs.has(RCTL, RCTL_VFE) && let Some((tag, _)) = tag {
            let id = u32::from(tag) & 0xfff;
            groups &= (0..32).map(|n| regs.get(VLVF + 4 * n)).filter(|f| f >> 31 == 1 && f & 0xfff == id).fold(0, |all, f| all | f >> 12 & 0xff);
        } else if tag.is_none() {
            groups &= with(WITHOUT_TAG);
        }
        // One of here that is for nobody of here goes out, and not to the group of what nobody wants.
        if groups == 0 && control & NO_DEFAULT == 0 && from.is_none() {
            groups = 1 << (control >> 7 & 7);
        }
        if let Some(n) = from {
            groups &= !(1 << n) | regs.get(DTXSWC) >> 16;
        }
        // Only what is enabled, and only as long as each one takes.
        let len = p.len() + 4;
        (0..GROUPS).filter(|n| groups >> n & 1 == 1 && regs.has(VFRE, 1 << n)).fold(0, |all, n| {
            let v = regs.get(VMOLR + 4 * n);
            let most = if v & LONG != 0 { (v & 0x3fff) as usize } else { 1518 + if tag.is_some() { 4 } else { 0 } };
            if len > most { all } else { all | 1 << n }
        })
    }
    fn to(&mut self, packet: &Packet, heads: &Heads, from: Option<u32>, cx: &mut Cx<'_, '_>) -> To {
        let p = &packet.bytes[..];
        let mut to = To::default();
        let regs = &self.s.regs;
        for n in 0..8 {
            let f = regs.get(ETQF + 4 * n);
            if f >> 26 & 1 == 1 && f & 0xffff == u32::from(heads.kind) {
                to.filter = Some(n as u8);
                if f >> 30 & 1 == 1 {
                    to.stamped = self.stamp(p, heads, cx);
                }
                break;
            }
        }
        let regs = &self.s.regs;
        let mode = regs.get(MRQC) & 7;
        if matches!(mode, 1 | 2 | 5) && let Some((hash, kind)) = self.hash(p, heads) {
            (to.hash, to.kind) = (hash, kind);
        }
        let chosen = if to.kind == 0 {
            0
        } else {
            let n = to.hash & 0x7f;
            regs.get(RETA + (n & !3)) >> (8 * (n & 3)) & 15
        };
        if self.has_groups() {
            let groups = self.groups(p, from);
            for n in (0..GROUPS).filter(|n| groups >> n & 1 == 1) {
                let second = mode == 5 && chosen & 1 == 1 && regs.has(VMOLR + 4 * n, SPREADS);
                to.queues |= 1 << (n + if second { 8 } else { 0 });
            }
            return to;
        }
        let long = regs.has(RCTL, RCTL_LPE);
        let most = if long { regs.get(RLPML) as usize & 0x3fff } else { 1518 + if self.tag(p).is_some() { 4 } else { 0 } };
        if p.len() + 4 > most && !regs.has(RCTL, RCTL_SBP) {
            self.s.regs.count(ROC, 1);
            return to;
        }
        if !self.is_for_us(p) {
            return to;
        }
        let queue = match to.filter.map(|n| regs.get(ETQF + 4 * u32::from(n))) {
            Some(f) if f >> 31 == 1 => f >> 16 & 7,
            _ => chosen,
        };
        to.queues = 1 << queue;
        to
    }
    fn is_for_us(&self, p: &[u8]) -> bool {
        let (Some(to), regs) = (p.first_chunk::<6>(), &self.s.regs) else { return false };
        if regs.has(RCTL, RCTL_VFE) && let Some((tag, _)) = self.tag(p) {
            let id = u32::from(tag) & 0xfff;
            if regs.get(VFTA + (id >> 5) * 4) >> (id & 31) & 1 == 0 {
                return false;
            }
        }
        let r = regs.get(RCTL);
        self.groups_of(to) != 0
            || match Cast::of(p) {
                Cast::One => r & RCTL_UPE != 0,
                Cast::Many => r & RCTL_MPE != 0 || self.is_in(MTA, to),
                Cast::All => r & (RCTL_MPE | RCTL_BAM) != 0,
            }
    }
    fn hash(&self, p: &[u8], heads: &Heads) -> Option<(u32, u32)> {
        let regs = &self.s.regs;
        let on = regs.get(MRQC) >> 16;
        let all = [kinds::TCP4, kinds::IP4, kinds::TCP6_EXTENDED, kinds::IP6_EXTENDED, kinds::IP6, kinds::TCP6, kinds::UDP4, kinds::UDP6, kinds::UDP6_EXTENDED];
        let wanted = all.into_iter().enumerate().fold(0, |w, (bit, kind)| if on >> bit & 1 == 1 { w | kind } else { w });
        let mut key = [0; 40];
        for (n, b) in key.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            *b = regs.get(RSSRK + 4 * n as u32).to_le_bytes();
        }
        let (hash, kind) = hash::of(p, heads, &key, wanted)?;
        // The numbers that they have in a descriptor.
        let number = [(kinds::TCP4, 1), (kinds::IP4, 2), (kinds::TCP6, 3), (kinds::IP6_EXTENDED, 4), (kinds::IP6, 5), (kinds::TCP6_EXTENDED, 6), (kinds::UDP4, 7), (kinds::UDP6, 8), (kinds::UDP6_EXTENDED, 9)];
        Some((hash, number.into_iter().find(|n| n.0 == kind)?.1))
    }
    /// The time of a message of IEEE 1588 that came over Ethernet, if it is of those that are looked for and the last one was read already.
    fn stamp(&mut self, p: &[u8], heads: &Heads, cx: &mut Cx<'_, '_>) -> bool {
        let regs = &self.s.regs;
        let control = regs.get(TSYNCRXCTL);
        let Some(head) = p.get(heads.inside..heads.inside + 34) else { return false };
        let kind = u32::from(head[0]) & 15;
        let wanted = match control >> 1 & 7 {
            0 | 2 => kind == regs.get(TSYNCRXCFG) >> 8 & 15,
            4 => true,
            5 => kind < 8,
            _ => false,
        };
        if control & 0x10 == 0 || !wanted {
            return false;
        }
        if control & 1 == 0 {
            let now = self.time(cx.now());
            let regs = &mut self.s.regs;
            regs.set(RXSTMPL, now as u32);
            regs.set(RXSTMPH, (now >> 32) as u32);
            // Who sent it, and which one it is.
            regs.set(RXSATRL, u32::from_le_bytes([head[22], head[23], head[24], head[25]]));
            regs.set(RXSATRH, u32::from_le_bytes([head[26], head[27], head[30], head[31]]));
            regs.turn(TSYNCRXCTL, 0, 1);
        }
        true
    }

    /// Gives a packet to those for whom it is. False only if it is of a card with one queue, which has no room: it can wait.
    fn receive(&mut self, packet: &Packet, from: Option<u32>, cx: &mut Cx<'_, '_>) -> bool {
        let heads = Heads::of(&packet.bytes);
        if let Some(q) = self.only_queue().filter(|_| from.is_none())
            && (self.ring(RECEIVES, q).left() == 0 || self.memory(q, cx).is_err())
        {
            return false;
        }
        let to = self.to(packet, &heads, from, cx);
        if to.queues == 0 {
            return true;
        }
        self.s.regs.count_received(&packet.bytes, packet.bytes.len() + 4);
        let several = to.queues & (to.queues - 1) != 0;
        for queue in (0..QUEUES as u32).filter(|q| to.queues >> q & 1 == 1) {
            if self.is_on(RECEIVES, queue) {
                self.receive_in(queue, packet, &heads, &to, several, cx);
            }
        }
        true
    }
    fn receive_in(&mut self, queue: u32, packet: &Packet, heads: &Heads, to: &To, several: bool, cx: &mut Cx<'_, '_>) {
        let regs = &self.s.regs;
        let p = &packet.bytes;
        let base = RECEIVES + queue * EACH;
        let group = queue % GROUPS;
        // What goes to several is done as all of them want it, or as the card wants it.
        let (cuts_tag, cuts_crc) = if self.has_groups() {
            let how = regs.get(if several { RPLOLR } else { VMOLR + 4 * group });
            (how & CUTS_TAG != 0, how & CUTS_CRC != 0)
        } else {
            (regs.has(CTRL, CTRL_VME), regs.has(RCTL, RCTL_SECRC))
        };
        let tag = self.tag(p).filter(|_| cuts_tag);
        let bytes: Arc<[u8]> = match tag {
            Some((_, at)) => [&p[..at], &p[at + 4..]].concat().into(),
            None => p.clone(),
        };
        let len = bytes.len() + if cuts_crc { 0 } else { 4 };

        let sums = regs.get(RXCSUM);
        let (mut state, mut errors, mut kind) = (if tag.is_some() { 1 << 3 } else { 0 }, 0u32, 0u32);
        let mut end = None;
        if let Some(ip) = &heads.ip {
            let bare = ip.data - ip.at == if ip.ip == Ip::V4 { 20 } else { 40 };
            kind |= match (ip.ip == Ip::V4, bare) {
                (true, true) => 1,
                (true, false) => 2,
                (false, true) => 4,
                (false, false) => 8,
            };
            if sums & LOOKS_IP != 0 && ip.ip == Ip::V4 {
                state |= 1 << 6;
                let right = p.get(ip.at..ip.data).is_some_and(|b| sum::end(sum::add(0, b)) == 0);
                errors |= if right { 0 } else { 1 << 30 };
            }
            if !ip.fragment {
                kind |= match ip.carried {
                    Carried::Tcp => 1 << 4,
                    Carried::Udp => 1 << 5,
                    Carried::Sctp => 1 << 6,
                    _ => 0,
                };
                let looks = match ip.carried {
                    Carried::Tcp | Carried::Udp => sums & LOOKS_CARRIED != 0,
                    Carried::Sctp => sums & LOOKS_SCTP != 0,
                    _ => false,
                };
                let right = if !looks {
                    None
                } else if packet.work.good && ip.carried != Carried::Sctp {
                    Some(true)
                } else {
                    sum::Right::of(p, heads).carried
                };
                if let Some(right) = right {
                    state |= 1 << 5 | if ip.carried == Carried::Udp { 1 << 4 } else { 0 };
                    errors |= if right { 0 } else { 1 << 29 };
                }
            }
            end = if ip.fragment { Some(ip.data) } else { Some(ip.after(p).unwrap_or(ip.data)) };
        }
        if let Some(n) = to.filter {
            kind = 1 << 11 | u32::from(n);
        }
        state |= if to.stamped { 1 << 16 } else { 0 };
        let hash = if sums & HASH_AND_NOT_SUM != 0 { (to.hash, to.kind) } else { (0, 0) };

        let how = regs.get(base + SRRCTL);
        let size = match (how & 0x7f) as usize * 1024 {
            0 => regs.buffer(),
            n => n,
        };
        let head_room = (how >> 8 & 0x3f) as usize * 64;
        // Where its headers end, once the tag is out.
        let end = end.map(|e| e - if tag.is_some() { 4 } else { 0 }).filter(|e| *e <= bytes.len());
        let (mut head, mut found) = (0, 0);
        if let form @ (2 | 5) = how >> 25 & 7 && head_room > 0 {
            found = end.unwrap_or(0);
            head = match end {
                Some(e) if e <= head_room => e,
                // Its headers do not fit.
                Some(_) if form == 2 => {
                    state |= 1 << 23;
                    0
                }
                // Also what has no headers that it knows.
                _ if form == 5 => bytes.len().min(head_room),
                _ => 0,
            };
        }
        let ring = self.ring(RECEIVES, queue);
        let needs = (len - head).div_ceil(size).max(1) as u32;
        if needs > ring.left() || needs > MOST_PIECES {
            let lost = (regs.get(base + LOST) + 1).min(0xfff);
            self.s.regs.set(base + LOST, lost);
            self.s.regs.count(MPC, 1);
            self.raise_queue(queue, false, RXO, cx);
            return;
        }
        let who = self.owner(queue);
        self.writes.of(who);
        let Ok(memory) = self.memory(queue, cx) else { return };
        let (mut at_head, mut from) = (ring.head, head);
        for n in 0..needs {
            let at = ring.at(at_head);
            at_head = ring.after(at_head);
            let mut places = [0; 16];
            let _ = memory.read(at, &mut places);
            let [to_data, to_head] = [0, 8].map(|k| Order::Little.number(&places[k..k + 8]));
            if n == 0 && head > 0 {
                self.writes.part(to_head, &bytes, 0, head);
            }
            let end = len.min(from + size);
            self.writes.part(to_data, &bytes, from.min(bytes.len()), end.min(bytes.len()));
            let last = n + 1 == needs;
            let done = if last { state | errors | 2 } else { 0 };
            let first = if n == 0 { hash.1 | kind << 4 | (found as u32 & 0x3ff) << 21 | u32::from(head > 0) << 31 } else { hash.1 | kind << 4 };
            let mut out = [0; 16];
            out[..4].copy_from_slice(&first.to_le_bytes());
            out[4..8].copy_from_slice(&hash.0.to_le_bytes());
            out[8..12].copy_from_slice(&done.to_le_bytes());
            out[12..14].copy_from_slice(&((end - from) as u16).to_le_bytes());
            out[14..].copy_from_slice(&tag.filter(|_| last).map_or(0, |t| t.0).to_le_bytes());
            self.writes.small(at, &out);
            self.writes.long(at.wrapping_add(8), done | 1);
            from = end;
        }
        let regs = &mut self.s.regs;
        regs.set(base + HEAD, at_head);
        if let Some(n) = who {
            let at = OF_MACHINES + 0x100 * u32::from(n);
            regs.count(at, 1);
            regs.count(at + 8, len as u32);
            regs.count(at + 0x28, u32::from(Cast::of(p) == Cast::Many));
        }
        let few = self.ring(RECEIVES, queue).left() <= (how >> 20 & 31) * 16;
        self.raise_queue(queue, false, RXT0 | if few { RXDMT0 } else { 0 }, cx);
    }

    // ------------------------------------------------------------------ its clock, its mailboxes and its registers

    /// Each 16 ns, so much more: in units of 2^-19 ns if the driver does as the manual says.
    fn time(&self, now: Ns) -> u64 {
        let t = self.s.regs.get(TIMINCA);
        let every = u64::from(t >> 24) * 16;
        let ticks = now.since(self.s.timed).checked_div(every).unwrap_or(0);
        self.s.time.wrapping_add(ticks.wrapping_mul((t & 0xff_ffff).into()))
    }
    fn set_time(&mut self, time: u64, now: Ns) {
        (self.s.time, self.s.timed) = (time, now);
    }

    /// The physical function has something to say in the mailbox of a virtual one.
    fn tell_machine(&mut self, n: u32, what: u32, cx: &mut Cx<'_, '_>) {
        self.s.regs.turn(V2PMAILBOX + 4 * n, 0, what);
        let entry = u32::from(self.s.mailboxes[n as usize]);
        if self.owner(n).is_some() && entry & 0x80 != 0 {
            self.vector(Self::first_of(n) + (entry & 3).min(2));
            self.notify(cx);
        }
    }
    /// A virtual function has something for the physical one.
    fn told_by_machine(&mut self, bits: u32, cx: &mut Cx<'_, '_>) {
        self.s.regs.turn(MBVFICR, 0, bits);
        if self.s.regs.get(MBVFIMR) & (bits | bits >> 16) & 0xff != 0 {
            self.raise(MAILBOX, cx);
        }
    }
    /// Who has the buffer, as both sides see it.
    fn hold(&mut self, n: u32, off: u32, on: u32) {
        self.s.regs.turn(V2PMAILBOX + 4 * n, off, on);
        self.s.regs.turn(P2VMAILBOX + 4 * n, off, on);
    }
    /// A virtual function begins again: by its register, by its own reset, or because it was just turned on.
    fn reset_machine(&mut self, n: u32, cx: &mut Cx<'_, '_>) {
        for queue in [n, n + 8] {
            for base in [RECEIVES, SENDS] {
                for at in (0..EACH).step_by(4) {
                    self.s.regs.set(base + queue * EACH + at, if at == SRRCTL && base == RECEIVES { 0x400 } else { 0 });
                }
            }
            self.s.sending[queue as usize] = Sending::default();
            self.s.regs.turn(IVAR + n * 4, 0xffff << (queue / 8 * 16), 0);
        }
        let bits = 7 << Self::first_of(n);
        for at in [EICR, EIMS, EIAC, EIAM] {
            self.s.regs.turn(at, bits, 0);
        }
        self.s.mailboxes[n as usize] = 0;
        self.s.regs.turn(VFRE, 1 << n, 0);
        self.s.regs.turn(VFTE, 1 << n, 0);
        self.hold(n, ITS | PF_SAID | PF_ANSWERED, 0);
        self.s.regs.turn(VFLRE, 0, 1 << n);
        self.raise(MAILBOX, cx);
    }

    fn read_register(&mut self, at: u32, cx: &mut Cx<'_, '_>) -> u32 {
        let regs = &mut self.s.regs;
        match at {
            EECD => regs.get(at) & !(1 << 7) | 1 << 9 | 1 << 8 | (regs.get(at) & 1 << 6) << 1,
            EEMNGCTL => 1 << 18,
            STATUS => regs.get(at) & !(0x1f << 14) | u32::from(self.s.on) << 14 | u32::from(self.s.on > 0) << 18,
            CAUSES => {
                let (was, on) = (regs.get(at), regs.get(CAUSES_ON));
                let asserted = was & on != 0;
                if asserted && regs.has(CTRL_EXT, MASKS_AT_READ) {
                    regs.turn(CAUSES_ON, regs.get(CAUSES_AUTO), 0);
                }
                if on == 0 || asserted && !regs.has(GPIE, KEEPS_CAUSES) {
                    regs.set(at, 0);
                }
                self.notify(cx);
                was | if asserted { ASSERTED } else { 0 }
            }
            CAUSES_SET => regs.get(CAUSES),
            EICR => {
                let was = regs.get(at);
                if !regs.has(GPIE, SEVERAL) {
                    regs.turn(at, was & Self::own_vectors(self.s.on), 0);
                }
                was
            }
            EIMC | EICS => regs.get(EIMS),
            SWSM => {
                let was = regs.get(at);
                regs.set(at, was | 1);
                was
            }
            FRTIMER => (cx.now().0 / 1000) as u32,
            CRCERRS..=0x4124 => {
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
            SYSTIML => {
                let now = self.time(cx.now());
                self.s.regs.set(SYSTIMH, (now >> 32) as u32);
                now as u32
            }
            // The next one may come.
            TXSTMPH => {
                regs.turn(TSYNCTXCTL, 1, 0);
                regs.get(at)
            }
            RXSTMPH => {
                regs.turn(TSYNCRXCTL, 1, 0);
                regs.get(at)
            }
            _ => regs.get(at),
        }
    }
    /// The vectors that are not of a virtual function that is on.
    fn own_vectors(on: u8) -> u32 {
        let all = (1 << VECTORS) - 1;
        if on == 0 { all } else { (1 << Self::first_of(u32::from(on.min(8)) - 1)) - 1 }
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
                regs.turn(STATUS, STATUS_MASTER, if value & CTRL_NO_MASTER == 0 { STATUS_MASTER } else { 0 });
            }
            CTRL_EXT => {
                regs.set(at, value);
                if value & READY != 0 {
                    for n in 0..GROUPS {
                        if self.s.regs.has(V2PMAILBOX + 4 * n, PF_RESETS) {
                            self.s.regs.turn(V2PMAILBOX + 4 * n, PF_RESETS, PF_DID);
                        }
                    }
                }
            }
            STATUS => regs.turn(STATUS, (STATUS_PHY_RESET | STATUS_RESET_DONE) & !value, 0),
            EECD => regs.set(at, value & 0x0030_f84f),
            EERD => {
                let n = (value >> 2 & 0x3fff) as usize;
                let word = self.s.words.get(n).filter(|_| value & 1 != 0).copied().unwrap_or(0);
                regs.set(at, u32::from(word) << 16 | (n as u32) << 2 | if value & 1 != 0 { 2 } else { 0 });
            }
            MDIC => self.write_phy(value, cx),
            CAUSES => {
                if regs.get(CAUSES) & regs.get(CAUSES_ON) != 0 && regs.has(CTRL_EXT, MASKS_AT_READ) {
                    regs.turn(CAUSES_ON, regs.get(CAUSES_AUTO), 0);
                }
                regs.turn(at, value, 0);
                self.notify(cx);
            }
            CAUSES_SET => self.raise(value, cx),
            CAUSES_ON | CAUSES_OFF => {
                let (off, on) = if at == CAUSES_ON { (0, value & !ASSERTED) } else { (value, 0) };
                regs.turn(CAUSES_ON, off, on);
                self.notify(cx);
            }
            EICR | EICS | EIMS | EIMC => {
                let value = value & if at == EICS { Self::own_vectors(self.s.on) } else { !0 };
                self.vectors(at, value, cx);
            }
            EITR..=0x16e0 => regs.set(at, value & 0x7fff),
            SWSM => regs.set(at, value & 0xf),
            MBVFICR | VFLRE => regs.turn(at, value, 0),
            P2VMAILBOX..=0x0c1c => {
                let n = (at - P2VMAILBOX) / 4;
                if value & TAKES != 0 {
                    self.hold(n, ITS, 0);
                    self.s.regs.turn(MBVFICR, 0x1_0001 << n, 0);
                }
                if value & OURS == 0 {
                    self.hold(n, OURS, 0);
                } else if !self.s.regs.has(P2VMAILBOX + 4 * n, ITS) {
                    self.hold(n, 0, OURS);
                }
                let what = if value & ASKS != 0 { PF_SAID } else { 0 } | if value & ANSWERS != 0 { PF_ANSWERED } else { 0 };
                if what != 0 {
                    self.tell_machine(n, what, cx);
                }
            }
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
                if mask == 0 {
                    return;
                }
                let was = regs.get(at);
                regs.set(at, value & mask);
                // One that is turned on or off begins again.
                if matches!(at, RECEIVES..0xe400) && at & 0x3f == CONTROL && (was ^ value) & QUEUE_ON != 0 {
                    self.begin_queue(at & !0x3f);
                }
            }
        }
    }
    fn begin_queue(&mut self, base: u32) {
        self.s.regs.set(base + HEAD, 0);
        if base >= SENDS {
            self.s.sending[(base - SENDS) as usize / EACH as usize] = Sending::default();
        }
    }
    /// The registers of the vectors, with the bits where the physical function has them.
    fn vectors(&mut self, at: u32, value: u32, cx: &mut Cx<'_, '_>) {
        let regs = &mut self.s.regs;
        match at {
            EICR => regs.turn(EICR, value, 0),
            EICS => regs.turn(EICR, 0, value & ((1 << VECTORS) - 1)),
            EIMS => regs.turn(EIMS, 0, value),
            _ => regs.turn(EIMS, value, 0),
        }
        self.notify(cx);
    }
    fn reset_phy(&mut self, cx: &mut Cx<'_, '_>) {
        self.s.phy = phy::begin();
        self.s.regs.turn(STATUS, 0, STATUS_PHY_RESET);
        if !self.s.wire.is_up() {
            phy::set_link(&mut self.s.phy, false);
        }
        self.agree(cx);
    }
    fn write_phy(&mut self, value: u32, cx: &mut Cx<'_, '_>) {
        let n = value as usize >> 16 & 31;
        let mut done = value & !MDIC_ERROR | MDIC_READY;
        let is_it = value >> 21 & 31 == 1;
        if is_it && value & MDIC_READ != 0 {
            done = done & !0xffff | u32::from(self.s.phy[n]);
        } else if is_it && value & MDIC_WRITE != 0 && phy::writes(n) {
            let data = value as u16;
            if n == phy::CONTROL {
                self.s.phy[n] = data & !(0x3f | phy::RESET | phy::AGAIN);
                if data & phy::RESET != 0 {
                    self.reset_phy(cx);
                } else if data & phy::AGAIN != 0 {
                    self.agree(cx);
                }
            } else {
                self.s.phy[n] = data;
            }
        } else if value & (MDIC_READ | MDIC_WRITE) != 0 {
            done |= MDIC_ERROR;
        }
        self.s.regs.set(MDIC, done);
        if value & MDIC_INT != 0 {
            self.raise(MDAC, cx);
        }
    }

    fn read_of_machine(&mut self, at: u32, n: u32, cx: &mut Cx<'_, '_>) -> u32 {
        let first = Self::first_of(n);
        match at {
            CTRL | CTRL_DUP => self.s.regs.get(CTRL),
            STATUS | FRTIMER => self.read_register(at, cx),
            V2PMAILBOX => {
                let was = self.s.regs.get(at + 4 * n);
                // These are seen once.
                self.s.regs.turn(at + 4 * n, PF_SAID | PF_ANSWERED | PF_DID, 0);
                was
            }
            EICR | EIMS | EIAC | EIAM => self.s.regs.get(at) >> first & 7,
            0x1680..=0x1688 => self.s.regs.get(at + 4 * first),
            IVAR => {
                let all = self.s.regs.get(IVAR + 4 * n);
                // Each byte says which of its own three.
                (0..4).fold(0, |out, k| {
                    let b = all >> (8 * k) & 0xff;
                    out | if b & 0x80 != 0 { 0x80 | (b & 0x1f).saturating_sub(first) & 3 } else { 0 } << (8 * k)
                })
            }
            IVAR_MISC => self.s.mailboxes[n as usize].into(),
            _ => of_machine(at, n).map_or(0, |at| self.s.regs.get(at)),
        }
    }
    fn write_of_machine(&mut self, at: u32, n: u32, value: u32, cx: &mut Cx<'_, '_>) {
        let first = Self::first_of(n);
        match at {
            CTRL | CTRL_DUP if value & CTRL_RST != 0 => self.reset_machine(n, cx),
            V2PMAILBOX => {
                if value & ITS == 0 {
                    self.hold(n, ITS, 0);
                } else if !self.s.regs.has(V2PMAILBOX + 4 * n, OURS) {
                    self.hold(n, 0, ITS);
                }
                let what = if value & ASKS != 0 { 1 << n } else { 0 } | if value & ANSWERS != 0 { 0x1_0000 << n } else { 0 };
                if what != 0 {
                    self.told_by_machine(what, cx);
                }
            }
            EICR | EICS | EIMS | EIMC => self.vectors(at, (value & 7) << first, cx),
            EIAC | EIAM => self.s.regs.turn(at, 7 << first, (value & 7) << first),
            0x1680..=0x1688 => self.s.regs.set(at + 4 * first, value & 0x7fff),
            IVAR => {
                let all = (0..4).fold(0, |out, k| {
                    let b = value >> (8 * k) & 0xff;
                    out | if b & 0x80 != 0 { 0x80 | (first + (b & 3).min(2)) } else { 0 } << (8 * k)
                });
                self.s.regs.set(IVAR + 4 * n, all);
            }
            IVAR_MISC => self.s.mailboxes[n as usize] = value as u8 & 0x83,
            _ => {
                // Its counters are only to be looked at.
                if let Some(at) = of_machine(at, n).filter(|at| *at < OF_MACHINES) {
                    self.write_register(at, value, cx);
                }
            }
        }
    }

    /// The end of each call: what follows from what is now in the registers.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.listens(cx);
        self.s.wire.listen(listens, Takes::default(), cx);
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.s.high);
        cx.wake(AGREES, self.s.agrees);
        cx.wake(GOES_ON, self.s.goes_on);
        for (n, at) in self.s.windows.iter().enumerate() {
            cx.wake(WINDOWS + n as u16, *at);
        }
    }
}

/// The most descriptors of a packet.
const MOST_PIECES: u32 = 64;
/// Of the order of a descriptor: it is the last one, it is told, it has a tag, and it is to be cut.
const LAST: u32 = 1 << 24;
const TELL: u32 = 1 << 27;
const NEW: u32 = 1 << 29;
const TAGGED: u32 = 1 << 30;
const CUT: u32 = 1 << 31;
const STAMPED: u32 = 1 << 19;
/// Of an old one: it has a sum to be done.
const OLD_SUM: u32 = 1 << 26;
/// Of its state.
const SUM_IP: u32 = 1 << 8;
const SUM_CARRIED: u32 = 1 << 9;

struct Whole {
    bytes: Vec<u8>,
    order: u32,
    state: u32,
    context: Context,
}
#[derive(Default)]
struct Found {
    next: u32,
    tell: Vec<u32>,
    packet: Option<Whole>,
}

/// A packet whose last descriptor is an old one, which says by itself where its sum goes, from where on it is, and the tag.
fn old(mut bytes: Vec<u8>, order: u32, state: u32) -> Whole {
    let (start, at) = ((state >> 8 & 0xff) as usize, (order >> 16 & 0xff) as usize);
    if order & OLD_SUM != 0 && start < bytes.len() && at + 2 <= bytes.len() {
        let sum = sum::end(sum::add(0, &bytes[start..]));
        bytes[at..at + 2].copy_from_slice(&sum.to_be_bytes());
    }
    Whole { bytes, order: order & TAGGED, state: 0, context: Context { tag: (state >> 16) as u16, ..Context::default() } }
}

impl Sending {
    fn check(&self) -> bool {
        self.half.len() <= MOST
    }
    /// Goes on from the head up to the end of the first packet, or up to the tail.
    fn round(&mut self, ring: &Ring, memory: &Memory) -> Found {
        let mut out = Found { next: ring.head, ..Found::default() };
        for _ in 0..ring.left() {
            let mut d = [0; 16];
            let _ = memory.read(ring.at(out.next), &mut d);
            let at = Order::Little.number(&d[..8]);
            let [first, order, state] = [0, 8, 12].map(|n| u32::from_le_bytes([d[n], d[n + 1], d[n + 2], d[n + 3]]));
            if order & TELL != 0 {
                out.tell.push(out.next);
            }
            out.next = ring.after(out.next);
            match (order & NEW != 0, order >> 20 & 15) {
                (true, 2) => {
                    self.contexts[state as usize >> 4 & 1] = Context { ip: first as u16 & 0x1ff, mac: (first >> 9 & 0x7f) as u8, tag: (first >> 16) as u16, kind: (order >> 11 & 3) as u8, size: (state >> 16) as u16 };
                    continue;
                }
                (true, 3) | (false, _) => {}
                // Those of no kind only end.
                _ => {
                    self.half = Vec::new();
                    self.first = None;
                    self.skips = false;
                    continue;
                }
            }
            let (order_first, state_first) = *self.first.get_or_insert((order, state));
            let (from, len) = (self.half.len(), (order & 0xffff) as usize);
            if !self.skips {
                self.skips = from + len > MOST;
                if !self.skips {
                    self.half.resize(from + len, 0);
                    self.skips = memory.read(at, &mut self.half[from..]).is_err();
                }
                if self.skips {
                    self.half = Vec::new();
                }
            }
            if order & LAST == 0 {
                continue;
            }
            let bytes = std::mem::take(&mut self.half);
            self.first = None;
            if !std::mem::take(&mut self.skips) {
                out.packet = Some(if order & NEW == 0 { old(bytes, order, state) } else { Whole { bytes, order: order_first, state: state_first, context: self.contexts[state_first as usize >> 4 & 1] } });
            }
            return out;
        }
        out
    }
}

impl Function for Igb {
    const NAME: &'static str = "igb";
    type Setup = Setup;
    type State = IgbState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" },
        Opt { name: "x-pcie-flr-init", kind: "yes", about: "each of its functions can be reset by itself" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { mac: address_of(options)?, resets: options.yes("x-pcie-flr-init")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let s = setup.begin(Wire::default());
        Ok(Igb { setup, s, writes: Later::default() })
    }
    fn about(&self, _: &Seat) -> About {
        let errors = |device: bool| {
            let (mut errors, mut masks) = (vec![0; 0x3c], vec![0; 0x3c]);
            for (at, value, mask) in [(4, 0, 0x003f_f030u32), (8, 0x0006_2030u32, 0x003f_f030), (0x10, 0x2000, 0x31c1)] {
                if device {
                    errors[at..at + 4].copy_from_slice(&value.to_le_bytes());
                    masks[at..at + 4].copy_from_slice(&mask.to_le_bytes());
                }
            }
            Extended { id: 1, version: 2, at: 0x100, bytes: errors, mask: masks, clears: Vec::new() }
        };
        let other_ways = || Extended { id: 0x0e, version: 1, at: 0x150, bytes: vec![0; 4], mask: Vec::new(), clears: Vec::new() };
        let express = Cap::Express { at: Some(0xa0), version: 2, resets: self.setup.resets, link: 0 };
        let table = |wide| Bar { number: 3, wide, size: 0x4000, parts: Vec::new() };
        let registers = |name| Area::new(name, SPACE.into()).works(Size::Four, Size::Four);
        let virtual_one = About {
            vendor: 0x8086,
            device: 0x10ca,
            revision: 1,
            class: 0x02_00_00,
            express: true,
            bars: vec![Bar::new(0, Wide::Prefetch64, Area::new("igbvf-mmio", 0x4000).works(Size::Four, Size::Four)), table(Wide::Prefetch64)],
            caps: vec![express.clone(), Cap::Msix { at: Some(0x70), count: 3, table: (3, 0), pending: (3, 0x2000) }],
            extended: vec![errors(false), other_ways()],
            ..About::default()
        };
        About {
            vendor: 0x8086,
            device: 0x10c9,
            revision: 1,
            class: 0x02_00_00,
            pin: Some(0),
            express: true,
            bars: vec![
                Bar::new(0, Wide::Memory, registers("igb-mmio")),
                Bar::new(1, Wide::Memory, Area::new("igb-flash", SPACE.into())),
                Bar::new(2, Wide::Ports, Area::new("igb-io", 32).works(Size::Four, Size::Four)),
                table(Wide::Memory64),
            ],
            caps: vec![
                express,
                Cap::Msix { at: Some(0x70), count: 10, table: (3, 0), pending: (3, 0x2000) },
                Cap::Msi { at: Some(0x50), count: 1, wide: true, masks: true },
                Cap::Power { at: Some(0x40) },
            ],
            extended: vec![errors(true), other_ways()],
            virtuals: Some(Virtuals { at: 0x160, count: 8, offset: 0x80, stride: 2, device: 0x10ca, about: Box::new(virtual_one) }),
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut IgbState {
        &mut self.s
    }
    fn check(&self, s: &IgbState) -> Result<(), Refused> {
        if !s.regs.check() || !s.sending.iter().all(Sending::check) || usize::from(s.turn) >= QUEUES || s.on > 8 {
            return Err(Refused::new("the registers of the card are not as many as they are"));
        }
        s.wire.check()
    }

    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = self.setup.begin(wire);
        self.say(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (0, at) => at as u32,
            (1, _) => return 0,
            (_, 0) => return self.s.port.into(),
            (_, 4) => self.s.port,
            _ => return 0,
        };
        let value = self.read_register(known(at), cx);
        self.say(cx);
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let at = match (place.area, place.at) {
            (0, at) => at as u32,
            (1, _) => return,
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
        if timer == AGREES {
            self.s.agrees = None;
            if self.s.wire.is_up() {
                phy::agreed(&mut self.s.phy);
                self.set_link(true, cx);
            }
        } else if timer != GOES_ON {
            if let Some(w) = self.s.windows.get_mut(usize::from(timer - WINDOWS)) {
                *w = None;
            }
            self.notify(cx);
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
        if at < 8 || (0x50..0x80).contains(&at) {
            self.notify(cx);
            self.end(cx);
        }
    }

    fn virtuals(&mut self, on: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let had = u32::from(self.s.on);
        self.s.on = on.min(8) as u8;
        for n in 0..had.max(self.s.on.into()) {
            self.reset_machine(n, cx);
        }
        self.end(cx);
    }
    fn virtual_read(&mut self, n: u16, place: Place, _: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.writes.begin();
        if place.area != 0 || n >= self.s.on.into() {
            return 0;
        }
        self.read_of_machine(place.at as u32, n.into(), cx).into()
    }
    fn virtual_write(&mut self, n: u16, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if place.area == 0 && n < self.s.on.into() {
            self.write_of_machine(place.at as u32, n.into(), value as u32, cx);
            self.end(cx);
        }
    }
    fn virtual_configured(&mut self, _: u16, _: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        self.notify(cx);
        self.end(cx);
    }
    fn virtual_reset(&mut self, n: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if n < self.s.on.into() {
            self.reset_machine(n.into(), cx);
        }
        self.end(cx);
    }
}
