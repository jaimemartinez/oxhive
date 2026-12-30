// From: hw/net/ne2000.c
// Public: National Semiconductor, DP8390D/NS32490D NIC data sheet; Realtek RTL8029AS data sheet
//
// Release 10.0.16 of QEMU.
//
// QEMU NE2000 emulation
//
// Copyright (c) 2003-2004 Fabrice Bellard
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
//! The chip of an NE2000: it has a memory of its own, where packets wait in a ring of pages of 256 bytes, and the guest takes them out by one port, word by word.
//!
//! What is not as in the original, and is as in the data sheets: the address of the card is the one that the guest writes (`PAR`), and not always that of its PROM; a packet is said to be sent when it has gone; with the loop on nothing goes
//! out; a card that only looks (`MON`) keeps nothing; and a reset by its port stops it.
//!
//! **When what comes goes in the ring.** In the wire of this chip a packet takes a millisecond, and its drivers count on that: they read some packets, and only then say that they saw them. One that came in between would be left there until another
//! one came. So the next ones go in only when the guest has said so of those before, or when it has read them all and [`QUIET`] has gone by without its saying it, for those that only look at the ring.
use crate::wire::{Asks, News, Wire};
use oxhive_engine_base::{Answer, Ask, Buffer, Ns, Packet, Refused, Size, Takes, Work, state};
use oxhive_engine_net::sum;

/// Its own memory goes from the first of these to the second. Below it there is only its PROM.
const FROM: usize = 16 << 10;
const END: usize = 48 << 10;
const PROM: usize = 32;
/// The longest packet, with its CRC.
const LONGEST: u32 = 1514 + 4;
/// The most that goes in the ring at once. Drivers take ten without looking up.
const AT_ONCE: usize = 8;
const QUIET: u64 = 1_000_000;

state! {
    pub struct Chip: "ns8390", version 1 {
        pub wire: Wire,
        command: u8,
        /// The ring: the first page, the one after the last, the last that the guest has read and the one where the next packet goes.
        start: u8,
        stop: u8,
        boundary: u8,
        current: u8,
        /// What goes out: its page and its length.
        page: u8,
        length: u16,
        sent: u8,
        /// The way to its memory: how much is left, and where.
        left: u16,
        at: u16,
        came: u8,
        happened: u8,
        wanted: u8,
        data: u8,
        receives: u8,
        sends: u8,
        address: [u8; 6],
        groups: [u8; 8],
        /// When the ring will have been empty for long enough.
        pub quiet: Option<Ns>,
        memory: Buffer,
    }
}

/// Bits of its registers.
#[rustfmt::skip]
mod bits {
    pub const STOP: u8 = 0x01;
    pub const SEND: u8 = 0x04;
    /// To read, and to write.
    pub const MOVE: u8 = 0x18;
    pub const NO_MOVE: u8 = 0x20;

    pub const CAME: u8 = 0x01;
    pub const WENT: u8 = 0x02;
    pub const MOVED: u8 = 0x40;
    pub const RESET: u8 = 0x80;

    pub const ALL: u8 = 0x04;
    pub const GROUPS: u8 = 0x08;
    pub const ANY: u8 = 0x10;
    pub const LOOKS: u8 = 0x20;
}
use bits::*;

impl Chip {
    pub fn new(mac: &[u8; 6], wire: Wire) -> Chip {
        let mut memory = Buffer::new(END);
        if let Some(prom) = memory.piece(0, PROM) {
            // Each byte twice: it is read by words also by those of 8 bits.
            let bytes = mac.iter().chain(&[0; 8]).chain(&[0x57; 2]);
            for (two, b) in prom.as_chunks_mut::<2>().0.iter_mut().zip(bytes) {
                *two = [*b; 2];
            }
        }
        Chip {
            wire,
            command: STOP | NO_MOVE,
            start: 0,
            stop: 0,
            boundary: 0,
            current: 0,
            page: 0,
            length: 0,
            sent: 0,
            left: 0,
            at: 0,
            came: 0,
            happened: RESET,
            wanted: 0,
            data: 0,
            receives: 0,
            sends: 0,
            address: [0; 6],
            groups: [0; 8],
            quiet: None,
            memory,
        }
    }
    pub fn check(&self) -> Result<(), Refused> {
        let page = |p: u8| usize::from(p) << 8 <= END;
        if self.memory.as_slice().len() != END || ![self.start, self.stop, self.boundary, self.current].into_iter().all(page) {
            return Err(Refused::new("the ring of the card is out of its memory"));
        }
        self.wire.check()
    }
    /// Whether it wants to interrupt.
    pub fn is_high(&self) -> bool {
        self.happened & self.wanted & 0x7f != 0
    }

    /// By its port of reset: what it has in its memory stays.
    fn stop_all(&mut self, cx: &mut impl Asks) {
        self.wire.forget_sent(cx);
        self.command = STOP | NO_MOVE;
        self.happened = RESET;
        self.wanted = 0;
        self.left = 0;
    }

