// From: hw/net/rtl8139.c
// Public: Realtek, "RTL8139C+ Fast Ethernet Controller" data sheet; "RTL8139D(L)" data sheet
//
// Release 10.0.16 of QEMU.
//
// QEMU RTL8139 emulation
//
// Copyright (c) 2006 Igor Kovalenko
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//
// Modifications:
//  2006-Jan-28  Mark Malakanov :   TSAD and CSCR implementation (for Windows driver)
//
//  2006-Apr-28  Juergen Lock   :   EEPROM emulation changes for FreeBSD driver
//                                  HW revision ID changes for FreeBSD driver
//
//  2006-Jul-01  Igor Kovalenko :   Implemented loopback mode for FreeBSD driver
//                                  Corrected packet transfer reassembly routine for 8139C+ mode
//                                  Rearranged debugging print statements
//                                  Implemented PCI timer interrupt (disabled by default)
//                                  Implemented Tally Counters, increased VM load/save version
//                                  Implemented IP/TCP/UDP checksum task offloading
//
//  2006-Jul-04  Igor Kovalenko :   Implemented TCP segmentation offloading
//                                  Fixed MTU=1500 for produced ethernet frames
//
//  2006-Jul-09  Igor Kovalenko :   Fixed TCP header length calculation while processing
//                                  segmentation offloading
//                                  Removed slirp.h dependency
//                                  Added rx/tx buffer reset when enabling rx/tx operation
//
//  2010-Feb-04  Frediano Ziglio:   Rewrote timer support using QEMU timer only
//                                  when strictly needed (required for
//                                  Darwin)
//  2011-Mar-22  Benjamin Poirier:  Implemented VLAN offloading
//! Realtek's RTL8139C+, in its two ways: that of the first ones, with four places for what goes out and a ring of bytes for what comes, and that of the C+, with rings of descriptors.
//!
//! What is not as in the original: a packet for which there is no room waits also in the way of the C+; one may come in several pieces there; the four that go out are done when they have gone, and all that are ready go; and any register can be read by
//! bytes, by words or by longs.
use crate::eeprom::Serial;
use crate::later::Later;
use crate::wire::{News, Wire, address_of};
use oxhive_engine_base::*;
use oxhive_engine_net::heads::{self, Carried, Heads, Ip};
use oxhive_engine_net::{cut, sum};
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};
use std::sync::Arc;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Rtl8139>>();

state! {
    pub struct RtlState: "rtl8139", version 1 {
        address: [u8; 6],
        groups: [u8; 8],
        /// The four of the old way: their state, and where they are. In the C+ they are other registers.
        states: [u32; 4],
        places: [u32; 4],
        /// The ring of bytes: where it is, up to where the guest has read, and where the next one goes.
        ring: u32,
        read: u32,
        at: u32,
        happened: u16,
        wanted: u16,
        sends: u32,
        receives: u32,
        missed: u32,
        key: u8,
        /// The registers `CONFIG0`, 1, 3, 4 and 5.
        config: [u8; 5],
        stopped: bool,
        command: u8,
        several: u16,
        phy: u16,
        phy_state: u16,
        offers: u16,
        expansion: u16,
        plus: u16,
        /// The guest has written the register of the C+.
        is_plus: bool,
        threshold: u8,
        /// Whose turn it is of the four, and of the rings of descriptors.
        turn: u8,
        next_in: u16,
        next_out: u16,
        descriptors: [u32; 2],
        /// It has not yet found the end of what goes out in the ring.
        more: bool,
        /// Its counter is 0 at `counts_from`, and it interrupts when it is `counts_to`.
        counts_from: Ns,
        counts_to: u32,
        rings: Option<Ns>,
        /// There was no room for the first of those that wait, and that was said. In the old way, until the guest has read more than this.
        short: Option<u32>,
        looks: Option<Ns>,
        counters: [u64; 13],
        words: [u16; 64],
        serial: Serial,
        wire: Wire,
    }
}

pub struct Rtl8139 {
    mac: [u8; 6],
    s: RtlState,
    writes: Later,
    /// How many descriptors were used in this call: of those that come, and of those that go.
    used: [usize; 2],
}

