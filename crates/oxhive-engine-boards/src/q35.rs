// From: hw/i386/pc_q35.c
// Spec: docs/engine-specs/pc-machines.md
//
// Release 10.0.16 of QEMU.
//
// Q35 chipset based pc system emulator
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2009, 2010
//               Isaku Yamahata
//               VA Linux Systems Japan K.K.
// Copyright (C) 2012 Jason Baron
//
// This is based on pc.c, but heavily modified.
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
//! The `q35` machine: 82P35 and ICH9, with PCI Express.
use crate::pc::{self, Pc, Wanted};
use crate::versions::Version;
use oxhive_engine_base::{Made, Refused};
use oxhive_engine_drives::ahci::{self, Ahci};
use oxhive_engine_pci::{Bus, Function, Link, Pci, Seat, lpc, mch, smb};

/// Under 4 GiB there is room for the configuration, of 256 MiB, and for the devices.
fn below(size: u64, most: Option<u64>) -> u64 {
    let fits = if size >= 0xb000_0000 { 0x8000_0000 } else { 0xb000_0000 };
    most.map_or(fits, |m| m.min(fits))
}

pub fn q35(mut wanted: Wanted) -> Result<Pc, Refused> {
    let begun = pc::begin(&mut wanted, below)?;
    let north = Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 0, 0) };
    let south = Seat { devfn: 0x1f << 3, multifunction: true, ..north };
    let says = |kind| wanted.says(Version::LAST_Q35, &[kind]);
    let bridge = mch::Setup { below: begun.1, smm: wanted.smm, ..mch::Mch::setup(&says("mch"))? };
    let decodes = (0..2).filter(|n| *n < wanted.serials).map(|n| 1 << n).sum();
    let slow = lpc::Setup { smm: wanted.smm, decodes, ..lpc::Lpc::setup(&says("ICH9-LPC"))? };
    let mut pc = Pc::new(begun, &wanted, (north, Made::of::<Pci<mch::Mch>>((north, bridge))?), (south, Made::of::<Pci<lpc::Lpc>>((south, slow))?))?;
    let disks = Seat { devfn: south.devfn | 2, ..south };
    let drives = ahci::Setup { drives: wanted.drives(ahci::PORTS)? };
    pc.disks = vec![pc.put("ahci", disks, Made::of::<Pci<Ahci>>((disks, drives))?)?];
    let bus = Seat { devfn: south.devfn | 3, ..south };
    pc.put("smbus", bus, Made::of::<Pci<smb::Smb>>((bus, ()))?)?;
    pc.chips(&wanted, Some(0xff_0104))?;
    pc.made(&wanted, 0xcc0)?;
    Ok(pc)
}
