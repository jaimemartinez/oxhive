// From: hw/scsi/esp.c
// Public: NCR, 53C94, 53C95, 53C96 Advanced SCSI Controller Data Sheet
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2005-2006 Fabrice Bellard
// Copyright (c) 2012 Herve Poussineau
// Copyright (c) 2023 Mark Cave-Ayland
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
//! `sysbus-esp`: the chip as the boards that are not PCs have it, whose bytes are brought by another chip, or by the processor to its second area.
use crate::chip::{Chip, EspState, Side};
use oxhive_engine_base::*;
use oxhive_engine_drives::scsi;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Esp>();

/// Its lines. Those that enter: it begins again, and it may use the memory.
pub const RESET: u16 = 0;
pub const ENABLE: u16 = 1;
pub const IRQ: u16 = 0;
pub const DRQ: u16 = 1;

const ID: u8 = 4;

#[derive(Clone)]
pub struct Setup {
    /// There are so many times two bytes from one register to the next one.
    pub shift: u8,
    pub order: Order,
    pub units: Vec<(scsi::Place, scsi::Setup)>,
}

pub struct Esp {
    setup: Setup,
    s: EspState,
}

struct Lines2<'a, 'b>(&'a mut Cx<'b>);
impl<'b> Side for Lines2<'_, 'b> {
    type Cx = Cx<'b>;
    const DIRECT: bool = false;
    fn cx(&mut self) -> &mut Cx<'b> {
        self.0
    }
    fn irq(&mut self, high: bool) {
        self.0.set(IRQ, high);
    }
    fn drq(&mut self, high: bool) {
        self.0.set(DRQ, high);
    }
}

impl Esp {
    fn chip<R>(&mut self, cx: &mut Cx, what: impl FnOnce(&mut Chip<'_, Lines2<'_, '_>>) -> R) -> R {
        let mut side = Lines2(cx);
        let mut chip = Chip { s: &mut self.s, set: &self.setup.units, id: ID, side: &mut side };
        let r = what(&mut chip);
        chip.work(Vec::new());
        r
    }
}

impl Device for Esp {
    const NAME: &'static str = "sysbus-esp";
    /// The units know what there is in them after a reset too. That the rest is as new has its own test.
    const OUTLIVES_RESET: bool = true;
    type Setup = Setup;
    type State = EspState;

    const OPTIONS: &'static [Opt] = &[
        scsi::OPTIONS[0],
        Opt { name: "it_shift", kind: "number", about: "there are so many times two bytes from one register to the next one; 0 to 4" },
        Opt { name: "big", kind: "yes", about: "the processor puts the high byte first" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let shift = options.fitting::<u8>("it_shift")?.unwrap_or(0);
        if shift > 4 {
            return Err(Refused::new(format!("it_shift={shift}: it goes from 0 to 4")));
        }
        let order = if options.yes("big")?.unwrap_or(false) { Order::Big } else { Order::Little };
        Ok(Setup { shift, order, units: scsi::setups(options, 8, 8)? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Esp { s: EspState::new(&setup.units), setup })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("esp-regs", 16 << self.setup.shift).order(self.setup.order), Area::new("esp-pdma", 4).works(Size::One, Size::Two).order(self.setup.order)],
            lines_in: vec![Lines { name: "unnamed-gpio-in", first: RESET, count: 2 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: IRQ, count: 2 }],
        }
    }
    fn state(&mut self) -> &mut EspState {
        &mut self.s
    }
    fn check(&self, s: &EspState) -> Result<(), Refused> {
        s.check(&self.setup.units)
    }
    fn resume(&mut self, cx: &mut Cx) {
        Chip { s: &mut self.s, set: &self.setup.units, id: ID, side: &mut Lines2(cx) }.resume();
        cx.set(IRQ, self.s.irq());
        cx.set(DRQ, self.s.drq());
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.chip(cx, |c| c.reset_all());
        cx.set(IRQ, false);
        cx.set(DRQ, false);
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        if place.area == 1 {
            let mut b = [0; 2];
            let n = if size == Size::One { 1 } else { 2 };
            self.chip(cx, |c| c.taken(&mut b[..n]));
            return if n == 1 { b[0].into() } else { u16::from_be_bytes(b).into() };
        }
        if size != Size::One {
            return 0;
        }
        let at = (place.at >> self.setup.shift) as usize;
        self.chip(cx, |c| c.read(at)).into()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if place.area == 1 {
            let b = (value as u16).to_be_bytes();
            return self.chip(cx, |c| c.brought(if size == Size::One { &b[1..] } else { &b }));
        }
        if matches!(size, Size::One | Size::Four) {
            let at = (place.at >> self.setup.shift) as usize;
            self.chip(cx, |c| c.write(at, value as u8));
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        match line {
            RESET if high => self.chip(cx, |c| c.reset()),
            ENABLE => self.chip(cx, |c| c.enable(high)),
            _ => {}
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.chip(cx, |c| c.answered(ask, answer));
    }
}
