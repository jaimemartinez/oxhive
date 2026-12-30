// Public: OpenBSD, sys/dev/pci/if_vmxreg.h 1.10 and if_vmx.c 1.97, Copyright (c) 2013 Tsubai Masanari (ISC): the numbers of the interface and what a driver does with them
// Spec: docs/engine-specs/vmxnet3.md
//! The card of VMware, which is no real chip: rings in the memory of the guest, and a turn in each descriptor that says whose it is.
//!
//! A packet that does not fit waits until the guest gives more room, and the address that the guest wrote stays when the card is activated.
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::heads::{self, Carried, Heads, Ip};
use oxhive_engine_net::{MOST, cut, sum};
use oxhive_engine_pci::{About, Bar, Cap, Cx, Extended, Function, Link, Messages, Pci, Seat, Wide};
use std::sync::Arc;

mod ring;
#[cfg(test)]
mod tests;
use ring::{Ring, long, quad};

pub static KIND: Kind = Kind::of::<Pci<Vmxnet3>>();

state! {
    /// A queue of either way: those to send have no second ring.
    #[derive(Copy, Default)]
    pub struct Queue: "vmxnet3 queue", version 1 {
        /// Its part of the shared table.
        at: u64,
        ring: Ring,
        body: Ring,
        done: Ring,
        interrupt: u8,
        counts: [u64; 10],
    }
}
state! {
    pub struct Vmxnet3State: "vmxnet3", version 1 {
        mac: [u8; 6],
        /// What was chosen of the versions.
        versions: [u32; 2],
        low: u32,
        shared: u64,
        order: u32,
        refused: bool,
        active: bool,
        /// Its interrupts, one bit each: something waits to be said, and the guest does not want to hear it.
        waits: u32,
        masked: u32,
        /// The pin is up.
        high: bool,
        /// Sending one masks it.
        masks_itself: bool,
        events: u32,
        event_interrupt: u8,
        windows: bool,
        features: u32,
        modes: u32,
        groups: Vec<[u8; 6]>,
        vlans: [u32; 128],
        sends: Vec<Queue>,
        receives: Vec<Queue>,
        /// The queues where there may be something to send, one bit each, and the one that is next.
        more: u8,
        turn: u8,
        wire: Wire,
        /// When it goes on with what was too much for one time, and when it looks if there is room again.
        goes_on: Option<Ns>,
        looks: Option<Ns>,
        /// The guest knows that there is no room.
        told: bool,
    }
}

pub struct Vmxnet3 {
    mac: [u8; 6],
    s: Vmxnet3State,
    writes: Later,
}

#[rustfmt::skip]
mod names {
    pub const INTERRUPTS: u8 = 25;
    pub const ALL: u32 = (1 << INTERRUPTS) - 1;
    pub const QUEUES: u8 = 8;
    pub const MAGIC: u32 = 0xbabe_fee1;

    pub const DOORS: u16 = 0;
    pub const SEND_DOOR: u64 = 0x600;

    pub const ACTIVATE: u32 = 0xcafe_0000;
    pub const QUIET: u32 = 0xcafe_0001;
    pub const RESET: u32 = 0xcafe_0002;
    pub const MODES: u32 = 0xcafe_0003;
    pub const GROUPS: u32 = 0xcafe_0004;
    pub const VLANS: u32 = 0xcafe_0005;
    pub const FEATURES: u32 = 0xcafe_0009;
    pub const COUNTS: u32 = 0xf00d_0001;

    /// Places in the shared area.
    pub const EVENTS_AT: u64 = 696;
    pub const SHARED: usize = 700;

    pub const SUMS: u32 = 1;
    pub const TAKES_TAGS: u32 = 4;

    pub const OWN: u32 = 1;
    pub const LISTED: u32 = 2;
    pub const BROADCAST: u32 = 4;
    pub const ALL_GROUPS: u32 = 8;
    pub const EVERYTHING: u32 = 16;

    pub const LINK: u32 = 4;

    /// Counts: a packet and its bytes for each kind, and then two.
    pub const CUT: usize = 0;
    pub const SINGLE: usize = 2;
    pub const GROUP: usize = 4;
    pub const TO_ALL: usize = 6;
    pub const BAD: usize = 8;
    pub const NO_ROOM: usize = 8;
    pub const LOST: usize = 9;
}
use names::*;

const AT_A_TIME: u32 = 64;
const REST: u64 = 50_000;
/// With packets that wait it looks so often at the memory of the guest.
const LOOKS: u64 = 1_000_000;