#[rustfmt::skip]
mod bits {
    /// The command.
    pub const RESET: u8 = 0x10;
    pub const RECEIVES: u8 = 0x08;
    pub const SENDS: u8 = 0x04;
    pub const EMPTY: u8 = 0x01;
    /// That of the C+.
    pub const PLUS_SENDS: u16 = 0x0001;
    pub const PLUS_RECEIVES: u16 = 0x0002;
    pub const TAKES_TAGS: u16 = 0x0040;

    /// What happens.
    pub const RING: u16 = 0x4000;
    pub const CABLE: u16 = 0x20;
    pub const OVERFLOW: u16 = 0x10;
    pub const WENT: u16 = 0x04;
    pub const CAME: u16 = 0x01;

    /// The state of one of the four.
    pub const DONE: u32 = 0x2000;
    pub const UNDERRUN: u32 = 0x4000;
    pub const GOOD: u32 = 0x8000;
    pub const ABORTED: u32 = 0x4000_0000;

    /// How a packet came.
    pub const GROUP: u16 = 0x8000;
    pub const MINE: u16 = 0x4000;
    pub const EVERYONE: u16 = 0x2000;

    /// Which ones it receives.
    pub const ALL: u32 = 0x01;
    pub const TO_ME: u32 = 0x02;
    pub const TO_GROUPS: u32 = 0x04;
    pub const TO_EVERYONE: u32 = 0x08;
    pub const NO_WRAP: u32 = 0x80;
    /// What goes out comes back.
    pub const LOOP: u32 = 3 << 17;

    /// Of a descriptor.
    pub const OWN: u32 = 1 << 31;
    pub const LAST: u32 = 1 << 30;
    pub const BEGINS: u32 = 1 << 29;
    pub const ENDS: u32 = 1 << 28;
    pub const CUT: u32 = 1 << 27;
    pub const SUM_IP: u32 = 1 << 18;
    pub const SUM_UDP: u32 = 1 << 17;
    pub const SUM_TCP: u32 = 1 << 16;
    /// In its second word: the packet has a tag, or wants one.
    pub const TAGGED: u32 = 1 << 16;
    pub const TAG_IT: u32 = 1 << 17;
}
use bits::*;

/// Which counter each one is, in the order in which the guest sees them.
const SENT: usize = 0;
const RECEIVED: usize = 1;
const NOT_RECEIVED: usize = 3;
const FOR_ME: usize = 8;
const FOR_ALL: usize = 9;
const FOR_GROUP: usize = 10;
/// And how many bytes each one has there.
const WIDTHS: [usize; 13] = [8, 8, 8, 4, 2, 2, 4, 4, 8, 8, 4, 2, 2];

/// A ring of descriptors has no more.
const MOST: usize = 64;
/// The longest packet that comes. The ring of bytes has 8 KiB at least.
const LONGEST: usize = 4088;
/// The longest that goes out before it is cut.
const WHOLE: usize = 0xffff;
/// What its clock takes.
const TICK: u64 = 30;
/// How often it looks whether the guest has made room, when nothing else would tell it.
const LOOK: u64 = 500_000;

const RINGS: u16 = 0;
const LOOKS: u16 = 1;

