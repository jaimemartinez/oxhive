// From: hw/i386/pc_piix.c
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PC System Emulator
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
//! The `isapc` machine: a PC of before PCI. Everything is in the old bus: the slow chips, the ports of series and two cables of IDE. It has neither ACPI, nor HPET, nor I/O APIC, and one processor.
//!
//! Nothing covers its memory under 1 MiB, so the firmware is a copy in it, that a guest can write and that is there again after each reset.
use crate::pc::{self, Pc, Wanted};
use oxhive_engine_base::{Made, Refused};
use oxhive_engine_chips::wires;
use oxhive_engine_drives::isaide::IsaIde;
use std::sync::Arc;

/// The registers of each cable, the one of control, and its interrupt.
const CABLES: [(u64, u64, u16); 2] = [(0x1f0, 0x3f6, 14), (0x170, 0x376, 15)];

/// `low` is the end of the firmware, up to 128 KiB of it.
pub fn isapc(mut wanted: Wanted, low: Arc<[u8]>) -> Result<Pc, Refused> {
    if wanted.cpus > 1 {
        return Err(Refused::new(format!("Invalid SMP CPUs {}. The max CPUs supported by machine 'isapc' is 1", wanted.cpus)));
    }
    let (machine, below, above) = pc::begin(&mut wanted, |_, most| most.map_or(0xe000_0000, |m| m.min(0xe000_0000)))?;
    let south = machine.add("wires", Made::of::<wires::Wires>(wires::Setup { places: 0, first: 0, pci: 20, low })?)?;
    // Nobody has the power: it is only turned off from outside.
    let mut pc = Pc::small(machine, (below, above), &wanted, None, south.clone(), south)?;
    pc.serial_ports(wanted.serials)?;
    let mut drives = wanted.drives(2 * CABLES.len())?;
    for (n, d) in drives.iter_mut().enumerate() {
        if let Some(d) = d {
            // Each one tells itself from all the others of the machine, not only from those of its cable.
            d.serial.get_or_insert_with(|| format!("QM{:05}", n + 1));
        }
    }
    for (n, (its, (registers, control, irq))) in drives.chunks(2).zip(CABLES).enumerate() {
        let slot = pc.chip_made(&format!("ide{n}"), Made::of::<IsaIde>(its.to_vec())?, &[(0, registers), (1, control)], &[(0, irq)])?;
        pc.disks.push(slot);
    }
    pc.chips(&wanted, None)?;
    Ok(pc)
}
