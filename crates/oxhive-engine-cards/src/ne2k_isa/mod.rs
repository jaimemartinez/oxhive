// From: hw/net/ne2000-isa.c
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
//! An NE2000 as the first ones, in an ISA bus. Its board says at which ports it is (usually 0x300) and which interrupt it has (usually 9).
use crate::ns8390::Chip;
use crate::wire::{Wire, address_of};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Ne2kIsa>();

pub struct Ne2kIsa {
    mac: [u8; 6],
    s: Chip,
}

const LINE: u16 = 0;

impl Ne2kIsa {
    fn say(&self, cx: &mut Cx) {
        cx.set(LINE, self.s.is_high());
        cx.wake(0, self.s.quiet);
    }
}

impl Device for Ne2kIsa {
    const NAME: &'static str = "ne2k_isa";
    type Setup = [u8; 6];
    type State = Chip;

    /// The two last ones are for whoever puts it in its place.
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "mac", kind: "text", about: "its address, as 52:54:00:12:34:56" },
        Opt { name: "iobase", kind: "number", about: "its first port; 0x300 if nothing is said" },
        Opt { name: "irq", kind: "number", about: "its interrupt; 9 if nothing is said" },
    ];
    fn setup(options: &Options) -> Result<[u8; 6], Refused> {
        address_of(options)
    }
    fn new(mac: [u8; 6]) -> Result<Self, Refused> {
        Ok(Ne2kIsa { mac, s: Chip::new(&mac, Wire::default()) })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("ne2000", 0x20)], lines_out: vec![Lines { name: "sysbus-irq", first: LINE, count: 1 }], ..Shape::default() }
    }
    fn state(&mut self) -> &mut Chip {
        &mut self.s
    }
    fn check(&self, s: &Chip) -> Result<(), Refused> {
        s.check()
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.s.wire.resume(cx);
        self.say(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let mut wire = std::mem::take(&mut self.s.wire);
        wire.reset(cx);
        self.s = Chip::new(&self.mac, wire);
        self.say(cx);
    }
    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let value = self.s.read(place.at, size, cx);
        self.say(cx);
        value
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        self.s.write(place.at, size, value, cx);
        self.say(cx);
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.s.due(cx);
        self.say(cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.s.answered(ask, answer, cx);
        self.say(cx);
    }
}
