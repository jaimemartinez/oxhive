// From: hw/intc/i8259.c
// From: hw/intc/i8259_common.c
// Public: 8259A Programmable Interrupt Controller, Intel, December 1988
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2011      Jan Kiszka, Siemens AG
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
//! The two 8259 of a PC, the second one at the line 2 of the first.
//!
//! They are one device, because a processor that takes an interrupt asks both at once: it reads the byte of the area `acknowledge`, and that is the vector.
//!
//! **What nobody would notice is told.** The line `deaf` is high while one more edge of line 0 would change nothing: it is masked and it is already noted. The 8254 then sleeps.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pic>();

state! {
    /// What a guest can notice of both.
    pub struct PicState: "isa-i8259", version 1 {
        chips: [ChipState; 2],
    }
}
state! {
    pub struct ChipState: "8259", version 1 {
        /// How each line is, those that ask, those that are masked and those in service.
        level: u8,
        asking: u8,
        masked: u8,
        serving: u8,
        /// The line that goes before the others.
        first: u8,
        base: u8,
        /// Which lines ask by their level (ELCR), and whether all do.
        by_level: u8,
        all_by_level: bool,
        read_serving: bool,
        poll: bool,
        special_mask: bool,
        /// Which word of the initialisation comes next; 0 if none.
        word: u8,
        fourth_word: bool,
        alone: bool,
        auto_end: bool,
        rotate_on_auto_end: bool,
        fully_nested: bool,
    }
}

/// Of the areas.
const ELCR: u16 = 2;
const ACKNOWLEDGE: u16 = 3;
/// Of the lines that leave.
const INTERRUPT: u16 = 0;
const DEAF: u16 = 1;
/// Which lines may ask by level: not those of the clock, the keyboard, the second chip and the coprocessor.
const MAY_BY_LEVEL: [u8; 2] = [0xf8, 0xde];
/// The line of the first one where the second one is.
const SECOND: u8 = 2;

const NEW: ChipState = ChipState {
    level: 0,
    asking: 0,
    masked: 0,
    serving: 0,
    first: 0,
    base: 0,
    by_level: 0,
    all_by_level: false,
    read_serving: false,
    poll: false,
    special_mask: false,
    word: 0,
    fourth_word: false,
    alone: false,
    auto_end: false,
    rotate_on_auto_end: false,
    fully_nested: false,
};

pub struct Pic {
    s: PicState,
}

impl ChipState {
    /// How far each line is from the one that goes first: the nearest one of `lines`.
    fn nearest(&self, lines: u8) -> Option<u8> {
        (lines != 0).then(|| lines.rotate_right(self.first.into()).trailing_zeros() as u8)
    }
    fn line_at(&self, distance: u8) -> u8 {
        distance.wrapping_add(self.first) & 7
    }
    /// The line that it wants to interrupt with. `n`: which of the two chips it is.
    fn wants(&self, n: usize) -> Option<u8> {
        let asks = self.nearest(self.asking & !self.masked)?;
        let mut serving = self.serving;
        if self.special_mask {
            serving &= !self.masked;
        }
        // The second one may interrupt again while one of its own is in service.
        if self.fully_nested && n == 0 {
            serving &= !(1 << SECOND);
        }
        self.nearest(serving).is_none_or(|busy| asks < busy).then(|| self.line_at(asks))
    }
    fn is_by_level(&self, bit: u8) -> bool {
        self.all_by_level || self.by_level & bit != 0
    }
    fn line(&mut self, n: u8, high: bool) {
        let bit = 1 << n;
        if high {
            if self.is_by_level(bit) || self.level & bit == 0 {
                self.asking |= bit;
            }
            self.level |= bit;
        } else {
            if self.is_by_level(bit) {
                self.asking &= !bit;
            }
            self.level &= !bit;
        }
    }
    fn take(&mut self, n: u8) {
        let bit = 1 << n;
        if !self.auto_end {
            self.serving |= bit;
        } else if self.rotate_on_auto_end {
            self.first = (n + 1) & 7;
        }
        if !self.is_by_level(bit) {
            self.asking &= !bit;
        }
    }