/// The counts of a packet by where it goes.
fn kind(p: &[u8]) -> usize {
    match p.first() {
        Some(b) if b & 1 == 0 => SINGLE,
        _ if p.starts_with(&[0xff; 6]) => TO_ALL,
        _ => GROUP,
    }
}

impl Queue {
    fn count(&mut self, which: usize, packets: u64, bytes: u64) {
        self.counts[which] = self.counts[which].wrapping_add(packets);
        if which < BAD {
            self.counts[which + 1] = self.counts[which + 1].wrapping_add(bytes);
        }
    }
}

/// A piece of a packet that comes: whether it is of the second ring, its place in it, and where and how much.
struct Piece {
    body: bool,
    n: u32,
    to: u64,
    len: usize,
}
enum Room {
    Enough(Vec<Piece>, Queue),
    /// Not now.
    Later,
    Never,
}

impl Vmxnet3 {
    fn begin(mac: &[u8; 6], wire: Wire) -> Vmxnet3State {
        Vmxnet3State {
            mac: *mac,
            versions: [0; 2],
            low: 0,
            shared: 0,
            order: 0,
            refused: false,
            active: false,
            waits: 0,
            masked: ALL,
            high: false,
            masks_itself: false,
            events: 0,
            event_interrupt: 0,
            windows: false,
            features: 0,
            modes: 0,
            groups: Vec::new(),
            vlans: [0; 128],
            sends: Vec::new(),
            receives: Vec::new(),
            more: 0,
            turn: 0,
            wire,
            goes_on: None,
            looks: None,
            told: false,
        }
    }

    /// Something is to be said by that one.
    fn raise(&mut self, n: u8, cx: &mut Cx<'_, '_>) {
        self.s.waits |= 1 << n.min(INTERRUPTS - 1);
        self.say_waiting(cx);
    }
    fn say_waiting(&mut self, cx: &mut Cx<'_, '_>) {
        let how = cx.messages();
        let mut now = self.s.waits & !self.s.masked;
        while now != 0 {
            let n = now.trailing_zeros();
            now &= now - 1;
            self.s.waits &= !(1 << n);
            match how {
                Messages::Msix(count) if n < count => cx.message(n),
                Messages::Msix(_) => {}
                Messages::Msi(_) => cx.message(0),
                Messages::Pin => self.s.high = true,
            }
            if self.s.masks_itself {
                self.s.masked |= 1 << n;
            }
        }
    }
    fn event(&mut self, which: u32, cx: &mut Cx<'_, '_>) {
        self.s.events |= which;
        if self.s.active {
            self.writes.long(self.s.shared.wrapping_add(EVENTS_AT), self.s.events);
            self.raise(self.s.event_interrupt, cx);
        }
    }

