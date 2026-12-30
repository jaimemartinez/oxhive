// Spec: docs/engine-specs/acpi-tables.md
// Public: ACPI 6.3, 5.2.16 and 5.2.27; Compute Express Link 3.1, 9.18.1
//! How far each memory is: what `SRAT` has in all the machines, `HMAT`, and `CEDT`, that says where the memory of CXL is.

use crate::machine::{Cxl, Distances, Initiator, Span, Who};

pub(crate) const ON: u32 = 1;
pub(crate) const PLUGS: u32 = 2;
pub(crate) const KEPT: u32 = 4;

/// Memory of a node, for `SRAT`.
pub(crate) fn memory(node: u32, at: u64, len: u64, flags: u32) -> Vec<u8> {
    [&[1, 40][..], &node.to_le_bytes(), &[0, 0], &at.to_le_bytes(), &len.to_le_bytes(), &[0; 4], &flags.to_le_bytes(), &[0; 8]].concat()
}
/// A processor of a node, for `SRAT`: with one byte up to 254, and from there on in the longer form.
pub(crate) fn processor(node: u32, number: u32) -> Vec<u8> {
    let of = node.to_le_bytes();
    match u8::try_from(number) {
        Ok(id) if id < 255 => [&[0, 16, of[0], id, 1, 0, 0, 0, 0, of[1], of[2], of[3]][..], &[0; 4]].concat(),
        _ => [&[2, 24, 0, 0][..], &of, &number.to_le_bytes(), &1u32.to_le_bytes(), &[0; 8]].concat(),
    }
}
pub(crate) fn plugs(node: u32, area: Span) -> Vec<u8> {
    memory(node, area.first, area.len(), ON | PLUGS)
}
/// Devices that use memory by themselves, for `SRAT`.
pub(crate) fn initiators(all: &[Initiator]) -> Vec<u8> {
    let each = all.iter().flat_map(|i| {
        let (kind, how, who) = match i.who {
            // The bus goes first.
            Who::Pci(id) => (5, 1, [&[0, 0][..], &id.to_be_bytes(), &[0; 12]].concat()),
            Who::Cxl(bridge) => (6, 0, [&b"ACPI0016"[..], &bridge.to_le_bytes(), &[0; 4]].concat()),
        };
        [&[kind, 32, 0, how][..], &i.node.to_le_bytes(), &who, &ON.to_le_bytes(), &[0; 4]].concat()
    });
    each.collect()
}

pub(crate) fn hmat(d: &Distances) -> Vec<u8> {
    let long = |n: usize| (n as u32).to_le_bytes();
    let mut b = vec![0; 4];
    for (node, from) in &d.memories {
        let known = u16::from(from.is_some());
        b.extend([&[0, 0, 0, 0, 40, 0, 0, 0][..], &known.to_le_bytes(), &[0; 2], &from.unwrap_or(0).to_le_bytes(), &node.to_le_bytes(), &[0; 20]].concat());
    }
    for s in &d.speeds {
        let len = 32 + 4 * (d.initiators.len() + d.targets.len()) + 2 * s.entries.len();
        b.extend([&[1, 0, 0, 0][..], &long(len), &[s.level, s.what, 0, 0], &long(d.initiators.len()), &long(d.targets.len()), &[0; 4], &s.base.to_le_bytes()].concat());
        b.extend(d.initiators.iter().chain(&d.targets).flat_map(|n| n.to_le_bytes()));
        b.extend(s.entries.iter().flat_map(|n| n.to_le_bytes()));
    }
    for c in &d.caches {
        let how = u32::from(c.levels & 15) | u32::from(c.level & 15) << 4 | u32::from(c.places & 15) << 8 | u32::from(c.writes & 15) << 12 | u32::from(c.line) << 16;
        b.extend([&[2, 0, 0, 0, 32, 0, 0, 0][..], &c.node.to_le_bytes(), &[0; 4], &c.size.to_le_bytes(), &how.to_le_bytes(), &[0; 4]].concat());
    }
    b
}

pub(crate) fn cedt(c: &Cxl) -> Vec<u8> {
    const REGISTERS: u64 = 0x1_0000;
    /// Memory of devices that the computer keeps coherent or not, volatile and persistent.
    const FOR_ALL: u16 = 0xf;
    let mut b = Vec::new();
    for (bridge, at) in &c.bridges {
        b.extend([&[0, 0, 32, 0][..], &bridge.to_le_bytes(), &1u32.to_le_bytes(), &[0; 4], &at.to_le_bytes(), &REGISTERS.to_le_bytes()].concat());
    }
    for w in &c.windows {
        // As the decoders say it: powers of 2, and from 8 on those by 3.
        let ways = match w.targets.len() {
            3 => 8,
            6 => 9,
            12 => 10,
            n => n.max(1).ilog2() as u8,
        };
        let step = w.step.max(256).ilog2() - 8;
        let len = 36 + 4 * w.targets.len() as u16;
        b.extend([&[1, 0][..], &len.to_le_bytes(), &[0; 4], &w.place.first.to_le_bytes(), &w.place.len().to_le_bytes(), &[ways, 0, 0, 0], &step.to_le_bytes(), &FOR_ALL.to_le_bytes(), &[0; 2]].concat());
        b.extend(w.targets.iter().flat_map(|t| t.to_le_bytes()));
    }
    b
}
