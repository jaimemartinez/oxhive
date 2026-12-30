// From: hw/display/vga-pci.c
// From: hw/display/vga.c
// Public: docs/specs/standard-vga.rst of QEMU
//
// Release 10.0.16 of QEMU.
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
//! What the VGAs of all the buses have the same: where their registers are, and the card of PCI in its two kinds.
use crate::chip::{Vga, VgaState, video_memory, video_size};
use crate::edid::{EDID, Monitor, RATE, XMAX, XRES, YMAX, YRES};
use crate::regs::{dispi, mmio};
use oxhive_engine_base::{Area, Memory, Opt, Options, Place, Refused, Reset, Size, Space, Window};
use oxhive_engine_pci::{About, Bar, Cx, Function, Seat, Wide};

/// The memory that a VGA has under 1 MiB, and those of its registers that it has in ports.
const LEGACY: (u64, u64) = (0xa0000, 0x20000);
const PORTS: [(u16, u64); 5] = [(0x3b4, 2), (0x3ba, 1), (0x3c0, 16), (0x3d4, 2), (0x3da, 1)];

/// Of an area of a card, what it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Is {
    Edid,
    /// The ports from that one on.
    Ports(u16),
    /// The display registers, by an index and their data.
    Index,
    /// All of them, one after another.
    Display,
    More,
    Memory,
}

/// Those of a card that is the first screen of a PC, with their places in the ports and in the memory of its bus.
pub(crate) fn legacy() -> Vec<(Is, Area, bool, u64)> {
    let mut all = vec![(Is::Memory, Area::new("vga-memory", LEGACY.1).works(Size::One, Size::One).accepts(Size::One, Size::Eight), false, LEGACY.0)];
    all.extend(PORTS.map(|(at, len)| (Is::Ports(at), Area::new("vga", len).works(Size::One, Size::One), true, at.into())));
    // The data is also in the port of the middle, that is no multiple of 2.
    all.push((Is::Index, Area::new("vbe", 4).works(Size::Two, Size::Two).accepts(Size::Two, Size::Four).unaligned(), true, dispi::INDEX_PORT.into()));
    all
}

/// Where the picture is written, straight or by the windows of the first MiB.
pub(crate) fn window(space: Space, at: u64, len: u64, rank: i32, own: Option<Space>, from: u64) -> Option<Window> {
    Some(Window { space, at, len, rank, shows: (own?, from), read_only: false, written: None })
}
pub(crate) const WHOLE: u16 = 0;
pub(crate) const CHAINED: u16 = 1;
/// Over the area of the memory (1), that is over the rest of its bus.
pub(crate) const RANK_CHAINED: i32 = 2;

pub(crate) fn read(chip: &mut Vga, is: Is, edid: &[u8], at: u64, size: Size) -> u64 {
    match is {
        Is::Edid => (0..size.bytes()).rev().fold(0, |all, n| all << 8 | u64::from(edid.get(at as usize + n as usize).copied().unwrap_or(0))),
        Is::Ports(from) => {
            let from = from + at as u16;
            (0..size.bytes() as u16).fold(0, |all, n| all | u64::from(chip.port_read(from + n)) << (8 * n))
        }
        Is::Index if at == 0 => chip.display_index().into(),
        Is::Index => chip.display_read().into(),
        Is::Display => {
            chip.set_display_index((at / 2) as u16);
            chip.display_read().into()
        }
        Is::More => match at {
            0 => mmio::MORE_SIZE,
            mmio::MORE_ORDER => (if chip.s.big_first { mmio::BIG_FIRST } else { mmio::LITTLE_FIRST }).into(),
            _ => 0,
        },
        Is::Memory => chip.memory_read(at).into(),
    }
}