impl Rtl8139 {
    fn begin(mac: &[u8; 6], wire: Wire) -> RtlState {
        let mut words = [0; 64];
        (words[0], words[1], words[2]) = (0x8129, 0x10ec, 0x8139);
        for (w, two) in words[7..].iter_mut().zip(mac.as_chunks::<2>().0) {
            *w = u16::from_le_bytes(*two);
        }
        let mut s = RtlState {
            address: *mac,
            groups: [0; 8],
            states: [DONE; 4],
            places: [0; 4],
            ring: 0,
            read: 0,
            at: 0,
            happened: 0,
            wanted: 0,
            sends: 0x7480_0000,
            receives: 0,
            missed: 0,
            key: 0,
            config: [0, 0x0c, 1, 0, 0],
            stopped: false,
            command: 0,
            several: 0,
            phy: 0x1000,
            phy_state: 0,
            offers: 0,
            expansion: 0,
            plus: 0,
            is_plus: false,
            threshold: 0,
            turn: 0,
            next_in: 0,
            next_out: 0,
            descriptors: [0; 2],
            more: false,
            counts_from: Ns(0),
            counts_to: 0,
            rings: None,
            short: None,
            looks: None,
            counters: [0; 13],
            words,
            serial: Serial::default(),
            wire,
        };
        s.reset_phy();
        s
    }
    /// What the guest does by its registers.
    fn restart(&mut self, cx: &mut Cx<'_, '_>) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.forget_sent(cx);
        wire.held.clear();
        // Its addresses and how it is set up stay as they are.
        let RtlState { serial, address, groups, config, .. } = self.s;
        self.s = RtlState { serial, address, groups, config, ..Rtl8139::begin(&self.mac, wire) };
    }

    fn size(&self) -> u32 {
        8192 << (self.s.receives >> 11 & 3)
    }
    fn is_ring(&self) -> bool {
        self.s.plus & PLUS_RECEIVES != 0
    }
    fn receives(&self) -> bool {
        let s = &self.s;
        // Some guests turn it on before they say where the ring is.
        !s.stopped && s.command & RECEIVES != 0 && (!self.is_ring() || s.descriptors != [0; 2])
    }

    /// How a packet comes, if it comes.
    fn is_for_us(&mut self, p: &[u8]) -> Option<u16> {
        let to = p.first_chunk::<6>()?;
        let s = &mut self.s;
        let (kind, wanted, counter) = if *to == [0xff; 6] {
            (EVERYONE, s.receives & TO_EVERYONE != 0, FOR_ALL)
        } else if to[0] & 1 == 1 {
            let n = sum::crc_high(to) >> 26;
            (GROUP, s.receives & TO_GROUPS != 0 && s.groups[n as usize >> 3] >> (n & 7) & 1 == 1, FOR_GROUP)
        } else if *to == s.address {
            (MINE, s.receives & TO_ME != 0, FOR_ME)
        } else {
            (0, false, NOT_RECEIVED)
        };
        if !wanted && s.receives & ALL == 0 {
            s.counters[NOT_RECEIVED] += 1;
            return None;
        }
        if kind != 0 {
            s.counters[counter] += 1;
        }
        Some(kind)
    }
    /// Gives a packet to the guest. False if there is no room for it yet.
    fn receive(&mut self, p: &Arc<[u8]>, cx: &mut Cx<'_, '_>) -> bool {
        if p.len() > LONGEST {
            return true;
        }
        let before = self.s.counters;
        let Some(kind) = self.is_for_us(p) else { return true };
        let done = if self.is_ring() { self.receive_in_pieces(p, kind, cx) } else { self.receive_in_ring(p, kind, cx) };
        if done {
            self.s.counters[RECEIVED] += 1;
            self.s.happened |= CAME;
        } else {
            // It is counted when it comes in.
            self.s.counters = before;
            if self.s.short.is_none() {
                self.s.happened |= OVERFLOW;
            }
            self.s.short = Some(self.s.read);
        }
        done
    }
    fn receive_in_ring(&mut self, p: &[u8], kind: u16, cx: &mut Cx<'_, '_>) -> bool {
        if cx.memory().is_err() {
            return false;
        }
        let size = self.size();
        let needs = (p.len() as u32 + 8).next_multiple_of(4);
        // When it is empty all of it is free. It never gets full, because that would look the same.
        let free = (size + self.s.read - self.s.at) % size;
        if free != 0 && needs >= free {
            return false;
        }
        let head = u32::from(kind) | 1 | (p.len() as u32 + 4) << 16;
        let all: Arc<[u8]> = [&head.to_le_bytes(), p, &(!sum::crc(p)).to_le_bytes()].concat().into();
        let (ring, at) = (u64::from(self.s.ring), self.s.at as usize);
        let before = size as usize - at;
        if all.len() <= before || size < 65536 && self.s.receives & NO_WRAP != 0 {
            // The guest left place after the end.
            self.writes.part(ring + at as u64, &all, 0, all.len());
        } else {
            self.writes.part(ring + at as u64, &all, 0, before);
            self.writes.part(ring, &all, before, all.len());
        }
        self.s.at = (self.s.at + needs) % size;
        true
    }
    fn receive_in_pieces(&mut self, p: &Arc<[u8]>, kind: u16, cx: &mut Cx<'_, '_>) -> bool {
        let Ok(memory) = cx.memory() else { return false };
        let tag = (self.s.plus & TAKES_TAGS != 0 && p.len() >= 18 && heads::word(p, 12) == heads::TAG).then(|| [p[14], p[15]]);
        let bytes = if tag.is_some() { [&p[..12], &p[16..]].concat().into() } else { p.clone() };
        let len = bytes.len() + 4;
        let (mut all, mut room, mut next) = (Vec::new(), 0, self.s.next_in);
        while room < len {
            if self.used[0] + all.len() >= MOST {
                // With all that there can be there is no room: it will never go in.
                return all.len() >= MOST;
            }
            let Some(d) = Piece::load(self.s.descriptors, next, memory) else { return false };
            room += d.size(0x1fff);
            next = d.after(next);
            all.push(d);
        }
        self.used[0] += all.len();
        self.s.next_in = next;
        let (mut from, count) = (0, all.len());
        for (n, d) in all.iter().enumerate() {
            let end = (from + d.size(0x1fff)).min(len);
            self.writes.part(d.to, &bytes, from.min(bytes.len()), end.min(bytes.len()));
            if end > bytes.len() {
                let first = from.max(bytes.len());
                let crc = (!sum::crc(p)).to_le_bytes();
                self.writes.small(d.to.wrapping_add((first - from) as u64), &crc[first - bytes.len()..end - bytes.len()]);
            }
            from = end;
            let mut state = d.state & LAST;
            state |= if n == 0 { BEGINS } else { 0 };
            state |= if n + 1 == count {
                let kind = if kind & GROUP != 0 { 1 << 26 } else { 0 } | if kind & MINE != 0 { 1 << 25 } else { 0 } | if kind & EVERYONE != 0 { 1 << 24 } else { 0 };
                ENDS | kind | len as u32
            } else {
                d.state & 0x1fff
            };
            // The tag goes with its highest byte first.
            let other = tag.map_or(0, |t| TAGGED | u32::from(u16::from_le_bytes(t)));
            self.writes.long(d.at + 4, other);
            self.writes.long(d.at, state);
        }
        true
    }
    /// Those that wait, while there is room.
    fn take(&mut self, cx: &mut Cx<'_, '_>) {
        let still = !self.is_ring() && self.s.short == Some(self.s.read);
        if self.s.wire.held.is_empty() || !self.receives() || still {
            return;
        }
        let all = std::mem::take(&mut self.s.wire.held);
        let n = all.iter().position(|p| !self.receive(&p.bytes, cx)).unwrap_or(all.len());
        if n == all.len() {
            self.s.short = None;
        }
        self.s.wire.held = all;
        self.s.wire.held.drain(..n);
    }

    fn send(&mut self, cx: &mut Cx<'_, '_>) {
        if self.s.command & SENDS == 0 {
            return;
        }
        if self.s.is_plus && self.s.plus & PLUS_SENDS != 0 {
            while self.s.more && !self.s.wire.is_sending() && self.send_pieces(cx) {}
            return;
        }
        // Each one that does not go is done at once, so there are four at most.
        while !self.s.is_plus && !self.s.wire.is_sending() && self.s.states[usize::from(self.s.turn)] & DONE == 0 {
            let n = usize::from(self.s.turn);
            let mut bytes = vec![0; (self.s.states[n] & 0x1fff) as usize];
            let Ok(memory) = cx.memory() else { return };
            let read = memory.read(self.s.places[n].into(), &mut bytes);
            if read.is_err() || !self.pass(bytes, Work::default(), cx) {
                self.went();
            }
        }
    }
    /// The one of the four whose turn it is has gone.
    fn went(&mut self) {
        self.s.states[usize::from(self.s.turn)] |= DONE | GOOD;
        self.s.turn = (self.s.turn + 1) % 4;
        self.s.happened |= WENT;
    }
    /// To the cable, or back. False if there is nothing to wait for.
    fn pass(&mut self, bytes: Vec<u8>, work: Work, cx: &mut Cx<'_, '_>) -> bool {
        if bytes.len() < 14 {
            return false;
        }
        if self.s.sends & LOOP == LOOP {
            let mut all = Vec::new();
            cut::done(&bytes, &work, |p| all.push(Arc::<[u8]>::from(p)));
            for p in all {
                if self.receives() {
                    // Without room it is lost: there is no cable where it could wait.
                    self.receive(&p, cx);
                }
            }
            return false;
        }
        let up = self.s.wire.is_up();
        if up {
            self.s.wire.send(Packet { bytes: bytes.into(), work }, cx);
        }
        up
    }
    /// One packet of the ring of the C+. False if there are no more for now.
    fn send_pieces(&mut self, cx: &mut Cx<'_, '_>) -> bool {
        let Ok(memory) = cx.memory() else { return false };
        let ring = [self.s.places[0], self.s.places[1]];
        let (mut all, mut next, mut bytes, mut fits) = (Vec::<Piece>::new(), self.s.next_out, Vec::new(), true);
        while all.last().is_none_or(|d| d.state & ENDS == 0) {
            if self.used[1] + all.len() >= MOST {
                if all.len() < MOST {
                    // The rest of it in another call: it looks again.
                    return false;
                }
                fits = false;
                break;
            }
            let Some(d) = Piece::load(ring, next, memory) else {
                // The end, or a packet that is not whole yet.
                self.s.more = false;
                return false;
            };
            if d.state & BEGINS != 0 {
                bytes.clear();
                fits = true;
            }
            let (from, size) = (bytes.len(), d.size(0xffff));
            fits &= from + size <= WHOLE;
            if fits {
                bytes.resize(from + size, 0);
                fits = memory.read(d.to, &mut bytes[from..]).is_ok();
            }
            next = d.after(next) % MOST as u16;
            all.push(d);
        }
        self.used[1] += all.len();
        self.s.next_out = next;
        for d in &all {
            // It is of the guest again, and nothing went wrong.
            self.writes.long(d.at, d.state & !(OWN | 1 << 25 | 1 << 23 | 7 << 20));
        }
        self.s.happened |= WENT;
        if let Some(d) = all.last().filter(|_| fits) {
            self.s.counters[SENT] += 1;
            let work = d.prepare(&mut bytes);
            self.pass(bytes, work, cx);
        }
        true
    }

    fn end(&mut self, cx: &mut Cx<'_, '_>) {
        self.take(cx);
        self.send(cx);
        let listens = self.receives();
        self.s.wire.listen(listens, Takes::default(), cx);
        // In the rings the guest makes room without a word, and one call does not do all of them.
        let waits = listens && self.is_ring() && !self.s.wire.held.is_empty();
        let goes = self.s.more && !self.s.wire.is_sending() && self.s.command & SENDS != 0 && self.s.plus & PLUS_SENDS != 0;
        self.s.looks = if (waits || goes) && cx.memory().is_ok() { self.s.looks.or(Some(cx.now().after(if goes { LOOK / 10 } else { LOOK }))) } else { None };
        // What is said goes out when the call has ended, so after what is written. Nothing may fail after the memory has changed.
        self.say(cx);
        self.writes.end(cx);
    }
    fn say(&self, cx: &mut Cx<'_, '_>) {
        cx.pin(self.s.happened & self.s.wanted != 0);
        cx.wake(RINGS, self.s.rings);
        cx.wake(LOOKS, self.s.looks);
    }
    /// When its counter will be where the guest wants it. It goes around in two minutes.
    fn count(&mut self, now: Ns) {
        const AROUND: u64 = TICK << 32;
        let s = &mut self.s;
        s.counts_from = s.counts_from.after(now.since(s.counts_from) / AROUND * AROUND);
        let to = u64::from(s.counts_to) * TICK;
        s.rings = (to > 0).then(|| s.counts_from.after(if s.counts_from.after(to) <= now { to + AROUND } else { to }));
    }

    /// The 4 bytes that begin there. Reading changes nothing in this card.
    fn long(&self, at: usize, now: Ns) -> u32 {
        let s = &self.s;
        let pair = |low: u16, high: u16| u32::from(low) | u32::from(high) << 16;
        let bytes = |all: &[u8]| all.iter().rev().fold(0, |v, b| v << 8 | u32::from(*b));
        let cable = if s.wire.is_up() { 4 } else { 0 };
        match at {
            0x00 => bytes(&s.address[..4]),
            0x04 => bytes(&s.address[4..]),
            0x08 => bytes(&s.groups[..4]),
            0x0c => bytes(&s.groups[4..]),
            0x10..=0x1c => s.states[(at - 0x10) / 4],
            0x20..=0x2c => s.places[(at - 0x20) / 4],
            0x30 => s.ring,
            0x34 => u32::from(s.command | if s.read == s.at { EMPTY } else { 0 }) << 24,
            // The guest says 16 less than what it has read.
            0x38 => pair((s.read as u16).wrapping_sub(16), s.at as u16),
            0x3c => pair(s.wanted, s.happened),
            0x40 => s.sends,
            0x44 => s.receives,
            0x48 => (now.since(s.counts_from) / TICK) as u32,
            0x4c => s.missed,
            0x50 => {
                let out = s.key & 0xc0 == 0x80 && s.serial.high;
                bytes(&[s.key & !1 | u8::from(out), s.config[0], s.config[1], 0])
            }
            0x54 => s.counts_to,
            // At 100 Mb/s, with a cable or without.
            0x58 => bytes(&[0xd0 | (4 - cable), s.config[2], s.config[3], u8::from(!s.stopped)]),
            0x5c => pair(s.several, 0x20),
            0x60 => {
                let of = |bit: u32| s.states.iter().rev().fold(0, |v, t| v << 1 | u16::from(t & bit != 0));
                pair(of(GOOD) << 12 | of(UNDERRUN) << 8 | of(ABORTED) << 4 | of(DONE), s.phy)
            }
            0x64 => pair(s.phy_state | u16::from(cable), s.offers),
            0x68 => pair(0x05e1, s.expansion),
            0x74 => 0x0340,
            0xd8 => s.config[4].into(),
            0xe0 => s.plus.into(),
            0xe4 => s.descriptors[0],
            0xe8 => s.descriptors[1],
            0xec => s.threshold.into(),
            _ => 0,
        }
    }

    fn write_register(&mut self, at: usize, size: usize, value: u32, cx: &mut Cx<'_, '_>) {
        let s = &mut self.s;
        // The bits of `keep` are not of the guest.
        let mixed = |old: u32, keep: u32| old & keep | value & !keep;
        match (at, size) {
            (0x10..=0x1c, 4) if at.is_multiple_of(4) => {
                let n = (at - 0x10) / 4;
                if s.is_plus {
                    s.states[n] = value;
                    if n == 0 && value & 8 != 0 {
                        s.states[0] &= !8;
                        let all: Vec<u8> = s.counters.iter().zip(WIDTHS).flat_map(|(c, n)| c.to_le_bytes().into_iter().take(n)).collect();
                        let to = u64::from(value & !0x3f) | u64::from(s.states[1]) << 32;
                        self.writes.part(to, &all.into(), 0, 64);
                    }
                } else if !s.wire.is_sending() || n != usize::from(s.turn) {
                    s.states[n] = s.states[n] & 0x00c0_0000 | value & 0x003f_3fff;
                }
            }
            (0x20..=0x2c, 4) if at.is_multiple_of(4) => s.places[(at - 0x20) / 4] = value,
            (0x30, 4) => s.ring = value,
            (0x40, 4) if s.command & SENDS != 0 => s.sends = mixed(s.sends, 0xfcf0_f80f),
            (0x40, 1) if s.command & SENDS != 0 => s.sends = mixed(s.sends, 0xffff_ff0f),
            (0x40, _) => {}
            (0x44, 4) => {
                s.receives = mixed(s.receives, 0xf0fc_0040);
                (s.read, s.at, s.short) = (0, 0, None);
            }
            (0x44, 1) => self.write_register(at, 4, self.s.receives & !0xff | value, cx),
            (0x48, 4) => {
                s.counts_from = cx.now();
                self.count(cx.now());
            }
            (0x4c, 4) => s.missed = 0,
            (0x54, 4) => {
                s.counts_to = value;
                self.count(cx.now());
            }
            (0xe4 | 0xe8, 4) => s.descriptors[(at - 0xe4) / 4] = value,
            (0x38, 2) => s.read = (value + 16) % (8192 << (s.receives >> 11 & 3)),
            (0x3c, 2) => s.wanted = mixed(s.wanted.into(), 0x1e00) as u16,
            (0x3e, 2) => {
                s.happened &= !(value as u16 & !0x1e00);
                self.count(cx.now());
            }
            (0x5c, 2) => s.several = mixed(s.several.into(), 0xf000) as u16,
            (0x62, 2) => {
                if value & 0x8000 != 0 {
                    s.reset_phy();
                }
                // Its speed and that it agrees with the other end are always so.
                s.phy = mixed(s.phy.into(), 0xfdff) as u16;
            }
            (0x64, 2) => s.phy_state = mixed(s.phy_state.into(), 0xff3f) as u16,
            (0x66, 2) => s.offers = value as u16,
            (0x6a, 2) => s.expansion = value as u16,
            (0xe0, 2) => {
                s.is_plus = true;
                s.plus = mixed(s.plus.into(), 0xff84) as u16;
            }
            // One that is wider than its register is several.
            (_, 2 | 4) => {
                let half = size / 2;
                let low = u32::MAX >> (32 - 8 * half);
                self.write_register(at, half, value & low, cx);
                self.write_register(at + half, half, value >> (8 * half) & low, cx);
            }
            (0..=5, _) => s.address[at] = value as u8,
            (8..=15, _) => s.groups[at - 8] = value as u8,
            (0x37, _) => {
                if value as u8 & RESET != 0 {
                    self.restart(cx);
                }
                let s = &mut self.s;
                if value as u8 & RECEIVES != 0 {
                    s.next_in = 0;
                }
                if value as u8 & SENDS != 0 {
                    s.next_out = 0;
                }
                s.command = value as u8 & (RECEIVES | SENDS);
            }
            (0x50, _) => {
                s.key = mixed(s.key.into(), 0x31) as u8;
                let on = value & 0xc0 == 0x80;
                s.serial.set(on && value & 8 != 0, value & 4 != 0, value & 2 != 0, &s.words);
                if value & 0xc0 == 0x40 {
                    // It reads its memory again, and all begins.
                    self.restart(cx);
                }
            }
            (0x51 | 0x52 | 0x59 | 0x5a, _) if s.key & 0xc0 == 0xc0 => {
                let (n, keep) = match at {
                    0x51 => (0, 0xf8),
                    0x52 => (1, 0x0c),
                    0x59 => (2, 0x8f),
                    _ => (3, 0x0a),
                };
                s.config[n] = mixed(s.config[n].into(), keep) as u8;
            }
            (0xd8, _) => s.config[4] = mixed(s.config[4].into(), 0x80) as u8,
            (0x5b, _) => match value as u8 {
                b'R' => s.stopped = false,
                b'H' => s.stopped = true,
                _ => {}
            },
            (0xd9, _) => s.more |= value & 0x40 != 0,
            (0xec, _) => s.threshold = value as u8,
            _ => {}
        }
    }
}

