// From: hw/intc/heathrow_pic.c
//
// Release 10.0.16 of QEMU.
//
// Heathrow PIC support (OldWorld PowerMac)
//
// Copyright (c) 2005-2007 Fabrice Bellard
// Copyright (c) 2007 Jocelyn Mayer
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
//! The interrupt controller of the old Macs with PCI: 64 inputs in two halves, and one output. Its registers are of little end.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Heathrow>();

pub const INPUTS: u16 = 64;

state! {
    pub struct Half: "heathrow_pic_one", version 1 {
        /// What came by edge and nobody has cleared yet.
        events: u32,
        mask: u32,
        /// What is high now.
        levels: u32,
    }
}
state! {
    pub struct HeathrowState: "heathrow_pic", version 1 {
        /// The inputs from 32 on, and then the first ones.
        halves: [Half; 2],
    }
}

/// Which inputs of each half work by level: those of PCI.
const BY_LEVEL: [u32; 2] = [0, 0x1ff0_0000];

/// In each half, from its beginning. The one of the first is [`BEGIN`], and the second comes after it.
mod register {
    pub const EVENTS: u64 = 0;
    pub const MASK: u64 = 4;
    pub const CLEAR: u64 = 8;
    pub const LEVELS: u64 = 0xc;
}
const BEGIN: u64 = 0x10;
const HALF: u64 = 0x10;

pub struct Heathrow(HeathrowState);

impl Heathrow {
    fn fresh() -> HeathrowState {
        const NOTHING: Half = Half { events: 0, mask: 0, levels: 0 };
        HeathrowState { halves: [NOTHING; 2] }
    }
    fn tell(&self, cx: &mut Cx) {
        let waits = self.0.halves.iter().zip(BY_LEVEL).any(|(h, by_level)| (h.events | h.levels & by_level) & h.mask != 0);
        cx.set(0, waits);
    }
}

impl Device for Heathrow {
    const NAME: &'static str = "heathrow";
    type Setup = ();
    type State = HeathrowState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Heathrow(Heathrow::fresh()))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("heathrow-pic", 0x1000)], lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: INPUTS }], lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 1 }] }
    }
    fn state(&mut self) -> &mut HeathrowState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    /// What it has stays, as in the original.
    fn reset(&mut self, why: Reset, cx: &mut Cx) {
        if why == Reset::On {
            self.0 = Heathrow::fresh();
        }
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let Some(h) = place.at.checked_sub(BEGIN).and_then(|at| self.0.halves.get((at / HALF) as usize)) else { return 0 };
        let value = match place.at % HALF {
            register::EVENTS => h.events,
            register::MASK => h.mask,
            register::LEVELS => h.levels,
            _ => 0,
        };
        value.into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let Some(n) = place.at.checked_sub(BEGIN).map(|at| (at / HALF) as usize).filter(|n| *n < BY_LEVEL.len()) else { return };
        let (h, value) = (&mut self.0.halves[n], value as u32);
        match place.at % HALF {
            register::MASK => h.mask = value,
            register::CLEAR => h.events &= !(value & !BY_LEVEL[n]),
            _ => return,
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let n = usize::from(line < 32);
        let (h, bit) = (&mut self.0.halves[n], 1 << (line % 32));
        if high {
            h.events |= bit & !BY_LEVEL[n];
            h.levels |= bit;
        } else {
            h.levels &= !bit;
        }
        self.tell(cx);
    }
}