    /// The commands: of initialisation, of what is read, and of the end of an interrupt.
    fn command(&mut self, value: u8) {
        if value & 0x10 != 0 {
            // Which lines go by level is not lost, and those go on asking.
            *self = ChipState {
                asking: self.asking & self.by_level,
                by_level: self.by_level,
                all_by_level: value & 8 != 0,
                word: 1,
                fourth_word: value & 1 != 0,
                alone: value & 2 != 0,
                ..NEW
            };
        } else if value & 8 != 0 {
            self.poll |= value & 4 != 0;
            if value & 2 != 0 {
                self.read_serving = value & 1 != 0;
            }
            if value & 0x40 != 0 {
                self.special_mask = value & 0x20 != 0;
            }
        } else {
            let named = value & 7;
            match value >> 5 {
                how @ (0 | 4) => self.rotate_on_auto_end = how == 4,
                how @ (1 | 5) => {
                    if let Some(distance) = self.nearest(self.serving) {
                        let n = self.line_at(distance);
                        self.serving &= !(1 << n);
                        if how == 5 {
                            self.first = (n + 1) & 7;
                        }
                    }
                }
                3 => self.serving &= !(1 << named),
                6 => self.first = (named + 1) & 7,
                7 => {
                    self.serving &= !(1 << named);
                    self.first = (named + 1) & 7;
                }
                _ => {}
            }
        }
    }
    fn data(&mut self, value: u8) {
        self.word = match self.word {
            1 => {
                self.base = value & 0xf8;
                if !self.alone {
                    2
                } else if self.fourth_word {
                    3
                } else {
                    0
                }
            }
            // Where the other chip is: here it is always in the same place.
            2 if self.fourth_word => 3,
            2 => 0,
            3 => {
                self.fully_nested = value & 0x10 != 0;
                self.auto_end = value & 2 != 0;
                0
            }
            _ => {
                self.masked = value;
                0
            }
        };
    }
}

impl Pic {
    /// What the second one says to the first one. It is told after everything that may change it.
    fn between(&mut self) {
        let high = self.s.chips[1].wants(1).is_some();
        self.s.chips[0].line(SECOND, high);
    }
    fn tell(&self, cx: &mut Cx) {
        let c = &self.s.chips[0];
        cx.set(INTERRUPT, c.wants(0).is_some());
        cx.set(DEAF, c.masked & c.asking & 1 != 0 && !c.is_by_level(1));
    }
    /// A processor takes the interrupt, and this is its vector.
    fn acknowledge(&mut self) -> u8 {
        let Some(n) = self.s.chips[0].wants(0) else {
            // It went away before the processor came.
            return self.s.chips[0].base + 7;
        };
        if n != SECOND {
            self.s.chips[0].take(n);
            return self.s.chips[0].base + n;
        }
        let second = &mut self.s.chips[1];
        let of_second = second.wants(1);
        if let Some(n) = of_second {
            second.take(n);
        }
        let vector = second.base + of_second.unwrap_or(7);
        self.between();
        self.s.chips[0].take(SECOND);
        vector
    }
}

impl Device for Pic {
    const NAME: &'static str = "isa-i8259";
    type Setup = ();
    type State = PicState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Pic { s: PicState { chips: [NEW; 2] } })
    }
    fn shape(&self) -> Shape {
        let area = |name, size| Area::new(name, size).works(Size::One, Size::One);
        Shape {
            areas: vec![area("pic", 2), area("pic", 2), area("elcr", 2), area("acknowledge", 1)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 16 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: INTERRUPT, count: 1 }, Lines { name: "deaf", first: DEAF, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut PicState {
        &mut self.s
    }

    fn check(&self, s: &PicState) -> Result<(), Refused> {
        let good = s.chips.iter().zip(MAY_BY_LEVEL).all(|(c, may)| c.first < 8 && c.base & 7 == 0 && c.word < 4 && c.by_level & !may == 0);
        if good { Ok(()) } else { Err(Refused::new("a register has what it cannot have")) }
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.s.chips = [NEW; 2];
        self.tell(cx);
    }

    fn read(&mut self, place: Place, _size: Size, cx: &mut Cx) -> u64 {
        let value = match place.area {
            ACKNOWLEDGE => self.acknowledge(),
            ELCR => return self.s.chips[usize::from(place.at != 0)].by_level.into(),
            n => {
                let n = usize::from(n != 0);
                let c = &mut self.s.chips[n];
                if !std::mem::take(&mut c.poll) {
                    // This is what a guest reads most, and it changes nothing.
                    return match place.at {
                        0 if c.read_serving => c.serving,
                        0 => c.asking,
                        _ => c.masked,
                    }
                    .into();
                }
                match c.wants(n) {
                    Some(line) => {
                        c.take(line);
                        0x80 | line
                    }
                    None => 0,
                }
            }
        };
        self.between();
        self.tell(cx);
        value.into()
    }

    fn write(&mut self, place: Place, _size: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        match place.area {
            ACKNOWLEDGE => return,
            ELCR => {
                let n = usize::from(place.at != 0);
                self.s.chips[n].by_level = value & MAY_BY_LEVEL[n];
            }
            n => {
                let c = &mut self.s.chips[usize::from(n != 0)];
                if place.at == 0 { c.command(value) } else { c.data(value) }
            }
        }
        self.between();
        self.tell(cx);
    }

    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        // Nobody else has the line of the second one.
        if line >= 16 || line == SECOND.into() {
            return;
        }
        self.s.chips[usize::from(line >> 3)].line(line as u8 & 7, high);
        if line >= 8 {
            self.between();
        }
        self.tell(cx);
    }
}