impl RtlState {
    fn reset_phy(&mut self) {
        // It has agreed already, and with all that it can.
        (self.phy_state, self.offers, self.expansion) = (0x7829, 0x05e1, 1);
    }
}

/// A descriptor of the C+ that is of the card.
struct Piece {
    at: u64,
    state: u32,
    tag: u32,
    to: u64,
}
impl Piece {
    fn load(ring: [u32; 2], n: u16, memory: &Memory) -> Option<Piece> {
        let long = |low: u32, high: u32| u64::from(low) | u64::from(high) << 32;
        // They begin at a multiple of 256.
        let at = long(ring[0] & !0xff, ring[1]).checked_add(u64::from(n) * 16)?;
        // Its owner first: the rest is written only before it.
        let state = memory.load_u32(at).ok().filter(|s| s & OWN != 0)?;
        let mut b = [0; 12];
        memory.read(at + 4, &mut b).ok()?;
        let word = |n: usize| u32::from_le_bytes([b[n], b[n + 1], b[n + 2], b[n + 3]]);
        Some(Piece { at, state, tag: word(0), to: long(word(4), word(8)) })
    }
    fn size(&self, most: u32) -> usize {
        (self.state & most) as usize
    }
    /// The next one. Without the mark of the last, one that comes goes on up to a number that no driver has.
    fn after(&self, n: u16) -> u16 {
        if self.state & LAST != 0 { 0 } else { (n + 1) % 1024 }
    }