    /// Whether the longest packet fits.
    fn has_room(&self) -> bool {
        let page = |p: u8| u32::from(p) << 8;
        let Some(all) = page(self.stop).checked_sub(page(self.start)).filter(|n| *n > 0) else { return false };
        let (at, read) = (page(self.current), page(self.boundary));
        let free = if at < read { read - at } else { all.saturating_sub(at - read) };
        // After it `current` must not be again where the guest has read, because then the ring would look empty.
        free > LONGEST.next_multiple_of(256)
    }
    /// Whether the guest has read all.
    fn is_empty(&self) -> bool {
        let next = if self.boundary.saturating_add(1) >= self.stop { self.start } else { self.boundary + 1 };
        self.current == next || self.current == self.boundary
    }
    fn listens(&self) -> bool {
        self.command & STOP == 0 && self.has_room()
    }
    fn is_for_us(&self, p: &[u8]) -> bool {
        let Some(to) = p.first_chunk::<6>() else { return false };
        if self.receives & ANY != 0 {
            true
        } else if *to == [0xff; 6] {
            self.receives & ALL != 0
        } else if to[0] & 1 == 1 {
            let n = sum::crc_high(to) >> 26;
            self.receives & GROUPS != 0 && self.groups[n as usize >> 3] >> (n & 7) & 1 == 1
        } else {
            *to == self.address
        }
    }
    fn receive(&mut self, p: &[u8]) {
        if self.receives & LOOKS != 0 || !self.is_for_us(p) || p.len() > LONGEST as usize {
            return;
        }
        let (start, stop) = (usize::from(self.start) << 8, usize::from(self.stop) << 8);
        let mut at = usize::from(self.current) << 8;
        if at >= stop {
            at = start;
        }
        // Its header counts, and there is room for its CRC.
        let len = p.len() + 4;
        let mut next = at + (len + 4).next_multiple_of(256);
        if next >= stop {
            next -= stop - start;
        }
        self.came = 1 | if p[0] & 1 == 1 { 0x20 } else { 0 };
        let [low, high] = (len as u16).to_le_bytes();
        if let Some(head) = self.memory.piece(at, 4) {
            head.copy_from_slice(&[self.came, (next >> 8) as u8, low, high]);
        }
        let mut rest = p;
        at += 4;
        // There is room, so it goes around once.
        for _ in 0..2 {
            let (now, later) = rest.split_at(rest.len().min(stop.saturating_sub(at)));
            if let Some(to) = self.memory.piece(at, now.len()) {
                to.copy_from_slice(now);
            }
            (rest, at) = (later, start);
        }
        self.current = (next >> 8) as u8;
        self.happened |= CAME;
    }

    /// Sends what the guest left in its memory.
    fn send(&mut self, cx: &mut impl Asks) {
        // One at a time: the order for another one before this has gone is lost, as in the chip.
        if self.wire.is_sending() {
            return;
        }
        let mut from = usize::from(self.page) << 8;
        if from >= END {
            // Netware 3.11 needs it: its memory is seen again after its end.
            from -= END - FROM;
        }
        let bytes = self.memory.as_slice().get(from..from + usize::from(self.length));
        // With the loop on it goes nowhere.
        match bytes.filter(|b| b.len() >= 14 && self.sends & 6 == 0 && self.wire.is_up()) {
            Some(b) => {
                let packet = Packet { bytes: b.into(), work: Work::default() };
                self.wire.send(packet, cx);
            }
            None => self.went(),
        }
    }
    fn went(&mut self) {
        self.command &= !SEND;
        self.sent = 1;
        self.happened |= WENT;
    }

