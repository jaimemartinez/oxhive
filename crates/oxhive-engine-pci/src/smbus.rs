// From: hw/i2c/smbus_eeprom.c
// Public: Intel I/O Controller Hub 9 (ICH9) Family datasheet, 316972-004, August 2008, 5.20
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// QEMU SMBus EEPROM device
//
// Copyright (c) 2007 Arastra, Inc.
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
//! The SMBus of the two south bridges, with the eight memories of 256 bytes that there are in it, where a PC has those of its modules: all of zeros.
use oxhive_engine_base::{Area, Buffer, Refused, Size, state};

state! {
    pub struct Smbus: "smbus", version 1 {
        status: u8,
        control: u8,
        command: u8,
        address: u8,
        data: [u8; 2],
        /// The store of 32 bytes; byte by byte, those that have passed.
        store: [u8; 32],
        /// The next place in the store.
        next: u8,
        /// The port of the bytes of a block when there is no store.
        byte: u8,
        mode: u8,
        /// An order that waits until somebody looks at the state.
        waits: bool,
        /// How many bytes has the block that is going byte by byte.
        block: Option<u8>,
        memories: Buffer,
        places: [u8; 8],
    }
}

const BUSY: u8 = 1;
const DONE: u8 = 2;
const ERROR: u8 = 4;
const STOPPED: u8 = 0x10;
const BYTE: u8 = 0x80;

const INTERRUPT: u8 = 1;
const STOP: u8 = 2;
const LAST: u8 = 0x20;
const BEGIN: u8 = 0x40;
/// The block goes through the store.
const STORE: u8 = 2;

const FIRST: u8 = 0x50;

pub(crate) fn area() -> Area {
    Area::new("pm-smbus", 64).works(Size::One, Size::One)
}

impl Smbus {
    pub fn new() -> Smbus {
        Smbus { status: 0, control: 0, command: 0, address: 0, data: [0; 2], store: [0; 32], next: 0, byte: 0, mode: 0, waits: false, block: None, memories: Buffer::new(8 * 256), places: [0; 8] }
    }
    pub fn check(&self) -> Result<(), Refused> {
        if self.memories.as_slice().len() != 8 * 256 || self.next >= 32 || self.block.is_some_and(|n| n == 0 || n > 32) {
            return Err(Refused::new("the SMBus is not as it can be"));
        }
        Ok(())
    }
    /// Whether its interrupt is up.
    pub fn interrupt(&self) -> bool {
        self.control & INTERRUPT != 0 && self.status & !BUSY != 0
    }

    pub fn read(&mut self, at: u64) -> u8 {
        match at {
            0 => {
                let seen = self.status;
                // It is seen busy once, and in that look it is done.
                if std::mem::take(&mut self.waits) {
                    self.carry_out();
                }
                seen
            }
            2 => {
                self.next = 0;
                self.control & 0x1f
            }
            3 => self.command,
            4 => self.address,
            5 | 6 => self.data[at as usize - 5],
            7 if self.mode & STORE != 0 => {
                let at = self.advance();
                self.store[at]
            }
            7 => self.byte,
            0xd => self.mode,
            _ => 0,
        }
    }
    pub fn write(&mut self, at: u64, value: u8) {
        match at {
            0 => {
                let more = self.status & value & BYTE != 0;
                self.status &= !value | BUSY;
                if more {
                    self.next_byte();
                }
            }
            2 => {
                self.control = value & !BEGIN;
                if value & STOP != 0 {
                    self.status = self.status & !BUSY | STOPPED;
                    (self.waits, self.block) = (false, None);
                } else if value & BEGIN != 0 && self.status & BUSY == 0 {
                    self.status |= BUSY;
                    if value & INTERRUPT != 0 {
                        self.carry_out();
                    } else {
                        self.waits = true;
                    }
                }
            }
            3 => self.command = value,
            4 => self.address = value,
            5 | 6 => self.data[at as usize - 5] = value,
            7 if self.mode & STORE != 0 => {
                let at = self.advance();
                self.store[at] = value;
            }
            7 => self.byte = value,
            0xd => self.mode = value & 3,
            _ => {}
        }
    }
    /// With what these memories have, by their number.
    pub fn with(memories: &[(u8, [u8; 256])]) -> Smbus {
        let mut s = Smbus::new();
        for (n, bytes) in memories {
            if let Some(to) = s.memories.piece(usize::from(*n) * 256, 256) {
                to.copy_from_slice(bytes);
            }
        }
        s
    }
    /// Does something in a bus that has only these memories, a bit for each: the others do not answer. It does not say who, that is written by itself.
    pub fn having<T>(&mut self, there: u8, does: impl FnOnce(&mut Smbus) -> T) -> T {
        let said = self.address;
        if self.who().is_some_and(|n| there >> n & 1 == 0) {
            self.address &= 1;
            let out = does(self);
            self.address = said;
            return out;
        }
        does(self)
    }
    fn advance(&mut self) -> usize {
        let at = self.next;
        self.next = (at + 1) % 32;
        at.into()
    }