pub(crate) fn write(chip: &mut Vga, is: Is, at: u64, size: Size, value: u64) {
    match is {
        Is::Edid => {}
        // The lowest byte first, so that a word is an index and its value.
        Is::Ports(from) => {
            let from = from + at as u16;
            (0..size.bytes() as u16).for_each(|n| chip.port_write(from + n, (value >> (8 * n)) as u8));
        }
        Is::Index if at == 0 => chip.set_display_index(value as u16),
        Is::Index => chip.display_write(value as u16),
        Is::Display => {
            chip.set_display_index((at / 2) as u16);
            chip.display_write(value as u16);
        }
        Is::More => match value as u32 {
            mmio::BIG_FIRST if at == mmio::MORE_ORDER => chip.s.big_first = true,
            mmio::LITTLE_FIRST if at == mmio::MORE_ORDER => chip.s.big_first = false,
            _ => {}
        },
        Is::Memory => chip.memory_write(at, value as u8),
    }
}

/// The options that all have.
pub(crate) const VGAMEM: Opt = Opt { name: "vgamem_mb", kind: "number", about: "its memory, in MiB: from 1 to 512, a power of 2 (16; 8 for the one of ISA)" };
pub(crate) const BIG_FIRST: Opt = Opt { name: "big-endian-framebuffer", kind: "yes", about: "the highest byte of each point is the first one, until the guest says another thing (off)" };
const MMIO: Opt = Opt { name: "mmio", kind: "yes", about: "its registers are in a BAR too (on)" };
const MORE: Opt = Opt { name: "qemu-extended-regs", kind: "yes", about: "the guest can say the order of the bytes of the picture (on)" };

pub(crate) const NAMED: Opt = Opt { name: "global-vmstate", kind: "yes", about: "how QEMU called its state in old machines; it changes nothing here (off)" };

/// What a VGA of PCI is made with.
#[derive(Clone)]
pub struct How {
    video: Memory,
    size: u64,
    big_first: bool,
    registers: bool,
    more: bool,
    /// What the monitor says, if there is one.
    edid: Vec<u8>,
}

pub(crate) fn video(options: &Options, usual: u64) -> Result<(Memory, u64), Refused> {
    let size = video_size(options.number("vgamem_mb")?.unwrap_or(usual));
    Ok((video_memory(size)?, size))
}

/// The VGA of PCI: the one with which a PC begins (`FIRST`), or one more that has nothing in the ports nor under 1 MiB.
pub struct PciVga<const FIRST: bool> {
    chip: Vga,
    how: How,
    areas: Vec<Is>,
}

impl<const FIRST: bool> PciVga<FIRST> {
    fn bars(how: &How) -> Vec<(u64, Is, Area)> {
        let mut parts = Vec::new();
        if how.registers {
            if !how.edid.is_empty() {
                parts.push((mmio::EDID, Is::Edid, Area::new("edid", mmio::EDID_SIZE).works(Size::One, Size::Four)));
            }
            parts.push((mmio::PORTS, Is::Ports(mmio::PORTS_FROM), Area::new("vga ports", mmio::PORTS_SIZE).works(Size::One, Size::Two)));
            parts.push((mmio::DISPLAY, Is::Display, Area::new("display registers", mmio::DISPLAY_SIZE).works(Size::Two, Size::Two)));
            if how.more {
                parts.push((mmio::MORE, Is::More, Area::new("more registers", mmio::MORE_SIZE).works(Size::Four, Size::Four).accepts(Size::Four, Size::Four)));
            }
        }
        parts
    }
    fn chained(&self, cx: &mut Cx<'_, '_>) {
        if FIRST {
            let (bus, own) = (cx.seat().bus.memory(), cx.own());
            cx.window(CHAINED, self.chip.direct().and_then(|(at, len, from)| window(bus, at, len, RANK_CHAINED, own, from)));
        }
    }
}

impl<const FIRST: bool> Function for PciVga<FIRST> {
    const NAME: &'static str = if FIRST { "VGA" } else { "secondary-vga" };
    type Setup = How;
    type State = VgaState;