    /// The guest has written all that the card has to know. False if something in it cannot be.
    fn activate(&mut self, cx: &mut Cx<'_, '_>) -> bool {
        if self.s.active || self.s.shared == 0 {
            return false;
        }
        let several = matches!(cx.messages(), Messages::Msix(_));
        let Ok(memory) = cx.memory() else { return false };
        let mut b = [0; SHARED];
        if memory.read(self.s.shared, &mut b).is_err() || long(&b, 0) != MAGIC {
            return false;
        }
        let (table, mtu, counts) = (quad(&b, 40), long(&b, 56), [b[62], b[63]]);
        let good = |n: u8| n < if several { INTERRUPTS } else { 1 };
        if counts.iter().any(|n| !(1..=QUEUES).contains(n)) || !(60..=9000).contains(&mtu) || !good(b[82]) {
            return false;
        }
        let mut all = Vec::new();
        for n in 0..counts[0] + counts[1] {
            let at = table.wrapping_add(256 * u64::from(n));
            let mut q = [0; 256];
            if memory.read(at, &mut q).is_err() || !good(q[72]) {
                return false;
            }
            let ring = |at: usize, len: usize, most: u32| Ring::new(quad(&q, at), long(&q, len).min(most));
            let sends = n < counts[0];
            all.push(Queue {
                at,
                ring: ring(16, 56, 4096),
                body: if sends { Ring::default() } else { ring(24, 60, 4096) },
                done: if sends { ring(32, 64, 4096) } else { ring(32, 64, 8192) },
                interrupt: q[72],
                counts: [0; 10],
            });
        }
        let nothing: Arc<[u8]> = vec![0; 8192 * 16].into();
        for (n, q) in all.iter().enumerate() {
            self.writes.part(q.done.base, &nothing, 0, q.done.len as usize * 16);
            if n < counts[0].into() {
                // From how many on it wants to be told.
                self.writes.long(q.at + 4, 1);
            }
        }
        let s = &mut self.s;
        s.receives = all.split_off(counts[0].into());
        s.sends = all;
        (s.masks_itself, s.event_interrupt) = (b[80] != 0, b[82]);
        s.windows = b[12] >> 2 & 15 == 2;
        (s.active, s.more, s.turn, s.told) = (true, 0, 0, false);
        let events = s.events;
        for order in [MODES, GROUPS, VLANS, FEATURES] {
            self.read_again(order, cx);
        }
        // What happened before there was where to say it.
        if events != 0 {
            self.event(events, cx);
        }
        true
    }
    fn quiet(&mut self, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        s.active = false;
        (s.more, s.goes_on, s.looks, s.told) = (0, None, None, false);
        s.wire.held.clear();
        s.wire.forget_sent(cx);
    }
    /// Something of the shared area changed.
    fn read_again(&mut self, order: u32, cx: &mut Cx<'_, '_>) {
        let mut b = [0; SHARED];
        let Ok(memory) = cx.memory() else { return };
        if !self.s.active || memory.read(self.s.shared, &mut b).is_err() {
            return;
        }
        match order {
            MODES => self.s.modes = long(&b, 120),
            VLANS => {
                for (v, b) in self.s.vlans.iter_mut().zip(b[136..648].as_chunks::<4>().0) {
                    *v = u32::from_le_bytes(*b);
                }
            }
            FEATURES => self.s.features = long(&b, 24),
            _ => {
                let mut all = vec![0; usize::from(u16::from_le_bytes([b[124], b[125]]))];
                if memory.read(quad(&b, 128), &mut all).is_ok() {
                    self.s.groups = all.as_chunks::<6>().0.to_vec();
                }
            }
        }
    }
    fn obey(&mut self, order: u32, cx: &mut Cx<'_, '_>) {
        self.s.order = order;
        match order {
            ACTIVATE => self.s.refused = !self.activate(cx),
            QUIET => self.quiet(cx),
            RESET => {
                self.quiet(cx);
                let old = std::mem::replace(&mut self.s, Vmxnet3::begin(&self.mac, Wire::default()));
                (self.s.wire, self.s.mac, self.s.shared, self.s.low, self.s.versions, self.s.order) = (old.wire, old.mac, old.shared, old.low, old.versions, old.order);
            }
            MODES | GROUPS | VLANS | FEATURES => self.read_again(order, cx),
            COUNTS if self.s.active => {
                for q in self.s.sends.iter().chain(&self.s.receives) {
                    for (n, c) in q.counts.iter().enumerate() {
                        self.writes.small(q.at + 88 + 8 * n as u64, &c.to_le_bytes());
                    }
                }
            }
            _ => {}
        }
    }
    /// What it says of the last order.
    fn answer(&self) -> u32 {
        let [a, b, c, d, e, f] = self.mac;
        match self.s.order {
            ACTIVATE => self.s.refused.into(),
            // 1 Gb/s.
            0xf00d_0002 => u32::from(self.s.wire.is_up()) | 1000 << 16,
            0xf00d_0003 => u32::from_le_bytes([a, b, c, d]),
            0xf00d_0004 => u32::from_le_bytes([e, f, 0, 0]),
            0xf00d_0005 => 0x07b0,
            0xf00d_0006 | 0xf00d_0009 => 1,
            _ => 0,
        }
    }