    /// The end of each call.
    fn end(&mut self, cx: &mut impl Asks) {
        if self.wire.held.is_empty() {
            self.quiet = None;
        } else if self.happened & CAME != 0 {
            if !self.is_empty() {
                self.quiet = None;
            } else if self.quiet.is_none() {
                self.quiet = Some(cx.now().after(QUIET));
            }
        } else {
            self.take();
        }
        self.wire.listen(self.listens(), Takes::default(), cx);
    }
    fn take(&mut self) {
        self.quiet = None;
        if !self.wire.held.is_empty() {
            let all = std::mem::take(&mut self.wire.held);
            let n = all
                .iter()
                .take(AT_ONCE)
                .position(|p| {
                    let room = self.listens();
                    if room {
                        self.receive(&p.bytes);
                    }
                    !room
                })
                .unwrap_or(all.len().min(AT_ONCE));
            self.wire.held = all;
            self.wire.held.drain(..n);
        }
    }
    /// That time has come.
    pub fn due(&mut self, cx: &mut impl Asks) {
        self.take();
        self.end(cx);
    }
    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut impl Asks) {
        if self.wire.answered(ask, answer, cx) == News::Went {
            self.went();
        }
        self.end(cx);
    }

    /// Moves so many bytes by its port, and says how the way goes on.
    fn moved(&mut self, bytes: u16) {
        self.at = self.at.wrapping_add(bytes);
        if self.at == u16::from(self.stop) << 8 {
            self.at = u16::from(self.start) << 8;
        }
        self.left = self.left.saturating_sub(bytes);
        if self.left == 0 {
            self.happened |= MOVED;
        }
    }
    /// Where that is in its memory, if it is there.
    fn place(&self, bytes: usize) -> Option<usize> {
        let at = usize::from(self.at) & if bytes > 1 { !1 } else { !0 };
        let there = at + bytes <= PROM || at >= FROM && at + bytes <= END;
        there.then_some(at)
    }
    /// How many go in one access.
    fn width(&self, size: Size) -> usize {
        if size == Size::Four { 4 } else { 1 + usize::from(self.data & 1) }
    }

    pub fn read(&mut self, at: u64, size: Size, cx: &mut impl Asks) -> u64 {
        match at {
            0..0x10 if size == Size::One => self.register(at as u8).into(),
            0x10 => {
                let n = self.width(size);
                let mut value = [0xff; 8];
                if let Some(at) = self.place(n) {
                    value[..n].copy_from_slice(&self.memory.as_slice()[at..at + n]);
                }
                self.moved(n as u16);
                u64::from_le_bytes(value) & (u64::MAX >> (64 - 8 * n)) & size.mask()
            }
            0x1f if size == Size::One => {
                self.stop_all(cx);
                self.end(cx);
                0
            }
            _ => size.mask(),
        }
    }
    fn register(&self, at: u8) -> u8 {
        match (self.command >> 6, at) {
            (_, 0) => self.command,
            (0, 3) => self.boundary,
            (0, 4) => self.sent,
            (0, 7) => self.happened,
            (0, 8) => self.at as u8,
            (0, 9) => (self.at >> 8) as u8,
            // What an RTL8029 says that it is.
            (0, 10) => 0x50,
            (0, 11) => 0x43,
            (0, 12) => self.came,
            (1, 1..=6) => self.address[usize::from(at) - 1],
            (1, 7) => self.current,
            (1, 8..=15) => self.groups[usize::from(at) - 8],
            (2, 1) => self.start,
            (2, 2) => self.stop,
            // Of the RTL8029: by the pair of wires, with both ways at once.
            (3, 5 | 6) => 0x40,
            _ => 0,
        }
    }
    pub fn write(&mut self, at: u64, size: Size, value: u64, cx: &mut impl Asks) {
        match at {
            0..0x10 if size == Size::One => self.set_register(at as u8, value as u8, cx),
            0x10 if self.left > 0 => {
                let n = self.width(size);
                if let Some(to) = self.place(n).and_then(|at| self.memory.piece(at, n)) {
                    to.copy_from_slice(&value.to_le_bytes()[..n]);
                }
                self.moved(n as u16);
                return;
            }
            _ => return,
        }
        self.end(cx);
    }
    fn set_register(&mut self, at: u8, value: u8, cx: &mut impl Asks) {
        let low = |n: u16| n & 0xff00 | u16::from(value);
        let high = |n: u16| n & 0xff | u16::from(value) << 8;
        // A page that is out of its memory changes nothing.
        let inside = usize::from(value) << 8 < END;
        match (self.command >> 6, at) {
            (_, 0) => {
                self.command = value;
                if self.wire.is_sending() {
                    self.command |= SEND;
                }
                if value & STOP != 0 {
                    self.happened |= RESET;
                    return;
                }
                self.happened &= !RESET;
                if value & MOVE != 0 && self.left == 0 {
                    self.happened |= MOVED;
                }
                if value & SEND != 0 {
                    self.send(cx);
                }
            }
            (0, 1) if usize::from(value) << 8 <= END => self.start = value,
            (0, 2) if usize::from(value) << 8 <= END => self.stop = value,
            (0, 3) if inside => self.boundary = value,
            (0, 4) => self.page = value,
            (0, 5) => self.length = low(self.length),
            (0, 6) => self.length = high(self.length),
            (0, 7) => self.happened &= !(value & 0x7f),
            (0, 8) => self.at = low(self.at),
            (0, 9) => self.at = high(self.at),
            (0, 10) => self.left = low(self.left),
            (0, 11) => self.left = high(self.left),
            (0, 12) => self.receives = value,
            (0, 13) => self.sends = value,
            (0, 14) => self.data = value,
            (0, 15) => self.wanted = value,
            (1, 1..=6) => self.address[usize::from(at) - 1] = value,
            (1, 7) if inside => self.current = value,
            (1, 8..=15) => self.groups[usize::from(at) - 8] = value,
            _ => {}
        }
    }
}
