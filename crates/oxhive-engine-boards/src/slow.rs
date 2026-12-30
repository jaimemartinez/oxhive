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
//! The lines 0 to 15 go to the 8259 and to the I/O APIC, and the others only to the second. Line 0 enters the I/O APIC by its pin 2.
use crate::pc::{Pc, Wanted, line};
use oxhive_engine_base::{Device, Machine, Made, Refused, Slot, Space};
use oxhive_engine_chips::{dma, hpet, ioapic, keyboard, lapic, pic, pit, port92, rtc};
use std::sync::Arc;

/// What a processor of the engine does with its local APIC, by its number: the module `lapic` says how. That of the last one is where it takes the vector of the 8259.
pub const APIC: [Space; 3] = [Space(12), Space(13), Space(14)];
pub const TAKE: Space = Space(15);

const HPET: u64 = 0xfed0_0000;
const IOAPIC: u64 = 0xfec0_0000;

impl Pc {
    fn slow<D: Device>(&self, name: &str, setup: D::Setup, ports: &[(u16, u64)], interrupts: &[(u16, u16)]) -> Result<Arc<Slot>, Refused> {
        self.chip_made(name, Made::of::<D>(setup)?, ports, interrupts)
    }

    /// `hpet_lines`: those that its timers may take.
    pub(crate) fn chips(&mut self, wanted: &Wanted, hpet_lines: u32) -> Result<(), Refused> {
        let cpus = wanted.cpus.max(1);
        let keyboard = keyboard::Setup::default();
        self.slow::<keyboard::Keyboard>("i8042", keyboard, &[(0, 0x60), (1, 0x64)], &[(0, 1), (1, 12)])?;
        self.slow::<port92::Port92>("port92", (), &[(0, 0x92)], &[])?;
        for (name, wide, chan, cont, page) in [("dma0", false, 0, 8, 0x81), ("dma1", true, 0xc0, 0xd0, 0x89)] {
            self.slow::<dma::Dma>(name, dma::Setup { wide }, &[(0, chan), (1, cont), (2, page), (3, page + 6)], &[])?;
        }
        let clock = wanted.clock.clone().unwrap_or(rtc::Setup { base_year: 2000, ..rtc::Setup::default() });
        let clock = self.slow::<rtc::Rtc>("rtc", clock, &[(0, 0x70)], &[])?;
        self.remember(cpus);

        // The clock and the 8254 go through the HPET, that can take their place.
        let hpet = self.machine.add("hpet", Made::of::<hpet::Hpet>(hpet::Setup { lines: hpet_lines, ..hpet::Setup::default() })?)?;
        self.machine.place(&hpet, 0, Some((Space::MEMORY, HPET)));
        self.machine.rank(&hpet, 0, 1);
        let isa = line(&self.south.shape().lines_in, "isa")?;
        for n in 0..16 {
            self.machine.join(&hpet, n, &self.south, isa + n);
        }
        self.feeds.extend((16..24).map(|n| (hpet.clone(), n, n)));
        self.machine.join(&clock, 0, &hpet, 1);
        self.hpet = Some(hpet.clone());

        if !wanted.kernel {
            self.controllers(wanted, &hpet)?;
        }
        Ok(())
    }

    /// Those of the engine, when the kernel does not have them.
    fn controllers(&mut self, wanted: &Wanted, hpet: &Arc<Slot>) -> Result<(), Refused> {
        let cpus = wanted.cpus.max(1);
        let m: &Arc<Machine> = &self.machine;
        let pit = self.slow::<pit::Pit>("pit", pit::Setup { listeners: 2 }, &[(0, 0x40), (1, 0x61)], &[])?;
        let pic = self.slow::<pic::Pic>("pic", (), &[(0, 0x20), (1, 0xa0), (2, 0x4d0)], &[])?;
        m.place(&pic, 3, Some((TAKE, 0)));
        // The machines of before have an older one.
        let version = if wanted.says(self.version, &["ioapic"]).fitting::<u8>("version")? == Some(0x11) { 0x11 } else { 0x20 };
        let ioapic = m.add("ioapic", Made::of::<ioapic::IoApic>(ioapic::Setup { version })?)?;
        m.place(&ioapic, 0, Some((Space::MEMORY, IOAPIC)));
        m.rank(&ioapic, 0, 1);
        let apic = m.add("apic", Made::of::<lapic::Apics>(lapic::Setup { ids: (0..cpus).collect(), external: (TAKE, 0), ..lapic::Setup::default() })?)?;
        for (area, space) in APIC.into_iter().enumerate() {
            m.place(&apic, area as u16, Some((space, 0)));
        }

        for (from, out, gsi) in self.lines() {
            if gsi < 16 {
                m.join(&from, out, &pic, gsi);
            }
            m.join(&from, out, &ioapic, if gsi == 0 { 2 } else { gsi });
        }
        m.join(&pit, 0, hpet, 0);
        m.join(hpet, line(&hpet.shape().lines_out, "replaces")?, &pit, line(&pit.shape().lines_in, "replaced")?);
        // Each one says when nobody would hear the 8254, that sleeps then.
        let deaf = line(&pit.shape().lines_in, "deaf")?;
        m.join(&pic, line(&pic.shape().lines_out, "deaf")?, &pit, deaf);
        m.join(&ioapic, line(&ioapic.shape().lines_out, "deaf")? + 2, &pit, deaf + 1);

        m.join(&pic, line(&pic.shape().lines_out, "unnamed-gpio-out")?, &apic, lapic::EXTERNAL);
        m.join(&apic, line(&apic.shape().lines_out, "ends")?, &ioapic, ioapic::ENDS);
        m.signals_to(&apic, lapic::MESSAGES);
        self.apic = Some(apic);
        Ok(())
    }

    /// What an old firmware looks for in the memory of the clock: how much memory there is, the processors and from what to start.
    fn remember(&self, cpus: u32) {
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
        // There is an FPU and a mouse.
        keep(0x14, &[6]);
        keep(0x5f, &[u8::try_from(cpus - 1).unwrap_or(0)]);
        // First the disk, then the floppy and then the CD.
        keep(0x3d, &[0x12]);
        keep(0x38, &[0x30]);
        door.write(Space::PORTS, 0x70, &[0]);
    }
}