    /// Goes through the queues, until a packet has to be waited for or it has been long enough.
    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        let mut left = AT_A_TIME;
        while self.s.active && self.s.more != 0 && self.s.goes_on.is_none() && !self.s.wire.is_sending() {
            if left == 0 {
                self.s.goes_on = Some(cx.now().after(REST));
                return;
            }
            left -= 1;
            let n = usize::from(self.s.turn & 7);
            self.s.turn = (self.s.turn + 1) & 7;
            if self.s.more >> n & 1 == 0 {
                continue;
            }
            let Ok(memory) = cx.memory() else { return };
            let Some(q) = self.s.sends.get_mut(n) else {
                self.s.more &= !(1 << n);
                continue;
            };
            let Some(goes) = q.ring.packet(memory) else {
                self.s.more &= !(1 << n);
                continue;
            };
            let up = self.s.wire.is_up();
            match &goes.packet {
                Some(p) if p.work.cut.is_some() => q.count(CUT, 1, p.bytes.len() as u64),
                Some(p) if up => q.count(kind(&p.bytes), 1, p.bytes.len() as u64),
                Some(_) => q.count(LOST, 1, 0),
                None => q.count(BAD, 1, 0),
            }
            let (at, turn) = q.done.place();
            q.done.step();
            let interrupt = q.interrupt;
            self.writes.small(at, &[&goes.last.to_le_bytes()[..], &[0; 8]].concat());
            self.writes.long(at.wrapping_add(12), u32::from(turn) << 31);
            self.raise(interrupt, cx);
            if let Some(p) = goes.packet {
                self.s.wire.send(p, cx);
            }
        }
    }

    fn is_for_us(&self, p: &[u8]) -> bool {
        let modes = self.s.modes;
        if modes & EVERYTHING != 0 {
            return true;
        }
        if heads::word(p, 12) == heads::TAG && p.len() >= 16 {
            let id = heads::word(p, 14) & 0xfff;
            if !matches!(id, 0 | 4095) && self.s.vlans[usize::from(id >> 5)] >> (id & 31) & 1 == 0 {
                return false;
            }
        }
        match kind(p) {
            SINGLE => modes & OWN != 0 && p[..6] == self.s.mac,
            TO_ALL => modes & BROADCAST != 0,
            _ => modes & ALL_GROUPS != 0 || modes & LISTED != 0 && self.s.groups.iter().any(|g| *g == p[..6]),
        }
    }
    /// The places for so many bytes, and the queue as it will be then.
    fn room(&self, len: usize, memory: &Memory) -> Room {
        let mut q = self.s.receives[0];
        let (mut from, mut all, mut used) = (0, Vec::new(), [0u32; 2]);
        while from < len {
            let first = all.is_empty() || self.s.windows;
            let mut body = false;
            let mut d = q.ring.buffer(memory);
            if first {
                // Those for the rest that were left before it are not used.
                while d.is_some_and(|d| d.rest) {
                    q.ring.step();
                    used[0] += 1;
                    d = q.ring.buffer(memory);
                }
            } else if !d.is_some_and(|d| d.rest) {
                (body, d) = (true, q.body.buffer(memory));
            }
            let ring = if body { &mut q.body } else { &mut q.ring };
            let n = &mut used[usize::from(body)];
            let Some(d) = d else {
                // A driver leaves one free, so with all the others it has nothing more to give.
                return if *n + 1 >= ring.len { Room::Never } else { Room::Later };
            };
            if body && !d.rest {
                return Room::Never;
            }
            let end = (from + d.len).min(len);
            all.push(Piece { body, n: ring.next, to: d.at, len: end - from });
            from = end;
            ring.step();
            *n += 1;
        }
        Room::Enough(all, q)
    }
    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        self.s.looks = None;
        if self.s.wire.held.is_empty() || !self.s.active || cx.memory().is_err() {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(p, cx)).unwrap_or(all.len());
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
        let waits = !self.s.wire.held.is_empty();
        if waits != self.s.told {
            // The guest rings when it gives room only if this byte says so.
            self.s.told = waits;
            self.writes.byte(self.s.receives[0].at, waits.into());
            self.s.receives[0].count(NO_ROOM, waits.into(), 0);
        }
        self.s.looks = waits.then(|| cx.now().after(LOOKS));
    }
    /// False if there is no room for it now.
    fn receive(&mut self, packet: &Packet, cx: &mut Cx<'_, '_>) -> bool {
        let p = &packet.bytes;
        if p.len() < 14 || p.len() > 16383 || !self.is_for_us(p) {
            return true;
        }
        let tag = (self.s.features & TAKES_TAGS != 0 && p.len() >= 18 && heads::word(p, 12) == heads::TAG).then(|| heads::word(p, 14));
        let bytes: Arc<[u8]> = if tag.is_some() { [&p[..12], &p[16..]].concat().into() } else { p.clone() };
        let Ok(memory) = cx.memory() else { return false };
        let (all, q) = match self.room(bytes.len(), memory) {
            Room::Enough(all, q) => (all, q),
            Room::Later => return false,
            Room::Never => {
                self.s.receives[0].count(LOST, 1, 0);
                return true;
            }
        };
        let known = if self.s.features & SUMS != 0 { looked(packet) } else { None };
        let rings = self.s.receives.len() as u32;
        self.s.receives[0] = q;
        let q = &mut self.s.receives[0];
        let mut from = 0;
        for (n, piece) in all.iter().enumerate() {
            let last = n + 1 == all.len();
            self.writes.part(piece.to, &bytes, from, from + piece.len);
            from += piece.len;
            let unknown = last && known.is_none();
            let first = piece.n | u32::from(last) << 14 | u32::from(n == 0) << 15 | if piece.body { rings } else { 0 } << 16 | u32::from(unknown) << 30;
            let third = piece.len as u32 | tag.filter(|_| last).map_or(0, |t| 1 << 15 | u32::from(t) << 16);
            let (at, turn) = q.done.place();
            q.done.step();
            self.writes.small(at, &[first, 0, third].map(u32::to_le_bytes).concat());
            self.writes.long(at.wrapping_add(12), known.filter(|_| last).unwrap_or(0) | u32::from(turn) << 31);
        }
        q.count(kind(&bytes), 1, bytes.len() as u64);
        let interrupt = q.interrupt;
        self.raise(interrupt, cx);
        true
    }

    /// The end of each call: what follows from what the registers say now.
    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.s.active && cx.memory().is_ok();
        self.s.wire.listen(listens, Takes::default(), cx);
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.s.high);
        cx.wake(0, self.s.goes_on);
        cx.wake(1, self.s.looks);
    }
}

