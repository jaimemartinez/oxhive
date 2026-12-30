// From: hw/pci/pci.c
// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004
//
// Release 10.0.16 of QEMU.
//
// Copyright (c) 2004 Fabrice Bellard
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
//! The configuration of a function as its [`About`] says it: how it begins, what can be written, and where its areas go.
use crate::about::{About, Bar, Cap, Wide};
use crate::function::{Function, Link, PINS, Seat};
use crate::regs::{self, bridge, cap, command, status};
use crate::virtuals::Sriov;
use oxhive_engine_base::{Area, BarOf, Lines, Refused, Shape, Size, Space};

/// The configuration, before anything happens to it. It is worked out once.
pub struct Layout {
    pub seat: Seat,
    /// How each byte is after a reset, which bits can be written, and which go off when 1 is written.
    pub begin: Vec<u8>,
    pub mask: Vec<u8>,
    pub clears: Vec<u8>,
    pub(crate) bars: Vec<Window>,
    /// The bytes of the ROM, and its area.
    pub(crate) rom: Option<(u16, Vec<u8>)>,
    pub(crate) msi: Option<Msi>,
    pub(crate) msix: Option<Msix>,
    pub(crate) power: Option<usize>,
    /// Where the control of the device is in the capability of PCI Express, if the function can be reset by it.
    pub(crate) resets: Option<usize>,
    pub(crate) pin: u16,
    /// It has a pin.
    pub(crate) wired: bool,
    pub(crate) off: u16,
    pub(crate) reset: u16,
    /// The first area that is in no BAR.
    pub(crate) free: u16,
    /// How many areas are of the function.
    pub(crate) own: u16,
    pub(crate) shape: Shape,
    /// Its virtual functions. In the layout of one of them, `first` is where its areas begin; in any other it is 0.
    pub(crate) sriov: Option<Sriov>,
    pub(crate) virtuals: Vec<Layout>,
    pub(crate) first: u16,
}

pub(crate) struct Window {
    pub at: usize,
    pub wide: Wide,
    pub size: u64,
    /// It is that of the ROM, that has a bit to be seen.
    rom: bool,
    /// The area of the engine, and where it begins.
    pub parts: Vec<(u16, u64)>,
}

#[derive(Clone, Copy)]
pub(crate) struct Msi {
    pub at: usize,
    pub count: u32,
    pub wide: bool,
    pub masks: bool,
}

impl Msi {
    /// Where the bits are that hold each one, and after them those that wait.
    pub fn holds(&self) -> usize {
        self.at + if self.wide { 16 } else { 12 }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Msix {
    pub at: usize,
    pub count: u16,
}

/// The area of the configuration.
pub(crate) const CONFIG: u16 = 0;

struct Making {
    begin: Vec<u8>,
    mask: Vec<u8>,
    clears: Vec<u8>,
    used: Vec<bool>,
}

impl Making {
    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.begin[at..at + bytes.len()].copy_from_slice(bytes);
    }
    fn allow(&mut self, at: usize, bits: &[u8]) {
        self.mask[at..at + bits.len()].copy_from_slice(bits);
    }

    /// Gives a capability of `len` bytes its place, read-only, at the head of the list.
    fn cap(&mut self, id: u8, at: Option<u8>, len: usize) -> Result<usize, Refused> {
        let bad = |why: &str| Refused::new(format!("the capability {id:#x} of {len} bytes {why}"));
        let free = |used: &[bool], at: usize| used.get(at..at + len).is_some_and(|u| !u.contains(&true));
        // They are only of the first 256 bytes, also in an express one.
        let used = &self.used[..256];
        let at = match at {
            Some(at) => usize::from(at),
            None => (regs::OWN..256).step_by(4).find(|at| free(used, *at)).ok_or_else(|| bad("does not fit"))?,
        };
        if at < regs::OWN || at % 4 != 0 || !free(used, at) {
            return Err(bad("goes over something else"));
        }
        self.used[at..(at + len).next_multiple_of(4)].fill(true);
        self.mask[at..at + len].fill(0);
        let next = std::mem::replace(&mut self.begin[regs::CAPS], at as u8);
        self.put(at, &[id, next]);
        self.begin[regs::STATUS] |= status::CAPS as u8;
        Ok(at)
    }
}

impl Layout {
    pub(crate) fn of<F: Function>(f: &F, seat: Seat) -> Result<Layout, Refused> {
        Layout::new(f.about(&seat), seat).map_err(|e| Refused::new(format!("{}: {e}", F::NAME)))
    }

