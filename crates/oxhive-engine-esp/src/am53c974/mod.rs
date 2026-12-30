// From: hw/scsi/esp-pci.c
// Public: AMD, Am53C974 PCscsi Technical Manual
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2005-2006 Fabrice Bellard
// Copyright (c) 2012 Herve Poussineau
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
//! `am53c974`: the chip in a PCI card, with a part of its own that brings and takes the bytes. `dc390` is the same with a small memory where its BIOS keeps what a person chose.
use crate::chip::{Chip, EspState, Side};
use crate::eeprom::Writable;
use oxhive_engine_base::*;
use oxhive_engine_drives::around::Writes;
use oxhive_engine_drives::scsi;
use oxhive_engine_pci::{About, Bar, Cx, Function, Pci, Seat, Wide};

#[cfg(any(test, feature = "trials"))]
pub(crate) mod knows;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Card<false>>>();

state! {
    pub struct CardState: "am53c974", version 1 {
        esp: EspState,
        d: [u32; 8],
        bus: u32,
        eeprom: Writable,
        words: [u16; 64],
    }
}

// Its registers from 0x40 on.
const ORDER: usize = 0;
const COUNT: usize = 1;
const FROM: usize = 2;
const LEFT: usize = 3;
const NOW: usize = 4;
const STATUS: usize = 5;
const LIST: usize = 6;
const LIST_NOW: usize = 7;

const TO_GUEST: u32 = 0x80;
const SAYS_DONE: u32 = 0x40;
const START: u32 = 3;

const FAILED: u32 = 2;
const ABORTED: u32 = 4;
const DONE: u32 = 8;
const CHIP: u32 = 0x10;
const BLAST: u32 = 0x20;
/// What the guest clears.
const CLEARED: u32 = FAILED | ABORTED | DONE;
/// In the register of the bus: it clears them by writing, and not by reading.
const BY_WRITING: u32 = 1 << 24;

const ID: u8 = 0x12;

fn new_state(set: &[(scsi::Place, scsi::Setup)]) -> CardState {
    let mut d = [0; 8];
    (d[NOW], d[LIST_NOW]) = (u32::MAX, u32::MAX - 2);
    CardState { esp: EspState::new(set), d, bus: 0, eeprom: Writable::default(), words: words() }
}
/// What a card has when nobody has chosen anything.
fn words() -> [u16; 64] {
    let mut b = [0u8; 128];
    for target in b[..32].as_chunks_mut::<2>().0 {
        *target = [0x57, 0];
    }
    // The number of the card, how it goes, and how many commands at once. It says its keys, starts from a CD and serves the BIOS.
    (b[64], b[65], b[67], b[68]) = (7, 0xf, 4, 7);
    let mut words = std::array::from_fn(|n| u16::from_le_bytes([b[2 * n], b[2 * n + 1]]));
    words[63] = words.iter().fold(0x1234u16, |left, w| left.wrapping_sub(*w));
    words
}

/// `TEKRAM`: the one with the small memory.
pub struct Card<const TEKRAM: bool> {
    set: Vec<(scsi::Place, scsi::Setup)>,
    s: CardState,
}

/// The chip sees the memory by the registers of the card.
struct Way<'a, 'b, 'c> {
    cx: &'a mut Cx<'b, 'c>,
    d: &'a mut [u32; 8],
    writes: &'a mut Writes,
}
impl Way<'_, '_, '_> {
    fn pin(&mut self) {
        let done = self.d[ORDER] & SAYS_DONE != 0 && self.d[STATUS] & DONE != 0;
        self.cx.pin(done || self.d[STATUS] & CHIP != 0);
    }
    /// So many of `len`, from there on.
    fn passes(&mut self, len: usize, to_guest: bool) -> Option<(u64, usize)> {
        if (self.d[ORDER] & TO_GUEST != 0) != to_guest {
            return None;
        }
        let at = self.d[NOW];
        let n = self.d[LEFT].min(len as u32);
        self.d[LEFT] -= n;
        self.d[NOW] = at.wrapping_add(n);
        Some((at.into(), n as usize))
    }
}
impl<'b, 'c> Side for Way<'_, 'b, 'c> {
    type Cx = Cx<'b, 'c>;
    const DIRECT: bool = true;
    fn cx(&mut self) -> &mut Cx<'b, 'c> {
        self.cx
    }
    fn irq(&mut self, high: bool) {
        if high {
            self.d[STATUS] |= CHIP;
            // Both are seen at once: a guest that looks between them would think that there is more to come.
            if self.d[ORDER] & 3 == START && self.d[LEFT] == 0 {
                self.d[STATUS] |= DONE;
            }
        } else {
            self.d[STATUS] &= !CHIP;
        }
        self.pin();
    }
    fn drq(&mut self, _: bool) {}
    fn take(&mut self, bytes: &mut [u8]) {
        if let Some((at, n)) = self.passes(bytes.len(), false)
            && self.cx.memory().and_then(|m| m.read(at, &mut bytes[..n])).is_err()
        {
            bytes.fill(0);
            self.d[STATUS] |= FAILED;
        }
    }
    fn give(&mut self, bytes: &[u8]) {
        if let Some((at, n)) = self.passes(bytes.len(), true) {
            self.writes.add(at, &bytes[..n]);
        }
    }
}

