// From: hw/i386/pc.c
// Spec: docs/engine-specs/interrupts.md
// Spec: docs/engine-specs/hpet.md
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
//! The slow chips that every PC has, and how their interrupts are joined.
//!
//! The lines 0 to 15 go to the 8259 and to the I/O APIC, and the others only to the second. Line 0 enters the I/O APIC by its pin 2. A PC without PCI has neither the I/O APIC nor the HPET.
use crate::pc::{Pc, Wanted, line};
use oxhive_engine_base::{Device, Machine, Made, Refused, Slot, Space};
use oxhive_engine_chips::{dma, floppy, hpet, ioapic, keyboard, lapic, pic, pit, port92, rtc, vmport};
use oxhive_engine_pci::host::CHIP;
use std::sync::Arc;

/// What a processor of the engine does with its local APIC, by its number: the module `lapic` says how. That of the last one is where it takes the vector of the 8259.
pub const APIC: [Space; 3] = [Space(12), Space(13), Space(14)];
pub const TAKE: Space = Space(15);
/// Where a processor leaves its registers when its guest calls VMware: the module `vmport` says how.
pub const VMWARE: Space = Space(5);

const HPET: u64 = 0xfed0_0000;
const IOAPIC: u64 = 0xfec0_0000;

impl Pc {
    fn slow<D: Device>(&self, name: &str, setup: D::Setup, ports: &[(u16, u64)], interrupts: &[(u16, u16)]) -> Result<Arc<Slot>, Refused> {
        self.chip_made(name, Made::of::<D>(setup)?, ports, interrupts)
    }

    /// `hpet_lines`: those that the timers of the HPET may take. Without them there is no HPET, and the I/O APIC only comes with PCI.
    pub(crate) fn chips(&mut self, wanted: &Wanted, hpet_lines: Option<u32>) -> Result<(), Refused> {
        let cpus = wanted.cpus.max(1);
        let keyboard = keyboard::Setup::default();
        let keyboard = self.slow::<keyboard::Keyboard>("i8042", keyboard, &[(0, 0x60), (1, 0x64)], &[(0, 1), (1, 12)])?;
        if let Some(setup) = &wanted.vmware {
            let vmware = self.slow::<vmport::VmPort>("vmport", setup.clone(), &[], &[])?;
            self.machine.place(&vmware, 0, Some((VMWARE, 0)));
            self.machine.join(&vmware, line(&vmware.shape().lines_out, "mouse")?, &keyboard, keyboard::MOUSE_EVENT);
        }
        self.slow::<port92::Port92>("port92", (), &[(0, 0x92)], &[])?;
        let dma = |name, wide, chan, cont, page| self.slow::<dma::Dma>(name, dma::Setup { wide }, &[(0, chan), (1, cont), (2, page), (3, page + 6)], &[]);
        let first = dma("dma0", false, 0, 8, 0x81)?;
        dma("dma1", true, 0xc0, 0xd0, 0x89)?;
        if let Some(setup) = &wanted.floppy {
            let floppy = self.slow::<floppy::Floppy>("isa-fdc", *setup, &[(0, 0x3f1), (1, 0x3f7)], &[(floppy::IRQ, 6)])?;
            let (asks, may) = (line(&first.shape().lines_in, "dreq")?, line(&first.shape().lines_out, "dack")?);
            self.machine.join(&floppy, floppy::DMA, &first, asks + 2);
            self.machine.join(&first, may + 2, &floppy, line(&floppy.shape().lines_in, "dack")?);
            self.floppy = Some(floppy);
        }
        let clock = wanted.clock.clone().unwrap_or(rtc::Setup { base_year: 2000, ..rtc::Setup::default() });
        let clock = self.slow::<rtc::Rtc>("rtc", clock, &[(0, 0x70)], &[])?;
        // Without ACPI nobody sends it to sleep.
        if let Ok(suspend) = line(&self.power.shape().lines_out, "suspend") {
            self.machine.join(&self.power, suspend, &clock, rtc::SUSPEND);
        }
        self.remember(cpus, wanted.floppy.as_ref());

        match hpet_lines.filter(|_| !wanted.no_hpet) {
            Some(lines) => self.high_clock(&clock, lines)?,
            None => self.machine.join(&clock, 0, &self.south, line(&self.south.shape().lines_in, "isa")? + 8),
        }
        if !wanted.kernel {
            self.controllers(wanted)?;
        }
        Ok(())
    }

    /// The clock and the 8254 go through the HPET, that can take their place.
    fn high_clock(&mut self, clock: &Arc<Slot>, hpet_lines: u32) -> Result<(), Refused> {
        let hpet = self.machine.add("hpet", Made::of::<hpet::Hpet>(hpet::Setup { lines: hpet_lines, ..hpet::Setup::default() })?)?;
        self.machine.place(&hpet, 0, Some((Space::MEMORY, HPET)));
        self.machine.rank(&hpet, 0, CHIP);
        let isa = line(&self.south.shape().lines_in, "isa")?;
        for n in 0..16 {
            self.machine.join(&hpet, n, &self.south, isa + n);
        }
        self.feeds.extend((16..24).map(|n| (hpet.clone(), n, n)));
        self.machine.join(clock, 0, &hpet, 1);
        self.hpet = Some(hpet);
        Ok(())
    }

