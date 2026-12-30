// From: hw/pci-host/pam.c
// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004, 3.2.2.3.2
// Spec: docs/engine-specs/pcie.md
//
// Release 10.0.16 of QEMU.
//
// QEMU Smram/pam logic implementation
//
// Copyright (c) 2006 Fabrice Bellard
// Copyright (c) 2011 Isaku Yamahata
//                    VA Linux Systems Japan K.K.
// Copyright (c) 2012 Jason Baron
//
// Split out from piix.c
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
//! What the bridges between the processors and the first bus have in common: the two ports of the configuration, and the memory that a board has aside so as to show it by parts.
use crate::function::{Bus, Cx};
use crate::regs;
use oxhive_engine_base::{Area, Place, Size, Space, Window};

/// The memory of the machine, in one row from 0. The board gives it (`set_memory_of`) and shows its two halves in `Space::MEMORY`, with rank 0.
pub const RAM: Space = Space(8);
/// What a processor sees while it is in SMM. It is all of `Space::MEMORY` but for what the bridge hides there.
pub const SMM: Space = Space(9);
/// All ones, from 0 to 4 GiB: what is closed is a window to it.
pub const CLOSED: Space = Space(10);

/// The rank of the windows of the memory, of what the bridges put over it, and of the bus, which is seen where there is nothing else.
pub const OVER: i32 = 1;
pub const MEMORY: i32 = 0;
pub const UNDER: i32 = -1;

pub(crate) const ADDRESS: u16 = 0;
pub(crate) const DATA: u16 = 1;
const NOBODY: u16 = 2;
const HIDDEN: u16 = 3;

/// Areas in no BAR, of any of these bridges.
pub(crate) fn areas() -> Vec<Area> {
    vec![
        Area::new("pci-conf-idx", 4),
        Area::new("pci-conf-data", 4),
        // What there is where there is no function: all ones, in each bus.
        Area::new("pci-nobody", 256 << 20),
        Area::new("closed", 1 << 32).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight),
    ]
}
/// Where they are, for ever.
pub(crate) fn places(bus: Bus, cx: &mut Cx) {
    cx.place(ADDRESS, Some((Space::PORTS, 0xcf8)));
    cx.place(DATA, Some((Space::PORTS, 0xcfc)));
    cx.rank(NOBODY, UNDER);
    cx.place(NOBODY, Some((bus.config(), 0)));
    cx.place(HIDDEN, Some((CLOSED, 0)));
}

/// `chosen` is what the guest wrote in the first port.
pub(crate) fn read(chosen: u32, bus: Bus, place: Place, cx: &mut Cx) -> u64 {
    match place.area {
        // Whatever the port, its lowest bytes.
        ADDRESS => chosen.into(),
        DATA if chosen >> 31 != 0 => {
            cx.pass(bus.config(), aimed(chosen, place.at));
            0
        }
        _ => u64::MAX,
    }
}
pub(crate) fn write(chosen: &mut u32, bus: Bus, place: Place, size: Size, value: u64, cx: &mut Cx) {
    match place.area {
        ADDRESS if size == Size::Four => *chosen = value as u32,
        DATA if *chosen >> 31 != 0 => cx.pass(bus.config(), aimed(*chosen, place.at)),
        _ => {}
    }
}
/// Bus, device and function are together from bit 8 on in the port, and from bit 12 on in the space. The two lowest bits count too.
fn aimed(chosen: u32, port: u64) -> u64 {
    u64::from(chosen >> 8 & 0xffff) << 12 | u64::from(chosen & 0xff) | port & 3
}

/// The 13 pieces of the memory from 0xC0000 to 0xFFFFF, that go to the bus, to the memory or to both by the 7 registers from `at` on.
pub(crate) fn pam(first_window: u16, at: usize, bus: Bus, cx: &mut Cx) {
    for n in 0..13u16 {
        // The highest one, of 64 KiB, has the high half of the first register. The others have 16 KiB, and the low half comes first.
        let (start, len) = if n == 0 { (0xf0000, 0x10000) } else { (0xbc000 + u64::from(n) * 0x4000, 0x4000) };
        let register = cx.config().get(at + usize::from(n.div_ceil(2))).copied().unwrap_or(0);
        let how = if n % 2 == 0 { register >> 4 } else { register } & 3;
        let shows = if how == 0 { bus.memory() } else { RAM };
        cx.window(first_window + n, Some(Window { space: Space::MEMORY, at: start, len, rank: OVER, shows: (shows, start), read_only: how == 1, written: None }));
    }
}
pub(crate) const PAMS: u16 = 13;

/// A window of `len` bytes over what there is, or none.
pub(crate) fn show(n: u16, on: bool, space: Space, at: u64, len: u64, shows: (Space, u64), cx: &mut Cx) {
    cx.window(n, (on && len != 0).then_some(Window { space, at, len, rank: OVER, shows, read_only: false, written: None }));
}

/// A byte of its configuration.
pub(crate) fn byte(cx: &Cx, at: usize) -> u8 {
    regs::number(cx.config(), at, 1) as u8
}
/// Whether bytes that were written are of these registers.
pub(crate) fn touches(at: usize, len: usize, register: usize, bytes: usize) -> bool {
    at < register + bytes && at + len > register
}
/// Which pins of the bus are high, of 4 for each of its 32 devices: device and pin.
pub(crate) fn raised(pins: &[u32; 4]) -> impl Iterator<Item = (usize, usize)> {
    let mut left = *pins;
    std::iter::from_fn(move || {
        let n = left.iter().position(|w| *w != 0)?;
        let line = n * 32 + left[n].trailing_zeros() as usize;
        left[n] &= left[n] - 1;
        Some((line / 4, line % 4))
    })
}