    /// Does in a packet what its last descriptor asks for: its tag, its sums, or that it goes in several.
    fn prepare(&self, p: &mut Vec<u8>) -> Work {
        if self.tag & TAG_IT != 0 && p.len() >= 14 {
            let [low, high] = (self.tag as u16).to_le_bytes();
            let [a, b] = heads::TAG.to_be_bytes();
            p.splice(12..12, [a, b, low, high]);
        }
        if self.state & (CUT | SUM_IP | SUM_UDP | SUM_TCP) == 0 {
            return Work::default();
        }
        // As in the original, only of IPv4.
        let Some(ip) = Heads::of(p).ip.filter(|ip| ip.ip == Ip::V4) else { return Work::default() };
        if self.state & CUT != 0 {
            let size = (self.state >> 16 & 0x7ff) as u16;
            if ip.carried == Carried::Tcp && size > 0 {
                p.truncate(ip.end);
                return cut::prepare(p, Cutting::Tcp4, size).unwrap_or_default();
            }
            return Work::default();
        }
        if self.state & SUM_IP != 0 {
            sum::put_v4(p, &ip);
        }
        let bit = match ip.carried {
            Carried::Tcp => SUM_TCP,
            Carried::Udp => SUM_UDP,
            _ => 0,
        };
        if self.state & bit != 0 {
            sum::put_carried(p, &ip);
        }
        Work::default()
    }
}

