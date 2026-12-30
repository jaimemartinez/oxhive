// From: hw/intc/ppc-uic.c
// Public: AMCC, "PowerPC 440EP Embedded Processor User's Manual", "Universal Interrupt Controller"
//
// Release 10.0.16 of QEMU.
//
// "Universal" Interrupt Controller for PowerPPC 4xx embedded processors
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
//! The interrupt controller of the 4xx PowerPC (UIC): 32 inputs, each one to the ordinary or to the critical interrupt of the processor. Input 0 is the high bit of its registers.
//!
//! These are registers of device control, that no address of memory reaches: a board puts them in a space of their own, four bytes for each one.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<PpcUic>();

/// The outputs.
pub const ORDINARY: u16 = 0;
pub const CRITICAL: u16 = 1;
/// How many registers it has.
pub const REGISTERS: u64 = 9;

state! {
    pub struct PpcUicState: "ppc-uic", version 1 {
        /// Those that work by level and are up.
        level: u32,
        status: u32,
        enabled: u32,
        critical: u32,
        polarity: u32,
        /// Those that work by edge.
        edge: u32,
        vectors: u32,
        vector: u32,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// It says where the program for the critical interrupt is.
    pub vectors: bool,
}

pub struct PpcUic {
    setup: Setup,
    s: PpcUicState,
}

mod register {
    pub const STATUS: u64 = 0;
    pub const STATUS_SET: u64 = 1;
    pub const ENABLED: u64 = 2;
    pub const CRITICAL: u64 = 3;
    pub const POLARITY: u64 = 4;
    pub const EDGE: u64 = 5;
    pub const MASKED: u64 = 6;
    pub const VECTOR: u64 = 7;
    pub const VECTORS: u64 = 8;
}

const FRESH: PpcUicState = PpcUicState { level: 0, status: 0, enabled: 0, critical: 0, polarity: 0, edge: 0, vectors: 0, vector: 0 };

impl PpcUic {
    fn tell(&mut self, cx: &mut Cx) {
        let s = &mut self.s;
        let on = s.status & s.enabled;
        let critical = on & s.critical;
        s.vector = if critical == 0 || !self.setup.vectors {
            0
        } else {
            // Which end is looked at first. In QEMU the search from the high one ends before it begins, and the vector is always the first; the manual counts from both.
            let place = if s.vectors & 1 != 0 { critical.leading_zeros() } else { critical.trailing_zeros() };
            (s.vectors & !3).wrapping_add(place * 512)
        };
        cx.set(ORDINARY, on & !s.critical != 0);
        cx.set(CRITICAL, critical != 0);
    }
}

impl Device for PpcUic {
    const NAME: &'static str = "ppc-uic";
    type Setup = Setup;
    type State = PpcUicState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "use-vectors", kind: "yes", about: "it says where the program for the critical interrupt is" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { vectors: options.yes("use-vectors")?.unwrap_or(true) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(PpcUic { setup, s: FRESH })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("ppc-uic", REGISTERS * 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(Order::Big)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 32 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 2 }],
        }
    }
    fn state(&mut self) -> &mut PpcUicState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.tell(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = FRESH;
        self.tell(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        let s = &self.s;
        u64::from(match place.at / 4 {
            register::STATUS | register::STATUS_SET => s.status,
            register::ENABLED => s.enabled,
            register::CRITICAL => s.critical,
            register::POLARITY => s.polarity,
            register::EDGE => s.edge,
            register::MASKED => s.status & s.enabled,
            register::VECTOR if self.setup.vectors => s.vector,
            register::VECTORS if self.setup.vectors => s.vectors,
            _ => 0,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (s, value) = (&mut self.s, value as u32);
        match place.at / 4 {
            // One that is still up does not go.
            register::STATUS => s.status = s.status & !value | s.level,
            register::STATUS_SET => s.status |= value,
            register::ENABLED => s.enabled = value,
            register::CRITICAL => s.critical = value,
            register::POLARITY => s.polarity = value,
            register::EDGE => s.edge = value,
            register::VECTORS => s.vectors = value & !2,
            _ => {}
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 0x8000_0000_u32 >> (line & 31);
        let s = &mut self.s;
        if s.edge & bit != 0 {
            s.status |= if high { bit } else { 0 };
        } else if high {
            s.status |= bit;
            s.level |= bit;
        } else {
            s.status &= !bit;
            s.level &= !bit;
        }
        self.tell(cx);
    }
}
