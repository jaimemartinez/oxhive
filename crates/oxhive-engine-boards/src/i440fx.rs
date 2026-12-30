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
//! The `pc` machine: 82441FX, PIIX3 and the power function of PIIX4.
use crate::pc::{self, Pc, Wanted};
use crate::versions::Version;
use oxhive_engine_base::{Made, Refused};
use oxhive_engine_drives::piix::{self, PiixIde};
use oxhive_engine_pci::{Bus, Function, Pci, Seat, i440fx as north, piix3, piix4pm};

/// 3.5 GiB if all of it fits there; if not, 3 GiB, so that the pages of 1 GiB are whole.
fn below(size: u64, most: Option<u64>) -> u64 {
    let fits = most.unwrap_or(0xe000_0000).min(0xe000_0000);
    if size >= fits { fits.min(0xc000_0000) } else { fits }
}

pub fn i440fx(mut wanted: Wanted) -> Result<Pc, Refused> {
    let begun = pc::begin(&mut wanted, below)?;
    let first = Seat::new(Bus::ROOT, 0, 0);
    let second = Seat { multifunction: true, ..Seat::new(Bus::ROOT, 1, 0) };
    let bridge = north::Setup { memory: begun.1 + begun.2 };
    let decodes = (0..2).filter(|n| *n < wanted.serials).map(|n| 1 << n).sum();
    let power = piix4pm::Setup { smbus: 0xb100, smm: wanted.smm, decodes, ..piix4pm::Piix4Pm::setup(&wanted.says(Version::LAST_PC, &["PIIX4_PM"]))? };
    let mut pc = Pc::new(begun, &wanted, (first, Made::of::<Pci<north::I440fx>>((first, bridge))?), (second, Made::of::<Pci<piix3::Piix3>>((second, ()))?))?;
    let disks = Seat::new(Bus::ROOT, 1, 1);
    let drives = piix::Setup { drives: wanted.drives(piix::PLACES)? };
    let slot = pc.put("ide", disks, Made::of::<Pci<PiixIde<false>>>((disks, drives))?)?;
    let (from, isa) = (pc::line(&slot.shape().lines_out, "isa-irq")?, pc::line(&pc.south.shape().lines_in, "isa")?);
    for (cable, irq) in [(0, 14), (1, 15)] {
        pc.machine.join(&slot, from + cable, &pc.south, isa + irq);
    }
    pc.disks = vec![slot];
    let third = Seat::new(Bus::ROOT, 1, 3);
    let slot = pc.put("power", third, Made::of::<Pci<piix4pm::Piix4Pm>>((third, power))?)?;
    pc.power(slot)?;
    pc.chips(&wanted, Some(4))?;
    pc.made(&wanted, 0xae00)?;
    Ok(pc)
}
