// Spec: docs/engine-specs/acpi-tables.md
// Public: Intel VT-d 3.3, chapter 8; AMD 48882, chapter 5; ACPI 6.4, 5.2.29
//! Who is behind an IOMMU: `DMAR` for that of Intel, `IVRS` for that of AMD and `VIOT` for that of virtio.

use crate::machine::{Behind, Iommu, Seen};
use crate::tables::Writer;

pub(crate) fn table(w: &mut Writer, iommu: &Iommu) {
    match iommu {
        Iommu::Intel { bits, remaps, ports, seen } => w.plain(b"DMAR", 1, &dmar(*bits, *remaps, *ports, seen)),
        Iommu::Amd { device, remaps, wide, seen } => w.plain(b"IVRS", 1, &ivrs(*device, *remaps, *wide, seen)),
        Iommu::Virtio { device, buses } => w.plain(b"VIOT", 0, &viot(*device, buses)),
    }
}

fn dmar(bits: u8, remaps: bool, ports: bool, seen: &[Seen]) -> Vec<u8> {
    const AT: u64 = 0xfed9_0000;
    const DEVICE: u8 = 1;
    const BRIDGE: u8 = 2;
    const IOAPIC: u8 = 3;
    let one = |kind: u8, bus: u8, devfn: u8| [kind, 8, 0, 0, 0, bus, devfn >> 3, devfn & 7];
    // The I/O APIC has a place of PCI that nobody else has.
    let mut scopes = one(IOAPIC, 0xff, 0).to_vec();
    for s in seen {
        let kind = if matches!(s.behind, Behind::Nothing) { DEVICE } else { BRIDGE };
        scopes.extend(one(kind, (s.id >> 8) as u8, s.id as u8));
    }
    let mut b = vec![bits.wrapping_sub(1), u8::from(remaps)];
    b.extend([0; 10]);
    b.extend([&[0, 0][..], &(16 + scopes.len() as u16).to_le_bytes(), &[0; 4], &AT.to_le_bytes(), &scopes].concat());
    if ports {
        // All the ports let devices keep translations.
        b.extend([2, 0, 8, 0, 1, 0, 0, 0]);
    }
    b
}

fn ivrs(device: u16, remaps: bool, wide: bool, seen: &[Seen]) -> Vec<u8> {
    const AT: u64 = 0xfed8_0000;
    const CAPABILITY: u16 = 0x40;
    const EVERYTHING: u8 = 1;
    let mut entries = Vec::new();
    reached(&mut entries, seen);
    if entries.is_empty() {
        entries.extend([EVERYTHING, 0, 0, 0]);
    }
    if remaps {
        // The I/O APIC 0 asks as 00:14.0.
        entries.extend([0x48, 0, 0, 0, 0, 0xa0, 0, 1]);
    }
    let block = |kind: u8, flags: u8, own: &[u8]| {
        let len = 20 + own.len() as u16 + entries.len() as u16;
        [&[kind, flags][..], &len.to_le_bytes(), &device.to_le_bytes(), &CAPABILITY.to_le_bytes(), &AT.to_le_bytes(), &[0; 4], own, &entries].concat()
    };
    // Identifiers of 32 bits, and how many levels each table can have.
    let short = 0x44 | u32::from(wide);
    let long = 0x29d3 | u64::from(wide) << 2;
    let mut b = [&0x2801u32.to_le_bytes()[..], &[0; 8]].concat();
    b.extend(block(0x10, 0xd1, &short.to_le_bytes()));
    b.extend(block(0x11, 0x11, &[&[0; 4][..], &long.to_le_bytes(), &[0; 8]].concat()));
    b
}
/// Each device, and what is behind each bridge.
fn reached(out: &mut Vec<u8>, seen: &[Seen]) {
    const ONE: u8 = 2;
    const FIRST: u8 = 3;
    const LAST: u8 = 4;
    const FIRST_AS: u8 = 0x43;
    let entry = |kind: u8, id: u16| [kind, id as u8, (id >> 8) as u8, 0];
    for s in seen {
        out.extend(entry(ONE, s.id));
        match &s.behind {
            Behind::Nothing => {}
            // Nobody but those of its bus.
            Behind::Port { first, last, .. } if first == last => {
                out.extend(entry(FIRST, u16::from(*first) << 8));
                out.extend(entry(LAST, u16::from(*last) << 8 | 0xff));
            }
            Behind::Port { inside, .. } => reached(out, inside),
            Behind::Old { first, last } => {
                let id = u16::from(*first) << 8;
                out.extend(entry(FIRST_AS, id));
                out.extend([0, id as u8, (id >> 8) as u8, 0]);
                out.extend(entry(LAST, u16::from(*last) << 8 | 0xff));
            }
        }
    }
}

pub(crate) fn viot(device: u16, buses: &[(u8, u8)]) -> Vec<u8> {
    const NODE: u16 = 48;
    let mut buses = buses.to_vec();
    buses.sort_unstable();
    let mut b = [&(1 + buses.len() as u16).to_le_bytes()[..], &NODE.to_le_bytes(), &[0; 8]].concat();
    b.extend([&[3, 0, 16, 0, 0, 0][..], &device.to_le_bytes(), &[0; 8]].concat());
    for (first, last) in buses {
        let (first, last) = (u16::from(first) << 8, u16::from(last) << 8 | 0xff);
        b.extend([&[1, 0, 24, 0][..], &u32::from(first).to_le_bytes(), &[0; 4], &first.to_le_bytes(), &last.to_le_bytes(), &NODE.to_le_bytes(), &[0; 6]].concat());
    }
    b
}