    /// Those of the engine, when the kernel does not have them.
    fn controllers(&mut self, wanted: &Wanted) -> Result<(), Refused> {
        let cpus = wanted.cpus.max(1);
        let m: &Arc<Machine> = &self.machine;
        let pci = self.seats().next().is_some();
        let pit = self.slow::<pit::Pit>("pit", pit::Setup { listeners: 1 + u8::from(pci) }, &[(0, 0x40), (1, 0x61)], &[])?;
        let pic = self.slow::<pic::Pic>("pic", (), &[(0, 0x20), (1, 0xa0), (2, 0x4d0)], &[])?;
        m.place(&pic, 3, Some((TAKE, 0)));
        // The machines of before have an older one.
        let version = if wanted.says(self.version, &["ioapic"]).fitting::<u8>("version")? == Some(0x11) { 0x11 } else { 0x20 };
        let ioapic = if pci {
            let slot = m.add("ioapic", Made::of::<ioapic::IoApic>(ioapic::Setup { version })?)?;
            m.place(&slot, 0, Some((Space::MEMORY, IOAPIC)));
            m.rank(&slot, 0, CHIP);
            Some(slot)
        } else {
            None
        };
        let apic = m.add("apic", Made::of::<lapic::Apics>(lapic::Setup { ids: (0..cpus).collect(), external: (TAKE, 0), ..lapic::Setup::default() })?)?;
        for (area, space) in APIC.into_iter().enumerate() {
            m.place(&apic, area as u16, Some((space, 0)));
        }

        for (from, out, gsi) in self.lines() {
            if gsi < 16 {
                m.join(&from, out, &pic, gsi);
            }
            if let Some(ioapic) = &ioapic {
                m.join(&from, out, ioapic, if gsi == 0 { 2 } else { gsi });
            }
        }
        if let Some(hpet) = &self.hpet {
            m.join(&pit, 0, hpet, 0);
            m.join(hpet, line(&hpet.shape().lines_out, "replaces")?, &pit, line(&pit.shape().lines_in, "replaced")?);
        } else {
            m.join(&pit, 0, &self.south, line(&self.south.shape().lines_in, "isa")?);
        }
        // Each one says when nobody would hear the 8254, that sleeps then.
        let deaf = line(&pit.shape().lines_in, "deaf")?;
        m.join(&pic, line(&pic.shape().lines_out, "deaf")?, &pit, deaf);
        if let Some(ioapic) = &ioapic {
            m.join(ioapic, line(&ioapic.shape().lines_out, "deaf")? + 2, &pit, deaf + 1);
        }

        m.join(&pic, line(&pic.shape().lines_out, "unnamed-gpio-out")?, &apic, lapic::EXTERNAL);
        if let Some(ioapic) = &ioapic {
            m.join(&apic, line(&apic.shape().lines_out, "ends")?, ioapic, ioapic::ENDS);
        }
        m.signals_to(&apic, lapic::MESSAGES);
        self.apic = Some(apic);
        Ok(())
    }

    /// What an old firmware looks for in the memory of the clock: how much memory there is, the processors and from what to start.
    fn remember(&self, cpus: u32, floppy: Option<&floppy::Setup>) {
        let mut door = self.machine.door();
        let mut keep = |at: u8, bytes: &[u8]| {
            for (n, b) in bytes.iter().enumerate() {
                door.write(Space::PORTS, 0x70, &[at + n as u8]);
                door.write(Space::PORTS, 0x71, &[*b]);
            }
        };
        let word = |n: u64| (n.min(0xffff) as u16).to_le_bytes();
        keep(0x15, &word((self.below >> 10).min(640)));
        let extended = word(self.below.saturating_sub(1 << 20) >> 10);
        keep(0x17, &extended);
        keep(0x30, &extended);
        keep(0x34, &word(self.below.saturating_sub(16 << 20) >> 16));
        keep(0x5b, &(self.above >> 16).to_le_bytes()[..3]);
        // The drives of floppies; and there is an FPU, and a mouse.
        let drives = floppy.map_or([0; 2], |f| f.drives.map(|d| d.unwrap_or(f.fallback).in_clock()));
        keep(0x10, &[drives[0] << 4 | drives[1]]);
        keep(0x14, &[6 | [0, 1, 0x41][drives.iter().filter(|d| **d != 0).count()]]);
        keep(0x5f, &[u8::try_from(cpus - 1).unwrap_or(0)]);
        // First the disk, then the floppy and then the CD.
        keep(0x3d, &[0x12]);
        keep(0x38, &[0x30]);
        door.write(Space::PORTS, 0x70, &[0]);
    }
}
