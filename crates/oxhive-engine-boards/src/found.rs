// From: hw/pci-host/i440fx.c
// Public: PCI Local Bus Specification 3.0, PCI-SIG, February 2004
//
// Release 10.0.16 of QEMU.
//
// QEMU i440FX PCI Bridge Emulation
//
// Copyright (c) 2006 Fabrice Bellard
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
//! What the tables for a guest have to say of a PC, as it is when they are asked for: the firmware or the kernel may have moved it.
use crate::pc::Pc;
use oxhive_engine_base::{Slot, Space};
use oxhive_engine_pci::{Bus, Link, Seat, regs};
use std::sync::Arc;

const GIB: u64 = 1 << 30;
const TOP: u64 = 4 * GIB;
/// The I/O APIC is there: before it end the devices.
const LAST_LOW: u64 = 0xfebf_ffff;

/// Something of PCI, with what is behind it if it is a bridge or a port.
#[derive(Clone)]
pub struct Device {
    pub seat: Seat,
    pub slot: Arc<Slot>,
    /// Base, sub and interface: `0x03_00_00` is a VGA and `0x06_04_00` a bridge.
    pub class: u32,
    pub behind: Option<Bus>,
    /// It is a port of PCI Express: behind it there is only one place.
    pub is_port: bool,
    /// What is behind can be put and taken out while the machine runs, with the port telling the guest.
    pub plugs: bool,
    /// It can be taken out while the machine runs, if its bus has a number in `Found::buses`.
    pub goes: bool,
    /// The number that the guest puts in the name of a card (`acpi-index`), or 0.
    pub index: u32,
}

#[derive(Clone)]
pub struct Found {
    /// The port where the registers of ACPI begin, if they are on.
    pub power: Option<u16>,
    /// Where the configuration of PCI Express is in the memory, if it is: the first address and the last one.
    pub express: Option<(u64, u64)>,
    /// The places for the memory of the devices under 4 GiB and over, the first address and the last one. Whoever writes the tables takes `express` out of them.
    pub low: (u64, u64),
    pub high: (u64, u64),
    /// In the order in which they were put, of all the buses.
    pub devices: Vec<Device>,
    /// The buses where ACPI plugs, by their number (`BSEL`). It is empty without `Wanted::acpi_plugs`, and before `Pc::ready`.
    pub buses: Vec<Bus>,
}

impl Pc {
    pub fn found(&self) -> Found {
        let mut door = self.machine.door();
        let mut read = |seat: Seat, at: usize| {
            let mut b = [0; 4];
            door.read(seat.bus.config(), u64::from(seat.devfn) << 12 | at as u64, &mut b);
            u32::from_le_bytes(b)
        };
        let is_express = self.first().link == Link::Root;
        let first = self.first();
        let (power, on) = if is_express {
            let south = Seat { devfn: 0xf8, ..first };
            (read(south, 0x40), read(south, 0x44) & 0x80 != 0)
        } else {
            let power = Seat { devfn: 0x0b, ..first };
            (read(power, 0x40), read(power, 0x80) & 1 != 0)
        };
        let express = is_express.then(|| u64::from(read(first, 0x60)) | u64::from(read(first, 0x64)) << 32).filter(|r| r & 1 != 0).and_then(|r| {
            // 256, 128 or 64 MiB.
            let len = (256u64 << 20) >> (r >> 1 & 3);
            let at = r & 0xf_ffff_ffff & !(len - 1);
            (r >> 1 & 3 != 3).then_some((at, at + len - 1))
        });

        let mut devices = Vec::new();
        for (seat, slot) in self.seats() {
            let port = self.behind_of(slot);
            devices.push(Device { seat, slot: slot.clone(), class: read(seat, regs::REVISION) >> 8, behind: port.map(|p| p.0), is_port: port.is_some_and(|p| p.2 == Link::Port), plugs: port.is_some_and(|p| p.1), goes: !self.stays(slot), index: self.index_of(slot) });
        }

        // Over 4 GiB from the first device that is there, or from the first whole GiB after the memory.
        let here = |space: Space| space == Bus::ROOT.memory();
        let mut over: Option<(u64, u64)> = None;
        let mut also = |at: u64, len: u64| {
            if at >= TOP && len != 0 {
                let last = at.saturating_add(len - 1);
                over = Some(over.map_or((at, last), |(a, b)| (a.min(at), b.max(last))));
            }
        };
        for (_, slot) in self.seats().filter(|(s, _)| s.bus == Bus::ROOT) {
            for (place, area) in slot.places().0.into_iter().zip(&slot.shape().areas) {
                if let Some((space, at)) = place
                    && here(space)
                {
                    also(at, area.size);
                }
            }
            for w in slot.windows().into_iter().flatten().filter(|w| here(w.space)) {
                also(w.at, w.len);
            }
        }
        let whole = |n: u64| n.div_ceil(GIB).saturating_mul(GIB);
        let start = over.map_or(whole(TOP + self.above), |o| o.0);
        let least = whole(start.saturating_add(if is_express { 32 } else { 2 } * GIB)) - 1;
        Found {
            power: (on && power & 0xff80 != 0).then_some(power as u16 & 0xff80),
            express,
            low: (self.below, LAST_LOW),
            high: (start, over.map_or(least, |o| o.1.max(least))),
            devices,
            buses: self.numbers(),
        }
    }
}
