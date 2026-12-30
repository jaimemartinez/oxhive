// From: hw/ppc/prep_systemio.c
//
// Release 10.0.16 of QEMU.
//
// QEMU PReP System I/O emulation
//
// Copyright (c) 2017 Hervé Poussineau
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
// Public: PowerPC Reference Platform Specification 1.1, 6.1.5
//! The ports with which a PReP machine says what it is, and with which it is begun again.
//!
//! The line 0 says how the ports are seen from the processor: one after another, or 32 in each page. The line 1 begins the processor again.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<PrepSystemio>();

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Setup {
    pub planar: u8,
    pub equipment: u8,
}

state! {
    pub struct PrepSystemioState: "prep_systemio", version 1 {
        restarts: bool,
        control: u8,
        apart: bool,
    }
}

/// The ports of its areas, one by one. After them there is another one of 4 bytes, for the errors of parity.
pub const PORTS: [u64; 10] = [0x92, 0x808, 0x80c, 0x810, 0x812, 0x814, 0x818, 0x81c, 0x850, 0x852];
pub const PARITY: u16 = 10;
/// Its places in that list.
mod area {
    pub const RESTART: u16 = 0;
    pub const EQUIPMENT: u16 = 2;
    pub const KEYLOCK: u16 = 6;
    pub const CONTROL: u16 = 7;
    pub const APART: u16 = 8;
    pub const PLANAR: u16 = 9;
}
/// The other order of the bytes, in the port 0x92.
const LITTLE: u8 = 2;
const CONTROLS: u8 = 0xf0;

pub struct PrepSystemio {
    setup: Setup,
    s: PrepSystemioState,
}
const FRESH: PrepSystemioState = PrepSystemioState { restarts: false, control: 0, apart: true };

impl Device for PrepSystemio {
    const NAME: &'static str = "prep-systemio";
    type Setup = Setup;
    type State = PrepSystemioState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(PrepSystemio { setup, s: FRESH })
    }
    fn shape(&self) -> Shape {
        let mut areas: Vec<Area> = PORTS.iter().map(|_| Area::new("systemio800", 1).works(Size::One, Size::One)).collect();
        areas.push(Area::new("ppc-parity", 4).accepts(Size::Four, Size::Four).works(Size::Four, Size::Four));
        Shape { areas, lines_in: vec![], lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: 2 }] }
    }
    fn state(&mut self) -> &mut PrepSystemioState {
        &mut self.s
    }
    fn resume(&mut self, cx: &mut Cx) {
        cx.set(0, self.s.apart);
        cx.set(1, self.s.restarts);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = FRESH;
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
        u64::from(match place.area {
            area::RESTART => self.s.restarts.into(),
            area::EQUIPMENT => self.setup.equipment,
            area::CONTROL => self.s.control,
            area::APART => self.s.apart.into(),
            area::PLANAR => self.setup.planar,
            area::KEYLOCK | PARITY => 0,
            // The rest is only written: lights, passwords and the second cache.
            _ => 0xff,
        })
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        let value = value as u8;
        match place.area {
            area::RESTART => {
                self.s.restarts = value & 1 != 0;
                if value & LITTLE != 0 {
                    cx.tell(Tell::Said("little-endian mode not supported".into()));
                }
            }
            area::CONTROL => self.s.control = value & CONTROLS,
            area::APART => self.s.apart = value & 1 != 0,
            _ => return,
        }
        self.resume(cx);
    }
}

#[cfg(test)]
mod tests;
