// From: hw/pci-host/raven.c
//
// Release 10.0.16 of QEMU.
//
// QEMU PREP PCI host
//
// Copyright (c) 2006 Fabrice Bellard
// Copyright (c) 2011-2013 Andreas Färber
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
// Public: PowerPC Reference Platform Specification 1.1, 6.1; PCI Local Bus Specification 3.0
//! Raven of Motorola, the bridge of a PReP machine: its bus is in memory, the ports from 0x80000000 on and the memory from 0xc0000000 on.
//!
//! | Its lines | |
//! |---|---|
//! | `pins`, that enter | The pins of what is in the bus: device times 4 plus pin |
//! | `unnamed-gpio-in` | High: 32 ports in each page, in the first 8 MiB |
//! | `sysbus-irq`, that leaves | The only interrupt of the bus |
use crate::host::{self, CHIP};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<Raven>>();

state! {
    pub struct RavenState: "raven", version 1 {
        /// The address in the configuration.
        chosen: u32,
        pins: [u32; 4],
        apart: bool,
    }
}

/// The areas after those of any bridge: the first ports, and the configuration by its lines of address.
const FIRST: u16 = 4;
const LINES: u16 = 5;
/// The line of how the ports are seen, after the pins.
pub const APART: u16 = 128;

mod map {
    pub const PORTS: (u64, u64) = (0x8000_0000, 0x3f80_0000);
    pub const FIRST: u64 = 0x80_0000;
    pub const LINES: (u64, u64) = (0x8080_0000, 0x40_0000);
    pub const MEMORY: (u64, u64) = (0xc000_0000, 0x3f00_0000);
}

pub struct Raven(RavenState);

impl Function for Raven {
    const NAME: &'static str = "raven";
    type Setup = ();
    type State = RavenState;

    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Raven(RavenState { chosen: 0, pins: [0; 4], apart: false }))
    }
    fn about(&self, _: &Seat) -> About {
        let mut areas = host::areas();
        areas.extend([Area::new("pci-io-non-contiguous", map::FIRST).unaligned(), Area::new("pciio", map::LINES.1)]);
        About {
            vendor: 0x1057,
            device: 0x4801,
            class: 0x06_00_00,
            areas,
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }, Lines { name: "unnamed-gpio-in", first: APART, count: 1 }],
            lines_out: vec![Lines { name: "sysbus-irq", first: 0, count: 1 }],
            begin: vec![(0x0d, vec![0x10])],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut RavenState {
        &mut self.0
    }
    fn resume(&mut self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        host::places(bus, cx);
        for (area, at) in [(FIRST, map::PORTS.0), (LINES, map::LINES.0)] {
            cx.rank(area, CHIP);
            cx.place(area, Some((Space::MEMORY, at)));
        }
        let window = |(at, len), space| Window { space: Space::MEMORY, at, len, rank: host::MEMORY, shows: (space, 0), read_only: false, written: None };
        cx.window(0, Some(window(map::PORTS, bus.ports())));
        cx.window(1, Some(window(map::MEMORY, bus.memory())));
        cx.set(0, self.0.pins != [0; 4]);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        // Its lines are of others, that say them again.
        self.0 = RavenState { chosen: 0, pins: [0; 4], apart: false };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        if self.aside(place, cx) { 0 } else { host::read(self.0.chosen, cx.seat().bus, place, cx) }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        if !self.aside(place, cx) {
            host::write(&mut self.0.chosen, cx.seat().bus, place, size, value, cx);
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        if line == APART {
            self.0.apart = high;
        } else if let Some(word) = self.0.pins.get_mut(usize::from(line / 32)) {
            let bit = 1 << (line % 32);
            *word = if high { *word | bit } else { *word & !bit };
        }
        cx.set(0, self.0.pins != [0; 4]);
    }
}

impl Raven {
    /// Gives the access to whoever is there, if it is one of its own areas.
    fn aside(&self, place: Place, cx: &mut Cx) -> bool {
        let (bus, at) = (cx.seat().bus, place.at);
        match place.area {
            FIRST => cx.pass(bus.ports(), if self.0.apart { at & 0x1f | (at & 0x7f_f000) >> 7 } else { at & 0xffff }),
            // The lowest line that is high says the device; from 11 on, there are 11.
            LINES => {
                let device = u64::from((at >> 11).trailing_zeros().min(11));
                cx.pass(bus.config(), (device << 3 | at >> 8 & 7) << 12 | at & 0xff);
            }
            _ => return false,
        }
        true
    }
}