impl Function for Rtl8139 {
    const NAME: &'static str = "rtl8139";
    type Setup = [u8; 6];
    type State = RtlState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" }];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Rtl8139 { mac, s: Rtl8139::begin(&mac, Wire::default()), writes: Later::default(), used: [0; 2] })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x10ec,
            device: 0x8139,
            revision: 0x20,
            class: 0x02_00_00,
            pin: Some(0),
            bars: vec![Bar::new(0, Wide::Ports, Area::new("rtl8139", 0x100)), Bar::new(1, Wide::Memory, Area::new("rtl8139-mem", 0x100))],
            // A list of capabilities that it says elsewhere that it has not.
            begin: vec![(0x34, vec![0xdc])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut RtlState {
        &mut self.s
    }
    fn check(&self, s: &RtlState) -> Result<(), Refused> {
        let size = 8192 << (s.receives >> 11 & 3);
        if s.turn > 3 || s.at >= size || s.read >= size || !s.at.is_multiple_of(4) || s.next_in >= 1024 || usize::from(s.next_out) >= MOST {
            return Err(Refused::new("the rings of the card are not where they can be"));
        }
        s.wire.check()
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.first();
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_, '_>) {
        self.first();
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = Rtl8139::begin(&self.mac, wire);
        self.say(cx);
    }
    /// Both windows are the same.
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_, '_>) -> u64 {
        let at = place.at as usize;
        self.long(at & !3, cx.now()) as u64 >> (8 * (at & 3)) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_, '_>) {
        self.first();
        self.write_register(place.at as usize, size.bytes(), value as u32, cx);
        self.end(cx);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.first();
        if timer == RINGS {
            self.s.happened |= RING;
            self.count(cx.now());
        } else {
            self.s.looks = None;
        }
        self.end(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.first();
        match self.s.wire.answered(ask, answer, cx) {
            News::Went if !self.s.is_plus => self.went(),
            News::Cable(_) => self.s.happened |= CABLE,
            _ => {}
        }
        self.end(cx);
    }
    fn configured(&mut self, at: usize, _: usize, cx: &mut Cx<'_, '_>) {
        self.first();
        if at < 8 {
            self.end(cx);
        }
    }
}
impl Rtl8139 {
    fn first(&mut self) {
        self.writes.begin();
        self.used = [0; 2];
    }
}
