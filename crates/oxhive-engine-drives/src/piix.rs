// From: hw/ide/piix.c
// Public: Programming Interface for Bus Master IDE Controller, Intel, revision 1.0
// Public: Intel 82371FB (PIIX) and 82371SB (PIIX3) datasheet, 290550-002, April 1997
//
// Release 10.0.16 of QEMU.
//
// QEMU IDE disk and CD/DVD-ROM Emulator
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
//! `piix3-ide` and `piix4-ide`: the IDE controller of the `pc` machines, with two cables of two drives each, in the ports where they have always been.
//!
//! | Its lines | |
//! |---|---|
//! | `isa-irq` | One for each cable: lines 14 and 15 of the interrupt controller |
use crate::around::Writes;
use crate::ata;
use crate::cable::{Cable, CableState};
use oxhive_engine_base::*;
use oxhive_engine_pci::{About, Bar, Cx, Function, Seat, Wide};

pub const PLACES: usize = 4;

state! {
    pub struct PiixIdeState: "piix-ide", version 1 {
        first: CableState,
        second: CableState,
        /// How many things were asked for by both.
        asked: u64,
    }
}

/// The drives: the first one and the second one of each cable.
#[derive(Clone, Debug)]
pub struct Setup {
    pub drives: Vec<Option<ata::Setup>>,
}

/// `FOUR` is that of the PIIX4.
pub struct PiixIde<const FOUR: bool> {
    setup: Setup,
    s: PiixIdeState,
}

#[cfg(any(test, feature = "trials"))]
pub(crate) mod knows;
#[cfg(test)]
mod tests;

/// Its areas: that of the bus master, and for each cable its registers and the one of control.
const MASTER: u16 = 0;
const REGISTERS: [u16; 2] = [1, 3];
const PORTS: [(u64, u64); 2] = [(0x1f0, 0x3f6), (0x170, 0x376)];

impl<const FOUR: bool> PiixIde<FOUR> {
    /// What is done with one of its cables, and what comes out of it. The memory of the guest is written last.
    fn with<R>(&mut self, n: u8, cx: &mut Cx, call: impl FnOnce(&mut Cable<'_, Cx<'_, '_>>) -> R) -> R {
        let mut writes = Writes::default();
        let s = if n == 0 { &mut self.s.first } else { &mut self.s.second };
        let setup = &self.setup.drives[usize::from(n) * 2..][..2];
        let r = call(&mut Cable { n, setup, s, asked: &mut self.s.asked, cx, writes: &mut writes });
        cx.set(n.into(), s.says);
        writes.done(cx);
        r
    }
    fn both(&mut self, cx: &mut Cx, call: impl Fn(&mut Cable<'_, Cx<'_, '_>>)) {
        (0..2).for_each(|n| self.with(n, cx, &call));
    }
    fn places(&self, cx: &mut Cx) {
        let ports = cx.seat().bus.ports();
        for (area, (registers, control)) in REGISTERS.into_iter().zip(PORTS) {
            // Here those that are in no BAR count from 0.
            cx.place(area - 1, Some((ports, registers)));
            cx.place(area, Some((ports, control)));
        }
    }
}

impl<const FOUR: bool> Function for PiixIde<FOUR> {
    const NAME: &'static str = if FOUR { "piix4-ide" } else { "piix3-ide" };
    type Setup = Setup;
    type State = PiixIdeState;

    const OPTIONS: &'static [Opt] = ata::OPTIONS;
    fn setup(options: &Options) -> Result<Setup, Refused> {
        Ok(Setup { drives: ata::setups(options, PLACES)? })
    }
    fn new(mut setup: Setup) -> Result<Self, Refused> {
        if setup.drives.len() != PLACES {
            return Err(Refused::new(format!("{} places: it has {PLACES}", setup.drives.len())));
        }
        for (n, d) in setup.drives.iter_mut().enumerate() {
            if let Some(d) = d {
                d.queue = 0;
                d.serial.get_or_insert_with(|| format!("QM{:05}", n + 1));
            }
        }
        let s = PiixIdeState { first: CableState::new(&setup.drives[..2]), second: CableState::new(&setup.drives[2..]), asked: 0 };
        Ok(PiixIde { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let areas = ["ide-first", "ide-second"].map(|name| [Area::new(name, 8).accepts(Size::One, Size::Four), Area::new("ide-control", 1).accepts(Size::One, Size::One)]);
        About {
            vendor: 0x8086,
            device: if FOUR { 0x7111 } else { 0x7010 },
            class: 0x01_01_80,
            bars: vec![Bar::new(4, Wide::Ports, Area::new("piix-bmdma", 16).accepts(Size::One, Size::Four))],
            areas: areas.into_iter().flatten().collect(),
            lines_out: vec![Lines { name: "isa-irq", first: 0, count: 2 }],
            begin: vec![(0x06, vec![0x80, 0x02])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut PiixIdeState {
        &mut self.s
    }
    fn check(&self, s: &PiixIdeState) -> Result<(), Refused> {
        s.first.check(&self.setup.drives[..2])?;
        s.second.check(&self.setup.drives[2..])
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.places(cx);
        self.both(cx, |c| c.resume());
    }
    fn reset(&mut self, _why: Reset, cx: &mut Cx) {
        self.places(cx);
        self.both(cx, |c| c.anew());
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx) -> u64 {
        let len = size.bytes();
        let nothing = size.mask();
        if place.area == MASTER {
            // Its registers are of one byte, but for where the table is.
            let at = place.at as u8 & 7;
            if at < 4 && len > 1 {
                return nothing;
            }
            return self.with((place.at >> 3 & 1) as u8, cx, |c| (0..len as u8).rev().fold(0, |all, n| all << 8 | u64::from(c.read_master(at + n))));
        }
        let (n, control) = ((place.area - 1) as u8 / 2, place.area.is_multiple_of(2));
        self.with(n, cx, |c| c.read_at(control, place.at as u8, len))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let len = size.bytes();
        if place.area == MASTER {
            let bytes = value.to_le_bytes();
            let bytes = (0u8..).zip(&bytes[..len]);
            let at = place.at as u8 & 7;
            if at < 4 && len > 1 {
                return;
            }
            return self.with((place.at >> 3 & 1) as u8, cx, |c| bytes.for_each(|(n, b)| c.write_master(at + n, *b)));
        }
        let (n, control) = ((place.area - 1) as u8 / 2, place.area.is_multiple_of(2));
        self.with(n, cx, |c| c.write_at(control, place.at as u8, len, value));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.with((ask.0 & 1) as u8, cx, |c| c.answered(ask, answer));
    }
}