    fn ends(&mut self, good: bool) {
        self.block = None;
        self.status = self.status & !BUSY | if good { DONE } else { ERROR };
    }
    /// The memory that is spoken to.
    fn who(&self) -> Option<usize> {
        (self.address >> 1).checked_sub(FIRST).filter(|n| *n < 8).map(usize::from)
    }
    /// The next byte of a memory.
    fn take(&mut self, who: usize) -> u8 {
        let at = self.places[who];
        self.places[who] = at.wrapping_add(1);
        self.memories.as_slice().get(who * 256 + usize::from(at)).copied().unwrap_or(0)
    }
    fn give(&mut self, who: usize, bytes: &[u8]) {
        for b in bytes {
            let at = self.places[who];
            if let Some([to]) = self.memories.piece(who * 256 + usize::from(at), 1) {
                *to = *b;
            }
            self.places[who] = at.wrapping_add(1);
        }
    }

    fn carry_out(&mut self) {
        // While there is an error no order is done.
        if self.status & ERROR != 0 {
            self.status &= !BUSY;
            return;
        }
        let Some(who) = self.who() else { return self.ends(false) };
        let (reads, kind) = (self.address & 1 != 0, self.control >> 2 & 7);
        if kind == 1 && reads {
            self.data[0] = self.take(who);
            return self.ends(true);
        }
        if kind != 0 {
            self.places[who] = if kind == 6 { self.data[1] } else { self.command };
        }
        match (kind, reads) {
            (0 | 1, _) => {}
            (2 | 3, true) => {
                for n in 0..usize::from(kind - 1) {
                    self.data[n] = self.take(who);
                }
            }
            (2 | 3, false) => {
                let bytes = self.data;
                self.give(who, &bytes[..usize::from(kind - 1)]);
            }
            (5, _) | (6, _) => return self.begin_block(who, reads || kind == 6, kind == 6),
            _ => return self.ends(false),
        }
        self.ends(true);
    }

    /// A block: it says first how long it is, unless it is of I2C.
    fn begin_block(&mut self, who: usize, reads: bool, plain: bool) {
        self.next = 0;
        let len = match (reads, plain) {
            (true, true) => 32,
            (true, false) => {
                self.data[0] = self.take(who);
                self.data[0]
            }
            (false, _) => self.data[0],
        };
        if len == 0 || len > 32 {
            return self.ends(false);
        }
        if self.mode & STORE != 0 {
            for n in 0..usize::from(len) {
                if reads {
                    self.store[n] = self.take(who);
                }
            }
            if !reads {
                let bytes = self.store;
                self.give(who, &bytes[..usize::from(len)]);
            }
            return self.ends(true);
        }
        self.block = Some(len);
        self.pass_byte(who, reads);
    }
    fn pass_byte(&mut self, who: usize, reads: bool) {
        if reads {
            self.byte = self.take(who);
        }
        let at = self.advance();
        self.store[at] = self.byte;
        self.status |= BYTE;
    }
    /// The guest has done with a byte, and wants the next one.
    fn next_byte(&mut self) {
        let (Some(len), Some(who)) = (self.block, self.who()) else { return };
        let (plain, asked) = (self.control >> 2 & 7 == 6, self.address & 1 != 0);
        let reads = plain || asked;
        // After 32 the place is 0 again.
        let passed = if self.next == 0 { 32 } else { self.next };
        if passed >= len || reads && self.control & LAST != 0 {
            if !reads {
                let bytes = self.store;
                self.give(who, &bytes[..usize::from(len)]);
            }
            return self.ends(true);
        }
        self.pass_byte(who, reads);
    }
}