impl<const TEKRAM: bool> Card<TEKRAM> {
    fn chip<R>(&mut self, cx: &mut Cx, what: impl FnOnce(&mut Chip<'_, Way<'_, '_, '_>>) -> R) -> R {
        let mut writes = Writes::default();
        let mut way = Way { cx, d: &mut self.s.d, writes: &mut writes };
        let mut chip = Chip { s: &mut self.s.esp, set: &self.set, id: ID, side: &mut way };
        let r = what(&mut chip);
        chip.work(Vec::new());
        writes.done(cx);
        r
    }
    fn pin(&mut self, cx: &mut Cx) {
        Way { cx, d: &mut self.s.d, writes: &mut Writes::default() }.pin();
    }
    fn order(&mut self, cx: &mut Cx) {
        let d = &mut self.s.d;
        match d[ORDER] & 3 {
            0 => self.chip(cx, |c| c.enable(false)),
            1 => d[STATUS] |= BLAST,
            2 => self.chip(cx, |c| c.cancel()),
            _ => {
                (d[LEFT], d[NOW], d[LIST_NOW]) = (d[COUNT], d[FROM], d[LIST]);
                d[STATUS] = 0;
                self.chip(cx, |c| c.enable(true));
            }
        }
        self.pin(cx);
    }
}

impl<const TEKRAM: bool> Function for Card<TEKRAM> {
    const NAME: &'static str = if TEKRAM { "dc390" } else { "am53c974" };
    /// The units know what there is in them after a reset too. That the rest is as new has its own test.
    const OUTLIVES_RESET: bool = true;
    type Setup = Vec<(scsi::Place, scsi::Setup)>;
    type State = CardState;

    const OPTIONS: &'static [Opt] = scsi::OPTIONS;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        scsi::setups(options, 8, 8)
    }
    fn new(set: Self::Setup) -> Result<Self, Refused> {
        Ok(Card { s: new_state(&set), set })
    }
    fn about(&self, _: &Seat) -> About {
        About {
            vendor: 0x1022,
            device: 0x2020,
            revision: 0x10,
            class: 0x01_00_00,
            pin: Some(0),
            bars: vec![Bar::new(0, Wide::Ports, Area::new("esp-io", 128))],
            // The wires of its small memory.
            mask: if TEKRAM { vec![(0x80, vec![0]), (0xc0, vec![0])] } else { vec![] },
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut CardState {
        &mut self.s
    }
    fn check(&self, s: &CardState) -> Result<(), Refused> {
        s.esp.check(&self.set)
    }
    fn resume(&mut self, cx: &mut Cx) {
        let mut writes = Writes::default();
        let mut way = Way { cx, d: &mut self.s.d, writes: &mut writes };
        Chip { s: &mut self.s.esp, set: &self.set, id: ID, side: &mut way }.resume();
        way.pin();
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.chip(cx, |c| c.reset_all());
        let new = new_state(&[]);
        // What a person chose is kept.
        (self.s.d, self.s.bus, self.s.eeprom) = (new.d, new.bus, new.eeprom);
        self.pin(cx);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let at = place.at as usize & 0x7c;
        let value = match at {
            0..0x40 => self.chip(cx, |c| c.read(at / 4)).into(),
            0x40..0x60 => {
                let n = (at - 0x40) / 4;
                let value = self.s.d[n];
                if n == STATUS && self.s.bus & BY_WRITING == 0 {
                    self.s.d[STATUS] &= !CLEARED;
                    self.pin(cx);
                }
                value
            }
            0x70 => self.s.bus,
            _ => 0,
        };
        u64::from(value >> ((place.at & 3) * 8)) & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let (at, up) = (place.at as usize & 0x7c, (place.at & 3) * 8);
        let (value, mask) = ((value << up) as u32, (size.mask() << up) as u32);
        let mix = |was: u32| was & !mask | value & mask;
        match at {
            // Each one is of 8 bits.
            0..0x40 if mask & 0xff != 0 => self.chip(cx, |c| c.write(at / 4, value as u8)),
            0x40..0x60 => {
                let n = (at - 0x40) / 4;
                match n {
                    ORDER => {
                        self.s.d[ORDER] = mix(self.s.d[ORDER]);
                        self.order(cx);
                    }
                    COUNT | FROM | LIST => self.s.d[n] = mix(self.s.d[n]),
                    STATUS if self.s.bus & BY_WRITING != 0 => {
                        self.s.d[STATUS] &= !(value & mask & CLEARED);
                        self.pin(cx);
                    }
                    _ => {}
                }
            }
            0x70 => self.s.bus = mix(self.s.bus),
            _ => {}
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.chip(cx, |c| c.answered(ask, answer));
    }

    fn written(&mut self, at: usize, _: &[u8], new: &[u8], _: &mut Cx) {
        if TEKRAM {
            match at {
                0x80 => self.s.eeprom.set(true, new[0] & 0x80 != 0, new[0] & 0x40 != 0, &mut self.s.words),
                0xc0 => self.s.eeprom.set(false, false, false, &mut self.s.words),
                _ => {}
            }
        }
    }
    /// The wire that comes out of the small memory is seen in who made the card, read as one byte.
    fn answers(&mut self, at: usize, len: usize) -> Option<u64> {
        (TEKRAM && at == 0 && len == 1 && !self.s.eeprom.is_high()).then_some(0)
    }
}
