// From: hw/ide/isa.c
//
// Release 10.0.16 of QEMU.
//
// QEMU IDE Emulation: ISA Bus support.
//
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2006 Openedhand Ltd.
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
//! `isa-ide`: one cable of IDE with its two drives, without a bus master: everything goes by program. Whoever puts it says its ports and its interrupt; they are 0x1f0, 0x3f6 and 14 if nothing is said.
use crate::around::Writes;
use crate::ata;
use crate::cable::{Cable, CableState};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<IsaIde>();

const PLACES: usize = 2;
/// Its areas: the registers, and the one of control.
const REGISTERS: u16 = 0;

state! {
    pub struct IsaIdeState: "isa-ide", version 1 {
        cable: CableState,
        asked: u64,
    }
}

pub struct IsaIde {
    setup: Vec<Option<ata::Setup>>,
    s: IsaIdeState,
}

impl IsaIde {
    fn with<R>(&mut self, cx: &mut Cx, call: impl FnOnce(&mut Cable<'_, Cx<'_>>) -> R) -> R {
        let mut writes = Writes::default();
        let s = &mut self.s.cable;
        let r = call(&mut Cable { n: 0, setup: &self.setup, s, asked: &mut self.s.asked, cx, writes: &mut writes });
        cx.set(0, self.s.cable.says);
        writes.done(cx);
        r
    }
}

impl Device for IsaIde {
    const NAME: &'static str = "isa-ide";
    /// The two drives.
    type Setup = Vec<Option<ata::Setup>>;
    type State = IsaIdeState;

    const OPTIONS: &'static [Opt] = ata::OPTIONS;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        ata::setups(options, PLACES)
    }
    fn new(mut setup: Self::Setup) -> Result<Self, Refused> {
        if setup.len() != PLACES {
            return Err(Refused::new(format!("{} places: it has {PLACES}", setup.len())));
        }
        for (n, d) in setup.iter_mut().enumerate() {
            if let Some(d) = d {
                d.queue = 0;
                d.serial.get_or_insert_with(|| format!("QM{:05}", n + 1));
            }
        }
        let s = IsaIdeState { cable: CableState::new(&setup), asked: 0 };
        Ok(IsaIde { setup, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("ide", 8).accepts(Size::One, Size::Four), Area::new("ide-control", 1).accepts(Size::One, Size::One)],
            lines_in: vec![],
            lines_out: vec![Lines { name: "irq", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut IsaIdeState {
        &mut self.s
    }
    fn check(&self, s: &IsaIdeState) -> Result<(), Refused> {
        s.cable.check(&self.setup)
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.with(cx, |c| c.resume());
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.with(cx, |c| c.anew());
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        self.with(cx, |c| c.read_at(place.area != REGISTERS, place.at as u8, size.bytes()))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        self.with(cx, |c| c.write_at(place.area != REGISTERS, place.at as u8, size.bytes(), value));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.with(cx, |c| c.answered(ask, answer));
    }
}