/// What is known of the sums of a packet, as the last word says it. `None` if it has none that is looked at.
fn looked(packet: &Packet) -> Option<u32> {
    let heads = Heads::of(&packet.bytes);
    let ip = heads.ip.as_ref()?;
    let right = sum::Right::of(&packet.bytes, &heads);
    let v4 = ip.ip == Ip::V4;
    let mut all = 1 << 23 | if v4 { 1 << 21 } else { 1 << 20 } | if v4 && right.ip == Some(true) { 1 << 19 } else { 0 };
    if ip.fragment {
        return Some(all | 1 << 22);
    }
    all |= match ip.carried {
        Carried::Tcp => 1 << 18,
        Carried::Udp => 1 << 17,
        _ => return None,
    };
    // Whoever gives it may know already.
    Some(all | if packet.work.good || right.carried == Some(true) { 1 << 16 } else { 0 })
}

/// A packet of the guest with what it wants done to it. `None` if that cannot be.
fn ready(mut bytes: Vec<u8>, second: u32, third: u32) -> Option<Packet> {
    if bytes.len() < 14 || bytes.len() > MOST - 4 {
        return None;
    }
    let (mut head, place) = (third & 0x3ff, second >> 18);
    if third >> 15 & 1 == 1 {
        let [a, b] = heads::TAG.to_be_bytes();
        let [c, d] = ((third >> 16) as u16).to_be_bytes();
        bytes.splice(12..12, [a, b, c, d]);
        head += 4;
    }
    let work = match third >> 10 & 3 {
        0 => Work::default(),
        2 => {
            // The place is of the whole packet, and here it is from where the sum begins.
            let at = place.checked_sub(third & 0x3ff)?;
            ((head + at + 2) as usize <= bytes.len()).then_some(Work { sum: Some((head as u16, at as u16)), ..Work::default() })?
        }
        3 => {
            let kind = match Heads::of_whole(&bytes).ip?.ip {
                Ip::V4 => Cutting::Tcp4,
                _ => Cutting::Tcp6,
            };
            cut::prepare(&mut bytes, kind, place as u16)?
        }
        _ => return None,
    };
    Some(Packet { bytes: bytes.into(), work })
}

