// From: hw/ppc/ppc4xx_devs.c
// Public: AMCC, "PPC460EX/EXr/GT Embedded Processor User's Manual", "Processor Local Bus"
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC 4xx embedded processors shared devices emulation
//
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
//! The arbiter of the processor local bus of the 4xx. It has no priorities to deal out: it only keeps what is said to it.
//!
//! Its registers are of device control: a board puts them in a space of their own, four bytes for each one, from [`FIRST`].
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ppc4xxPlb>();

/// The first of its registers, and how many there are from it to the last one.
pub const FIRST: u64 = 0x77;
pub const REGISTERS: u64 = 0x13;
/// Which priorities there are. The other registers are errors, that never happen, and arbiters that are not done: all read 0.
const CONTROL: u64 = 0x87 - FIRST;
const KEPT: u32 = 0xf800_0000;

state! {
    pub struct Ppc4xxPlbState: "ppc4xx-plb", version 1 {
        control: u32,
    }
}

pub struct Ppc4xxPlb(Ppc4xxPlbState);

impl Device for Ppc4xxPlb {
    const NAME: &'static str = "ppc4xx-plb";
    type Setup = ();
    type State = Ppc4xxPlbState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Ppc4xxPlb(Ppc4xxPlbState { control: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("plb", REGISTERS * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![],
            lines_out: vec![],
        }
    }
    fn state(&mut self) -> &mut Ppc4xxPlbState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {
        self.0.control = 0;
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        if place.at / 4 == CONTROL { self.0.control.into() } else { 0 }
    }
    fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
        if place.at / 4 == CONTROL {
            self.0.control = value as u32 & KEPT;
        }
    }
}