    pub fn new(about: About, seat: Seat) -> Result<Layout, Refused> {
        let len = if about.express { 4096 } else { 256 };
        let mut m = Making { begin: vec![0; len], mask: vec![0; len], clears: vec![0; len], used: vec![false; len] };
        m.put(regs::VENDOR, &about.vendor.to_le_bytes());
        m.put(regs::DEVICE, &about.device.to_le_bytes());
        m.put(regs::REVISION, &[about.revision]);
        m.put(regs::CLASS, &about.class.to_le_bytes()[..3]);
        m.put(regs::HEADER, &[u8::from(about.bridge) | if seat.multifunction { regs::MULTIFUNCTION } else { 0 }]);
        if !about.bridge {
            let (vendor, device) = about.subsystem.unwrap_or((0x1af4, 0x1100));
            m.put(regs::SUBSYSTEM, &vendor.to_le_bytes());
            m.put(regs::SUBSYSTEM + 2, &device.to_le_bytes());
        }
        if let Some(pin) = about.pin {
            if pin > 3 {
                return Err(Refused::new(format!("there is no pin {pin}")));
            }
            m.put(regs::PIN, &[pin + 1]);
        }
        m.allow(regs::CACHE_LINE, &[0xff]);
        m.allow(regs::LINE, &[0xff]);
        m.allow(regs::COMMAND, &(command::PORTS | command::MEMORY | command::MASTER | command::SERR | command::NO_PIN).to_le_bytes());
        m.mask[regs::OWN..].fill(0xff);
        m.clears[regs::STATUS..regs::STATUS + 2].copy_from_slice(&status::FAULTS.to_le_bytes());
        if about.bridge {
            m.allow(bridge::PRIMARY, &[0xff; 4]);
            m.allow(bridge::PORTS_BASE, &[0xf0; 2]);
            for at in [bridge::MEMORY_BASE, bridge::MEMORY_LIMIT, bridge::PREFETCH_BASE, bridge::PREFETCH_LIMIT] {
                m.allow(at, &0xfff0u16.to_le_bytes());
            }
            m.allow(bridge::PREFETCH_BASE_HIGH, &[0xff; 8]);
            // Its window of memory that can be read ahead has 64 bits.
            m.begin[bridge::PREFETCH_BASE] = 1;
            m.begin[bridge::PREFETCH_LIMIT] = 1;
            m.allow(bridge::CONTROL, &0x0bffu16.to_le_bytes());
            m.clears[bridge::CONTROL + 1] = 4;
        }

        let mut areas = vec![Area::new("pci-config", len as u64)];
        let mut bars: Vec<Window> = Vec::new();
        let mut taken = [false; 6];
        let most = if about.bridge { 2 } else { 6 };
        for Bar { number, wide, size, parts } in about.bars {
            let bad = |why: &str| Refused::new(format!("BAR {number}: {why}"));
            let n = usize::from(number);
            let last = n + usize::from(wide.is_64());
            if last >= most || taken[n..=last].contains(&true) {
                return Err(bad("there is no room for it"));
            }
            taken[n..=last].fill(true);
            let least = if wide == Wide::Ports { 4 } else { 16 };
            if !size.is_power_of_two() || size < least || !wide.is_64() && size > 1 << 31 {
                return Err(bad("that is no size for one"));
            }
            if parts.iter().any(|(at, a)| at.checked_add(a.size).is_none_or(|end| end > size)) {
                return Err(bad("something in it goes out of it"));
            }
            let at = regs::BARS + 4 * n;
            m.put(at, &[wide.bits()]);
            let bits = !(size - 1);
            m.allow(at, &bits.to_le_bytes()[..if wide.is_64() { 8 } else { 4 }]);
            let mut w = Window { at, wide, size, rom: false, parts: Vec::new() };
            for (at, area) in parts {
                w.parts.push((areas.len() as u16, at));
                areas.push(area);
            }
            bars.push(w);
        }
        let free = areas.len() as u16;
        areas.extend(about.areas);
        let own = areas.len() as u16 - 1;

        let (mut msi, mut msix, mut power, mut resets) = (None, None, None, None);
        // Where the capability of PCI Express is, and those of errors.
        let mut express = None;
        let errors: Vec<usize> = about.extended.iter().filter(|e| e.id == 1 && e.bytes.len() >= 8).map(|e| e.at.into()).collect();
        for c in about.caps {
            match c {
                Cap::Plain { id, at, bytes, mask, clears } => {
                    if mask.len() > bytes.len() || clears.len() > bytes.len() {
                        return Err(Refused::new(format!("the capability {id:#x} says more bits than it has")));
                    }
                    let at = m.cap(id, at, bytes.len() + 2)? + 2;
                    if id == cap::EXPRESS && bytes.len() >= 6 {
                        express = Some(at - 2);
                        resets = (bytes[5] & 0x10 != 0).then_some(at + 6);
                    }
                    m.put(at, &bytes);
                    m.allow(at, &mask);
                    m.clears[at..at + clears.len()].copy_from_slice(&clears);
                }
                Cap::Msi { at, count, wide, masks } => {
                    if !count.is_power_of_two() || count > 32 || msi.is_some() {
                        return Err(Refused::new("MSI: that is no number of messages"));
                    }
                    let len = 10 + if wide { 4 } else { 0 } + if masks { 10 } else { 0 };
                    let at = m.cap(cap::MSI, at, len)?;
                    let flags = (count.trailing_zeros() as u16) << 1 | u16::from(wide) << 7 | u16::from(masks) << 8;
                    m.put(at + 2, &flags.to_le_bytes());
                    m.allow(at + 2, &[0x71, 0, 0xfc, 0xff, 0xff, 0xff]);
                    let mut next = at + 8;
                    if wide {
                        m.allow(next, &[0xff; 4]);
                        next += 4;
                    }
                    m.allow(next, &[0xff; 2]);
                    if masks {
                        m.allow(next + 4, &(u32::MAX >> (32 - u32::from(count))).to_le_bytes());
                    }
                    msi = Some(Msi { at, count: count.into(), wide, masks });
                }
                Cap::Msix { at, count, table, pending } => {
                    if count == 0 || count > 2048 || msix.is_some() {
                        return Err(Refused::new("MSI-X: that is no number of messages"));
                    }
                    let at = m.cap(cap::MSIX, at, 12)?;
                    m.put(at + 2, &(count - 1).to_le_bytes());
                    m.allow(at + 2, &[0, 0xc0]);
                    let sizes = [u64::from(count) * 16, u64::from(count).div_ceil(64) * 8];
                    for (n, ((bar, from), size)) in [table, pending].into_iter().zip(sizes).enumerate() {
                        let w = bars.iter_mut().find(|w| w.at == regs::BARS + 4 * usize::from(bar));
                        let Some(w) = w.filter(|w| w.wide != Wide::Ports && from % 8 == 0 && u64::from(from) + size <= w.size) else {
                            return Err(Refused::new(format!("MSI-X: its table does not fit in BAR {bar}")));
                        };
                        m.put(at + 4 + 4 * n, &(from | u32::from(bar)).to_le_bytes());
                        w.parts.push((areas.len() as u16, from.into()));
                        areas.push(Area::new(["msix-table", "msix-pba"][n], size).accepts(Size::Four, Size::Eight).works(Size::Four, Size::Four));
                    }
                    msix = Some(Msix { at, count });
                }
                Cap::Express { at, version, resets: can, link } => {
                    let bad = match version {
                        1 => can || link != 0,
                        2 => false,
                        _ => true,
                    };
                    if bad || resets.is_some() {
                        return Err(Refused::new(format!("there is no such capability of PCI Express of version {version}")));
                    }
                    let at = m.cap(cap::EXPRESS, at, if version == 1 { 20 } else { 60 })?;
                    express = Some(at);
                    let kind = if seat.link == Link::Root { 9 } else { 0 };
                    m.put(at + 2, &[version | kind << 4, 0]);
                    // Error reporting by role and extended tags; no wait for sleep.
                    let device = 0x8020 | if can { 1 << 28 } else { 0u32 };
                    m.put(at + 4, &device.to_le_bytes());
                    // 2.5 GT/s and one lane, also without a link.
                    m.put(at + 0x0c, &0x411u32.to_le_bytes());
                    m.put(at + 0x12, &0x11u16.to_le_bytes());
                    if version == 2 {
                        m.allow(at + 8, &[0x0f, if can { 0x80 } else { 0 }]);
                        m.clears[at + 0x0a] = 0x0f;
                        m.allow(at + 0x10, &link.to_le_bytes());
                        m.put(at + 0x24, &0x0030_0000u32.to_le_bytes());
                        m.allow(at + 0x28, &[0, 0x80]);
                    }
                    resets = can.then_some(at + 8);
                }
                Cap::Power { at } => {
                    let at = m.cap(cap::POWER, at, 8)?;
                    // Version 3.
                    m.put(at + 2, &[3, 0]);
                    m.allow(at + 4, &[3]);
                    power = Some(at);
                }
            }
        }
        let mut rom = None;
        let bytes = seat.rom.bytes.map_or(about.rom, <[u8]>::to_vec);
        if !bytes.is_empty() && !seat.rom.hidden {
            if seat.rom.size != 0 && bytes.len() > seat.rom.size as usize {
                return Err(Refused::new("its ROM does not fit in its size"));
            }
            let size = bytes.len().next_power_of_two().max(2048).max(seat.rom.size as usize);
            if size > 32 << 20 {
                return Err(Refused::new("its ROM has more than 32 MiB"));
            }
            let at = if about.bridge { bridge::ROM } else { regs::ROM };
            m.allow(at, &(!(size as u32 - 1) | 1).to_le_bytes());
            let area = areas.len() as u16;
            areas.push(Area::new("rom", size as u64));
            bars.push(Window { at, wide: Wide::Memory, size: size as u64, rom: true, parts: vec![(area, 0)] });
            rom = Some((area, bytes));
        }
        let mut before: Option<usize> = None;
        for e in about.extended.into_iter().chain(about.virtuals.as_ref().map(|v| v.cap())) {
            let (at, len) = (usize::from(e.at), e.bytes.len() + 4);
            if !about.express || at < 256 || at % 4 != 0 || before.is_none() != (at == 256) || at + len > 4096 || m.used[at..at + len].contains(&true) || before.is_some_and(|b| b > at) || e.mask.len().max(e.clears.len()) > e.bytes.len() {
                return Err(Refused::new(format!("the capability {:#x} cannot be at {at:#x}", e.id)));
            }
            m.used[at..at + len].fill(true);
            m.mask[at..at + len].fill(0);
            m.put(at, &(u32::from(e.id) | u32::from(e.version) << 16).to_le_bytes());
            m.put(at + 4, &e.bytes);
            m.allow(at + 4, &e.mask);
            m.clears[at + 4..at + 4 + e.clears.len()].copy_from_slice(&e.clears);
            if let Some(b) = before.replace(at) {
                // The place of the next one is in the 12 highest bits.
                m.begin[b + 2] |= (at as u8 & 0x0f) << 4;
                m.begin[b + 3] = (at >> 4) as u8;
            }
        }
        for (at, bytes) in &about.begin {
            m.begin.get_mut(usize::from(*at)..usize::from(*at) + bytes.len()).ok_or_else(|| Refused::new("it says a byte that its configuration has not"))?.copy_from_slice(bytes);
        }
        for (at, bytes) in &about.mask {
            m.mask.get_mut(usize::from(*at)..usize::from(*at) + bytes.len()).ok_or_else(|| Refused::new("it says a byte that its configuration has not"))?.copy_from_slice(bytes);
        }
        if let Some(at) = express.filter(|_| seat.older.no_tag) {
            m.begin[at + 4] &= !0x20;
        }
        for at in errors.into_iter().filter(|_| seat.older.no_mask) {
            m.begin[at + 8..at + 12].fill(0);
            m.mask[at + 8..at + 12].fill(0);
        }
        if seat.older.latency && about.bridge && about.express {
            m.mask[bridge::LATENCY] = 0xff;
        }
        for (mask, clears) in m.mask.iter_mut().zip(&m.clears) {
            *mask &= !clears;
        }

        for w in &bars {
            let number = if w.rom { 6 } else { ((w.at - regs::BARS) / 4) as u8 };
            let of = BarOf { number, size: w.size, ports: w.wide == Wide::Ports, wide: w.wide.is_64(), prefetch: matches!(w.wide, Wide::Prefetch | Wide::Prefetch64) };
            w.parts.iter().for_each(|(area, _)| areas[usize::from(*area)].bar = Some(of));
        }
        let (sriov, virtuals) = match about.virtuals {
            Some(v) => {
                let (sriov, all) = v.layouts(&seat, areas.len())?;
                // Theirs are not those of this one.
                areas.extend(all.iter().flat_map(|l| l.shape.areas.iter().map(|a| Area { bar: None, ..a.clone() })));
                (Some(sriov), all)
            }
            None => (None, Vec::new()),
        };

        let after = |lines: &[Lines]| lines.iter().map(|l| l.first.saturating_add(l.count)).max().unwrap_or(0);
        let (mut lines_in, mut lines_out) = (about.lines_in, about.lines_out);
        let (off, pin) = (after(&lines_in), after(&lines_out));
        lines_in.push(Lines { name: "pci-off", first: off, count: 1 });
        lines_in.push(Lines { name: "pci-reset", first: off + 1, count: 1 });
        lines_out.push(Lines { name: PINS[usize::from(about.pin.unwrap_or(0))], first: pin, count: 1 });
        Ok(Layout { seat, begin: m.begin, mask: m.mask, clears: m.clears, bars, rom, msi, msix, power, resets, pin, wired: about.pin.is_some(), off, reset: off + 1, free, own, shape: Shape { areas, lines_in, lines_out }, sriov, virtuals, first: 0 })
    }
}

impl Window {
    pub fn is_rom(&self) -> bool {
        self.rom
    }
    /// Whether these bytes of the configuration are of its address.
    pub fn is_at(&self, from: usize, to: usize) -> bool {
        from < self.at + 8 && to > self.at
    }

    /// Where the guest put it, if it is somewhere.
    pub fn place(&self, config: &[u8], seat: &Seat) -> Option<(Space, u64)> {
        let on = regs::word(config, regs::COMMAND);
        let (space, needs) = if self.wide == Wide::Ports { (seat.bus.ports(), command::PORTS) } else { (seat.bus.memory(), command::MEMORY) };
        if on & needs == 0 {
            return None;
        }
        if self.rom && config.get(self.at).is_none_or(|b| b & 1 == 0) {
            return None;
        }
        let at = regs::number(config, self.at, if self.wide.is_64() { 8 } else { 4 }) & !(self.size - 1);
        // One at 0 has not been put yet. One of 32 bits that would reach the last address is one that is being measured, and so is one of 64.
        let last = at.checked_add(self.size - 1)?;
        let top = if self.wide.is_64() { u64::MAX } else { u32::MAX.into() };
        (at != 0 && last < top).then_some((space, at))
    }
}