impl Function for Vmxnet3 {
    const NAME: &'static str = "vmxnet3";
    type Setup = [u8; 6];
    type State = Vmxnet3State;

    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Vmxnet3 { mac, s: Vmxnet3::begin(&mac, Wire::default()), writes: Later::default() })
    }
    fn about(&self, seat: &Seat) -> About {
        let [a, b, c, d, e, f] = self.mac;
        let express = seat.link != Link::Pci;
        let mut caps = vec![
            Cap::Msix { at: Some(0x9c), count: INTERRUPTS.into(), table: (2, 0), pending: (2, 0x1000) },
            Cap::Msi { at: Some(0x84), count: 1, wide: true, masks: false },
        ];
        if express {
            caps.push(Cap::Express { at: Some(0x48), version: 2, resets: false, link: 0 });
        }
        About {
            vendor: 0x15ad,
            device: 0x07b0,
            revision: 1,
            class: 0x02_00_00,
            subsystem: Some((0x15ad, 0x07b0)),
            pin: Some(0),
            express,
            bars: vec![
                Bar::new(0, Wide::Memory, Area::new("vmxnet3-doors", 0x1000).works(Size::Four, Size::Four)),
                Bar::new(1, Wide::Memory, Area::new("vmxnet3-registers", 0x1000).works(Size::Four, Size::Four)),
                Bar { number: 2, wide: Wide::Memory, size: 0x2000, parts: Vec::new() },
            ],
            caps,
            extended: if express {
                vec![Extended { id: 3, version: 1, at: 0x100, bytes: vec![f, e, d, 0xff, 0xff, c, b, a], mask: Vec::new(), clears: Vec::new() }]
            } else {
                Vec::new()
            },
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut Vmxnet3State {
        &mut self.s
    }
    fn check(&self, s: &Vmxnet3State) -> Result<(), Refused> {
        let queues = |all: &Vec<Queue>| all.len() <= QUEUES.into() && all.iter().all(|q| q.interrupt < INTERRUPTS && q.ring.check(4096) && q.body.check(4096) && q.done.check(8192));
        if !queues(&s.sends) || !queues(&s.receives) || s.active && s.receives.is_empty() || s.event_interrupt >= INTERRUPTS {
            return Err(Refused::new("the queues of the card are not as they can be"));
        }
        if s.groups.len() > 0xffff / 6 {
            return Err(Refused::new("the card has more groups than it can be told of"));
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
        self.s = Vmxnet3::begin(&self.mac, wire);
        self.say(cx);
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx<'_, '_>) -> u64 {
        self.writes.begin();
        let s = &mut self.s;
        let [a, b, c, d, e, f] = s.mac;
        let value = match (place.area, place.at) {
            (DOORS, at) if at < 8 * u64::from(INTERRUPTS) && at.is_multiple_of(8) => s.masked >> (at / 8) & 1,
            (DOORS, _) => 0,
            (_, 0 | 8) => 1,
            (_, 0x10) => s.low,
            (_, 0x18) => (s.shared >> 32) as u32,
            (_, 0x20) => self.answer(),
            (_, 0x28) => u32::from_le_bytes([a, b, c, d]),
            (_, 0x30) => u32::from_le_bytes([e, f, 0, 0]),
            (_, 0x38) => {
                let was = std::mem::take(&mut s.high);
                self.say_waiting(cx);
                self.say(cx);
                was.into()
            }
            _ => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        let (s, value) = (&mut self.s, value as u32);
        let bytes = value.to_le_bytes();
        match (place.area, place.at) {
            (_, at) if !at.is_multiple_of(8) => return,
            (DOORS, at) if at < 8 * u64::from(INTERRUPTS) => {
                let bit = 1 << (at / 8);
                s.masked = if value & 1 == 1 { s.masked | bit } else { s.masked & !bit };
                self.say_waiting(cx);
            }
            (DOORS, at) if (SEND_DOOR..SEND_DOOR + 64).contains(&at) => s.more |= if s.active { 1 << ((at - SEND_DOOR) / 8) } else { 0 },
            (DOORS, _) => {}
            (_, 0) => s.versions[0] = value,
            (_, 8) => s.versions[1] = value,
            (_, 0x10) => {
                s.low = value;
                if value == 0 {
                    s.shared = 0;
                    self.quiet(cx);
                }
            }
            // While it is active it is where it was.
            (_, 0x18) if !s.active => s.shared = u64::from(value) << 32 | u64::from(s.low),
            (_, 0x20) => self.obey(value, cx),
            (_, 0x28) => s.mac[..4].copy_from_slice(&bytes),
            (_, 0x30) => s.mac[4..].copy_from_slice(&bytes[..2]),
            (_, 0x40) => {
                s.events &= !value;
                if s.active {
                    self.writes.long(s.shared.wrapping_add(EVENTS_AT), s.events);
                }
            }
            _ => {}
        }
        self.end(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if timer == 0 {
            self.s.goes_on = None;
        }
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if let News::Cable(_) = self.s.wire.answered(ask, answer, cx) {
            self.event(LINK, cx);
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.writes.begin();
        if at < 8 || (0x84..0xa8).contains(&at) {
            self.say_waiting(cx);
            self.end(cx);
        }
    }
}