    const ROM: Option<&'static str> = if FIRST { Some("vgabios-stdvga.bin") } else { None };
    const OPTIONS: &'static [Opt] = if FIRST { &[VGAMEM, BIG_FIRST, MORE, EDID, XRES, YRES, XMAX, YMAX, RATE, NAMED, MMIO] } else { &[VGAMEM, BIG_FIRST, MORE, EDID, XRES, YRES, XMAX, YMAX, RATE] };
    fn setup(options: &Options) -> Result<How, Refused> {
        let (video, size) = video(options, 16)?;
        let yes = |name, usual| Ok::<_, Refused>(options.yes(name)?.unwrap_or(usual));
        let edid = if yes(EDID.name, true)? { Monitor::of(options)?.bytes(mmio::EDID_SIZE as usize)? } else { Vec::new() };
        Ok(How { edid, video, size, big_first: yes(BIG_FIRST.name, false)?, registers: yes(MMIO.name, true)?, more: yes(MORE.name, true)? })
    }

    fn new(how: How) -> Result<Self, Refused> {
        let chip = Vga::new(how.video.clone(), how.size, how.big_first)?;
        let mut areas: Vec<Is> = Self::bars(&how).into_iter().map(|p| p.1).collect();
        if FIRST {
            areas.extend(legacy().into_iter().map(|a| a.0));
        }
        Ok(PciVga { chip, how, areas })
    }
    fn about(&self, _: &Seat) -> About {
        let mut bars = vec![Bar { number: 0, wide: Wide::Prefetch, size: self.how.size, parts: vec![] }];
        if self.how.registers {
            bars.push(Bar { number: 2, wide: Wide::Memory, size: 4096, parts: Self::bars(&self.how).into_iter().map(|(at, _, area)| (at, area)).collect() });
        }
        About {
            vendor: 0x1234,
            device: 0x1111,
            revision: if self.how.registers && self.how.more { 2 } else { 0 },
            class: if FIRST { 0x03_00_00 } else { 0x03_80_00 },
            bars,
            areas: if FIRST { legacy().into_iter().map(|a| a.1).collect() } else { vec![] },
            ..About::default()
        }
    }
    fn memory(&self) -> Option<Memory> {
        Some(self.how.video.clone())
    }
    fn apart(how: &How) -> How {
        // With nothing else than the address space of the program it is made, and without it no trial is.
        How { video: how.video.copied().expect("memory for a trial"), ..how.clone() }
    }
    fn state(&mut self) -> &mut VgaState {
        &mut self.chip.s
    }
    fn check(&self, state: &VgaState) -> Result<(), Refused> {
        self.chip.check(state)
    }

    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        if FIRST {
            let bus = cx.seat().bus;
            for (n, (is, _, ports, at)) in (0..).zip(legacy()) {
                cx.place(n, Some((if ports { bus.ports() } else { bus.memory() }, at)));
                if is == Is::Memory {
                    cx.rank(n, 1);
                }
            }
        }
        self.chained(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx<'_, '_>) {
        self.chip.reset();
        self.resume(cx);
    }
    fn placed(&mut self, cx: &mut Cx<'_, '_>) {
        let own = cx.own();
        let at = cx.bar(0);
        cx.window(WHOLE, at.and_then(|(space, at)| window(space, at, self.how.size, 1, own, 0)));
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx<'_, '_>) -> u64 {
        self.areas.get(usize::from(place.area)).map_or(0, |is| read(&mut self.chip, *is, &self.how.edid, place.at, size))
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_, '_>) {
        let Some(is) = self.areas.get(usize::from(place.area)).copied() else { return };
        write(&mut self.chip, is, place.at, size, value);
        if is != Is::Memory {
            self.chained(cx);
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use oxhive_engine_base::Device;
    use oxhive_engine_pci::Pci;

    /// With 1 MiB, that the laws copy many times, and without its program, that a machine of trials may not have.
    pub fn how<const FIRST: bool>() -> <Pci<PciVga<FIRST>> as Device>::Setup {
        Pci::<PciVga<FIRST>>::setup(&Options([("vgamem_mb", "1"), ("romfile", ""), ("addr", "2")].map(|(n, v)| (n.into(), v.into())).into())).unwrap()
    }
}
