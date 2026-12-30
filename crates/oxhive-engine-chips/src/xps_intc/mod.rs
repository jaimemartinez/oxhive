// From: hw/intc/xilinx_intc.c
// Public: Xilinx, DS572 "XPS Interrupt Controller"
//
// Release 10.0.16 of QEMU.
//
// QEMU Xilinx OPB Interrupt Controller.
//
// Copyright (c) 2009 Edgar E. Iglesias.
//
// https://docs.amd.com/v/u/en-US/xps_intc
// DS572: LogiCORE IP XPS Interrupt Controller (v2.01a)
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
//! The interrupt controller that Xilinx gives for its boards: 32 inputs and one output. Input 0 is the low bit of its registers, and the first one to be attended.
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<XpsIntc>();

state! {
    pub struct XpsIntcState: "xlnx.xps-intc", version 1 {
        status: u32,
        enabled: u32,
        /// Its two bits: it says what enters, and it listens to what enters.
        master: u32,
        /// Those that are up now.
        pins: u32,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub order: Order,
    /// Which inputs work by edge.
    pub edge: u32,
}

pub struct XpsIntc {
    setup: Setup,
    s: XpsIntcState,
}

mod register {
    pub const STATUS: u64 = 0;
    pub const PENDING: u64 = 1;
    pub const ENABLED: u64 = 2;
    pub const TAKEN: u64 = 3;
    pub const ENABLE: u64 = 4;
    pub const DISABLE: u64 = 5;
    pub const VECTOR: u64 = 6;
    pub const MASTER: u64 = 7;
}
const SAYS: u32 = 1;
const LISTENS: u32 = 2;

impl XpsIntc {
    fn pending(&self) -> u32 {
        self.s.status & self.s.enabled
    }
    fn tell(&mut self, cx: &mut Cx) {
        if self.s.master & LISTENS != 0 {
            self.s.status |= self.s.pins & !self.setup.edge;
        }
        cx.set(0, self.s.master & SAYS != 0 && self.pending() != 0);
    }
}

impl Device for XpsIntc {
    const NAME: &'static str = "xlnx.xps-intc";
    type Setup = Setup;
    type State = XpsIntcState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "endianness", kind: "text", about: "big or little" }, Opt { name: "kind-of-intr", kind: "number", about: "a bit for each input that works by edge" }];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let order = match options.text("endianness") {
            None | Some("big") => Order::Big,
            Some("little") => Order::Little,
            Some(_) => return Err(Refused::new("xlnx.xps-intc property 'endianness' must be set to 'big' or 'little'")),
        };
        Ok(Setup { order, edge: options.fitting("kind-of-intr")?.unwrap_or(0) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(XpsIntc { setup, s: XpsIntcState { status: 0, enabled: 0, master: 0, pins: 0 } })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("xlnx.xps-intc", 32).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four).order(self.setup.order)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: 0, count: 32 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut XpsIntcState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.master & SAYS != 0 && self.pending() != 0);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = XpsIntcState { status: 0, enabled: 0, master: 0, pins: 0 };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        u64::from(match place.at / 4 {
            register::STATUS => self.s.status,
            register::PENDING => self.pending(),
            register::ENABLED => self.s.enabled,
            // All ones if there is none.
            register::VECTOR => Some(self.pending()).filter(|p| *p != 0).map_or(u32::MAX, u32::trailing_zeros),
            register::MASTER => self.s.master,
            _ => 0,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let (s, value) = (&mut self.s, value as u32);
        match place.at / 4 {
            // To try it, before it listens to what enters.
            register::STATUS if s.master & LISTENS == 0 => s.status = value,
            register::ENABLED => s.enabled = value,
            register::TAKEN => s.status &= !value,
            register::ENABLE => s.enabled |= value,
            register::DISABLE => s.enabled &= !value,
            register::MASTER => s.master = value & (SAYS | LISTENS),
            _ => {}
        }
        self.tell(cx);
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line & 31);
        let s = &mut self.s;
        if high {
            s.pins |= bit;
            if self.setup.edge & bit != 0 && s.master & LISTENS != 0 {
                s.status |= bit;
            }
        } else {
            s.pins &= !bit;
        }
        self.tell(cx);
    }
}
