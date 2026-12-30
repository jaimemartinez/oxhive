// From: hw/pci-host/grackle.c
// From: hw/pci-host/uninorth.c
//
// Release 10.0.16 of QEMU.
//
// QEMU Grackle PCI host (heathrow OldWorld PowerMac)
// QEMU Uninorth PCI host (for all Mac99 and newer machines)
//
// Copyright (c) 2006-2007 Fabrice Bellard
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
//! The bridges of PCI of the Macs with PowerPC: Grackle in the old ones, and the three of UniNorth, or the one of U3, in the new ones. Each has two registers for the configuration, and the ones that have cards show their bus in the memory.
use crate::host::{self, CHIP, UNDER, raised};
use crate::{About, Cx, Function, Pci, Seat};
use oxhive_engine_base::*;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Pci<MacPci>>();

state! {
    pub struct MacPciState: "mac-pci", version 1 {
        /// The address in the configuration.
        chosen: u32,
        pins: [u32; 4],
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Which {
    Grackle,
    /// The three of UniNorth: that of the cards, that of the graphics and that inside.
    Cards,
    Graphics,
    Inside,
    U3,
}
impl Which {
    /// Who made it, and which one it is.
    const fn id(self) -> (u16, u16) {
        match self {
            Which::Grackle => (0x1057, 2),
            Which::Cards => (0x106b, 0x1f),
            Which::Graphics => (0x106b, 0x20),
            Which::Inside => (0x106b, 0x1e),
            Which::U3 => (0x106b, 0x4b),
        }
    }
    /// Its own place in its bus, with its function.
    pub const fn devfn(self) -> u8 {
        match self {
            Which::Grackle => 0,
            Which::Inside => 14 << 3,
            _ => 11 << 3,
        }
    }
    /// Its register of data takes the addresses in the way of Apple too.
    const fn own_way(self) -> bool {
        matches!(self, Which::Cards | Which::U3)
    }
}

/// A piece of a bus that is seen in the memory: where, and how long.
pub type Seen = Option<(u64, u64)>;

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    pub which: Which,
    /// Where the two registers are: the address and the data.
    pub config: (u64, u64),
    /// The memory of the bus, at its same address.
    pub memory: Seen,
    /// The ports.
    pub ports: Seen,
}

const NOBODY: u16 = 2;
pub const LINES: u16 = 4;
/// How long the place of each register is.
const PAGE: u64 = 0x1000;
const ENABLED: u32 = 1 << 31;

/// An address in the way of Apple, as one of a PC: with bit 0 it has the bus and the device in their places; without it each device is a bit, from 11 on. The register of data tells three bits of the address, and not two.
fn common(chosen: u32, at: u64) -> (u32, u64) {
    if chosen & ENABLED != 0 {
        return (chosen, at & 3);
    }
    let low = chosen & 0xf8 | at as u32 & 4;
    let (device, bus) = if chosen & 1 != 0 { (chosen >> 11 & 31, chosen >> 16 & 0xff) } else { ((chosen & !0x7ff).trailing_zeros().min(31), 0) };
    (ENABLED | bus << 16 | device << 11 | chosen & 0x700 | low, at & 3)
}

pub struct MacPci {
    setup: Setup,
    s: MacPciState,
}

impl MacPci {
    fn lines(&self, cx: &mut Cx) {
        let high = raised(&self.s.pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
        (0..LINES).for_each(|n| cx.set(n, high >> n & 1 != 0));
    }
}

impl Function for MacPci {
    const NAME: &'static str = "mac-pci";
    type Setup = Setup;
    type State = MacPciState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup { which: Which::Grackle, config: (0xfec0_0000, 0xfee0_0000), memory: Some((0x8000_0000, 0x7e00_0000)), ports: Some((0xfe00_0000, 0x20_0000)) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(MacPci { setup, s: MacPciState { chosen: 0, pins: [0; 4] } })
    }
    fn about(&self, _: &Seat) -> About {
        let (vendor, device) = self.setup.which.id();
        let begin = match self.setup.which {
            Which::Grackle => Vec::new(),
            // The size of a line of the cache, and how long it may have the bus. The one of the cards also says which pieces of 256 MiB of the memory are of the bus, for the driver of Apple: the one at 0x80000000.
            Which::Cards => vec![(0xc, vec![8, 0x10]), (0x48, vec![0, 0, 0, 1])],
            _ => vec![(0xc, vec![8, 0x10])],
        };
        About {
            vendor,
            device,
            class: if self.setup.which == Which::Grackle { 0x06_00_01 } else { 0x06_00_00 },
            areas: vec![Area::new("pci-conf-idx", PAGE), Area::new("pci-conf-data", PAGE), Area::new("pci-nobody", 256 << 20)],
            lines_in: vec![Lines { name: "pins", first: 0, count: 128 }],
            lines_out: vec![Lines { name: "unnamed-gpio-out", first: 0, count: LINES }],
            begin,
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut MacPciState {
        &mut self.s
    }

    fn resume(&mut self, cx: &mut Cx) {
        let bus = cx.seat().bus;
        for (area, at) in [(host::ADDRESS, self.setup.config.0), (host::DATA, self.setup.config.1)] {
            cx.rank(area, CHIP);
            cx.place(area, Some((Space::MEMORY, at)));
        }
        cx.rank(NOBODY, UNDER);
        cx.place(NOBODY, Some((bus.config(), 0)));
        let window = |at, len, shows| Window { space: Space::MEMORY, at, len, rank: host::MEMORY, shows, read_only: false, written: None };
        cx.window(0, self.setup.memory.map(|(at, len)| window(at, len, (bus.memory(), at))));
        cx.window(1, self.setup.ports.map(|(at, len)| window(at, len, (bus.ports(), 0))));
        self.lines(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        self.s = MacPciState { chosen: 0, pins: [0; 4] };
        self.resume(cx);
    }
    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        match place.area {
            host::ADDRESS if place.at != 0 => 0,
            host::DATA if self.setup.which.own_way() => {
                let (chosen, at) = common(self.s.chosen, place.at);
                host::read(chosen, cx.seat().bus, Place { at, ..place }, cx)
            }
            _ => host::read(self.s.chosen, cx.seat().bus, place, cx),
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let bus = cx.seat().bus;
        match place.area {
            host::ADDRESS if place.at == 0 => host::write(&mut self.s.chosen, bus, place, size, value, cx),
            host::DATA => {
                let (mut chosen, at) = if self.setup.which.own_way() { common(self.s.chosen, place.at) } else { (self.s.chosen, place.at) };
                host::write(&mut chosen, bus, Place { at, ..place }, size, value, cx);
            }
            _ => {}
        }
    }
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx) {
        let bit = 1 << (line % 32);
        if let Some(word) = self.s.pins.get_mut(usize::from(line / 32)) {
            *word = if high { *word | bit } else { *word & !bit };
        }
        self.lines(cx);
    }
}
