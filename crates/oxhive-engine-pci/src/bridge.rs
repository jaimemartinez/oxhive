// From: hw/pci/pci_bridge.c
// Public: PCI-to-PCI Bridge Architecture Specification 1.2, PCI-SIG, June 2003
//
// Release 10.0.16 of QEMU.
//
// QEMU PCI bus manager
//
// Copyright (c) 2004 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to dea
//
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
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM
//
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What every bridge between two buses does: which part of the one behind is seen in the one before it, and to which pin the ones behind go.
use crate::function::{Bus, Cx};
use crate::host::{raised, touches};
use crate::regs::{self, bridge, command};
use oxhive_engine_base::{Area, Lines, Space, Window};

/// Its first windows, and what it has in the bus behind: all ones where there is nobody.
pub(crate) const WINDOWS: u16 = 8;
pub(crate) fn nobody() -> Area {
    Area::new("pci-nobody", 256 << 20)
}
/// The pins of the devices behind, 4 for each.
pub(crate) const PINS: u16 = 128;
/// The lines that leave it for the bus before it, at its own place there, one for each pin.
pub(crate) fn pins_out(first: u16) -> Lines {
    Lines { name: "behind", first, count: 4 }
}

const VGA: u16 = 1 << 3;
const RESET: u16 = 1 << 6;

/// Shows the bus behind as the configuration says. `area` is that of `nobody`.
pub(crate) fn show(behind: Bus, area: u16, cx: &mut Cx) {
    let before = cx.seat().bus;
    cx.rank(area, crate::host::UNDER);
    cx.place(area, Some((behind.config(), 0)));

    let c = cx.config();
    let word = |at| u64::from(regs::word(c, at));
    let on = regs::word(c, regs::COMMAND);
    let (first, last) = (u64::from(c[bridge::SECONDARY]), u64::from(c[bridge::SUBORDINATE]));
    let vga = regs::word(c, bridge::CONTROL) & VGA != 0;
    // From the first address to the last one, in units of so many bits.
    let range = |on: bool, from: u64, to: u64, unit: u32| (on && to >= from).then(|| (from, (to - from).saturating_add(1 << unit)));
    let (io, memory) = (on & command::PORTS != 0, on & command::MEMORY != 0);
    let long = |low, high| (word(low) & 0xfff0) << 16 | u64::from(regs::long(c, high)) << 32;
    let ranges = [
        // The bus that hangs from it begins at 0 in its own space, and those farther behind keep their number.
        (before.config(), behind.config(), (first != 0 && last >= first).then_some((first << 20, 1 << 20)), true),
        (before.config(), behind.config(), (first != 0 && last > first).then(|| ((first + 1) << 20, (last - first) << 20)), false),
        (before.ports(), behind.ports(), range(io, u64::from(c[bridge::PORTS_BASE] & 0xf0) << 8, u64::from(c[bridge::PORTS_LIMIT] & 0xf0) << 8, 12), false),
        (before.memory(), behind.memory(), range(memory, (word(bridge::MEMORY_BASE) & 0xfff0) << 16, (word(bridge::MEMORY_LIMIT) & 0xfff0) << 16, 20), false),
        (before.memory(), behind.memory(), range(memory, long(bridge::PREFETCH_BASE, bridge::PREFETCH_BASE_HIGH), long(bridge::PREFETCH_LIMIT, bridge::PREFETCH_LIMIT_HIGH), 20), false),
        (before.memory(), behind.memory(), (vga && memory).then_some((0xa0000, 0x20000)), false),
        (before.ports(), behind.ports(), (vga && io).then_some((0x3b0, 0xc)), false),
        (before.ports(), behind.ports(), (vga && io).then_some((0x3c0, 0x20)), false),
    ];
    for (n, (space, shows, at, from_zero)) in (0..).zip(ranges) {
        let window = at.map(|(at, len): (u64, u64)| Window { space, at, len: len.min(u64::MAX - at), rank: 1, shows: (shows, if from_zero { 0 } else { at }), read_only: false });
        cx.window(n, window);
    }
}
/// Whether what was written changes what is shown.
pub(crate) fn moves(at: usize, len: usize) -> bool {
    touches(at, len, regs::COMMAND, 2) || touches(at, len, bridge::PRIMARY, 0x1c) || touches(at, len, bridge::CONTROL, 2)
}
/// The guest holds the bus behind in reset.
pub(crate) fn resets(cx: &Cx) -> bool {
    regs::word(cx.config(), bridge::CONTROL) & RESET != 0
}

pub(crate) fn line(pins: &mut [u32; 4], line: u16, high: bool) {
    let (word, bit) = (&mut pins[usize::from(line / 32) % 4], 1 << (line % 32));
    *word = if high { *word | bit } else { *word & !bit };
}
/// The pins go around by device: pin A of device 1 is B before the bridge.
pub(crate) fn pins(pins: &[u32; 4], first: u16, cx: &mut Cx) {
    let high = raised(pins).fold(0u8, |all, (device, pin)| all | 1 << ((device + pin) % 4));
    for n in 0..4 {
        cx.set(first + n, high >> n & 1 != 0);
    }
}
