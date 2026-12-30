// From: hw/isa/pc87312.c
//
// Release 10.0.16 of QEMU.
//
// QEMU National Semiconductor PC87312 (Super I/O)
//
// Copyright (c) 2010-2012 Herve Poussineau
// Copyright (c) 2011-2012 Andreas Färber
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
// Public: National Semiconductor, PC87311A/PC87312 data sheet
//! PC87312, a chip with two serial ports, a parallel one and a floppy: these are its own registers, that say where each one is. The board puts them where its pins say, and there they stay.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Pc87312>();

/// The five pins that say how it begins.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Setup {
    pub config: u8,
}

state! {
    pub struct Pc87312State: "pc87312", version 1 {
        /// How far the guest has read who it is.
        step: u8,
        chosen: u8,
        registers: [u8; 3],
    }
}

/// What is on, where each one is, and the power.
const BEGIN: [[u8; 32]; 3] = [
    [
        0x4f, 0x4f, 0x4f, 0x4f, 0x4f, 0x4f, 0x4b, 0x4b, 0x4b, 0x4b, 0x4b, 0x4b, 0x0f, 0x0f, 0x0f, 0x0f, 0x49, 0x49, 0x49, 0x49, 0x07, 0x07, 0x07, 0x07, 0x47, 0x47, 0x47, 0x47, 0x47, 0x47, 0x08, 0x00,
    ],
    [
        0x10, 0x11, 0x11, 0x39, 0x24, 0x38, 0x00, 0x01, 0x01, 0x09, 0x08, 0x08, 0x10, 0x11, 0x39, 0x24, 0x00, 0x01, 0x01, 0x00, 0x10, 0x11, 0x39, 0x24, 0x10, 0x11, 0x11, 0x39, 0x24, 0x38, 0x10, 0x10,
    ],
    [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2],
];
const WHO: u8 = 0x88;

pub struct Pc87312 {
    setup: Setup,
    s: Pc87312State,
}
fn fresh(config: u8) -> Pc87312State {
    Pc87312State { step: 0, chosen: 0, registers: BEGIN.map(|b| b[usize::from(config % 32)]) }
}

impl Device for Pc87312 {
    const NAME: &'static str = "pc87312";
    type Setup = Setup;
    type State = Pc87312State;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { config: 1 })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Pc87312 { setup, s: fresh(setup.config) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("pc87312", 2).accepts(Size::One, Size::One).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut Pc87312State {
        &mut self.s
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.s = fresh(self.setup.config);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.at != 0 {
            return self.s.registers.get(usize::from(self.s.chosen)).copied().unwrap_or(0).into();
        }
        // The first time it says who it is.
        if std::mem::replace(&mut self.s.step, 2) == 0 { WHO.into() } else { self.s.chosen.into() }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        if place.at == 0 {
            (self.s.step, self.s.chosen) = (2, value as u8);
        } else if let Some(to) = self.s.registers.get_mut(usize::from(self.s.chosen)) {
            let before = std::mem::replace(to, value as u8);
            if before != value as u8 {
                cx.tell(Tell::Said("pc87312: unsupported device reconfiguration".into()));
            }
        }
    }
}

#[cfg(test)]
mod tests;
