// From: hw/i386/pc.c
// From: hw/i386/x86-common.c
// From: hw/nvram/fw_cfg.c
// Spec: docs/engine-specs/pc-machines.md
// Spec: docs/engine-specs/hpet.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PC System Emulator
//
// Copyright (c) 2003-2004 Fabrice Bellard
// Copyright (c) 2008 Gleb Natapov
// Copyright (c) 2019, 2024 Red Hat, Inc.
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
//
//! What the firmware of a PC is told of its machine: by `fw_cfg`, and in the memory of the clock, where those of before looked.
use crate::fw_cfg::{Item, Setup, key};
use oxhive_engine_base::Space;

/// Where a PC has `fw_cfg`: its letters, and its DMA.
pub const PORTS: [(u16, u64); 2] = [(0, 0x510), (1, 0x514)];

/// What ACPI needs under 4 GiB, at its end: a first disk is put before it.
pub const FOR_TABLES: u64 = 0x2_8000;

const IRQ0_AT_2: u16 = 0x8002;
const HPET: u16 = 0x8004;

const MIB: u64 = 1 << 20;

#[derive(Clone, Debug, Default)]
pub struct Told {
    /// How much memory there is under 4 GiB and from there on.
    pub below: u64,
    pub above: u64,
    /// Places that the guest may not use: from where on, and how much.
    pub taken: Vec<(u64, u64)>,
    /// How many processors.
    pub cpus: u16,
    /// One more than the greatest of their identities. 0 if these go from 0 on without leaving any out.
    pub ids: u16,
    /// The low half of the capabilities of the HPET, if there is one, and where it is.
    pub hpet: Option<(u32, u64)>,
    /// There is a screen.
    pub screen: bool,
    pub uuid: [u8; 16],
    /// The memory of each node, and the node of each processor by its identity. Without nodes, empty.
    pub nodes: Vec<u64>,
    pub node_of: Vec<(u16, u32)>,
}

/// Puts among what it reads what every PC says.
pub fn tell(to: &mut Setup, t: &Told) {
    to.number(key::UUID, t.uuid);
    to.number(key::RAM_SIZE, (t.below + t.above).to_le_bytes());
    to.number(key::NOGRAPHIC, u16::from(!t.screen).to_le_bytes());
    to.number(key::NB_CPUS, t.cpus.to_le_bytes());
    let ids = t.ids.max(t.cpus);
    to.number(key::MAX_CPUS, ids.to_le_bytes());
    to.number(key::BOOT_MENU, [0; 2]);
    // How many nodes, the one of each identity and the memory of each one.
    let mut nodes = vec![0u64; 1 + usize::from(ids)];
    nodes[0] = t.nodes.len() as u64;
    for (id, node) in &t.node_of {
        if let Some(n) = nodes.get_mut(1 + usize::from(*id)) {
            *n = (*node).into();
        }
    }
    to.number(key::NUMA, nodes.iter().chain(&t.nodes).flat_map(|n| n.to_le_bytes()).collect::<Vec<u8>>());
    to.number(IRQ0_AT_2, 1u32.to_le_bytes());
    if let Some((can, at)) = t.hpet {
        to.number(HPET, [&[1][..], &can.to_le_bytes(), &at.to_le_bytes(), &[0; 3]].concat());
    }
    let mut map = Vec::new();
    let mut piece = |at: u64, len: u64, kind: u32| {
        if len > 0 {
            map.extend(at.to_le_bytes());
            map.extend(len.to_le_bytes());
            map.extend(kind.to_le_bytes());
        }
    };
    for (at, len) in &t.taken {
        piece(*at, *len, 2);
    }
    piece(0, t.below, 1);
    piece(1 << 32, t.above, 1);
    to.files.insert("etc/e820".into(), Item::bytes(map));
    // It never starts again by itself when it finds nothing.
    to.files.insert("etc/boot-fail-wait".into(), Item::bytes(u32::MAX.to_le_bytes()));
    to.files.entry("bootorder".into()).or_insert_with(|| Item::bytes(Vec::new()));
}

/// The bytes of the memory of the clock, and what each one has.
pub fn clock(t: &Told) -> Vec<(u8, u8)> {
    let short = |n: u64| n.min(0xffff) as u16;
    let base = short(t.below / 1024).min(640);
    // In KiB from 1 MiB on, and in 64 KiB from 16 MiB on.
    let next = short(t.below.saturating_sub(MIB) / 1024);
    let rest = short(t.below.saturating_sub(16 * MIB) >> 16);
    let above = t.above >> 16;
    let mut out = vec![(0x12, 0), (0x39, 0), (0x10, 0), (0x5d, (above >> 16) as u8)];
    for (at, n) in [(0x15, base), (0x17, next), (0x30, next), (0x34, rest), (0x5b, above as u16)] {
        let [low, high] = n.to_le_bytes();
        out.extend([(at, low), (at + 1, high)]);
    }
    // A coprocessor and a mouse; and one less than the processors, if they fit.
    out.extend([(0x14, 6), (0x5f, if t.cpus > 0xff { 0 } else { t.cpus.saturating_sub(1) as u8 })]);
    // The first disk, the CD and the network, in that order.
    out.extend([(0x3d, 0x32), (0x38, 0x40)]);
    out
}

/// Writes them by the ports of the clock.
pub fn write_clock(t: &Told, door: &mut oxhive_engine_base::Door) {
    for (at, byte) in clock(t) {
        door.write(Space::PORTS, 0x70, &[at]);
        door.write(Space::PORTS, 0x71, &[byte]);
    }
    door.write(Space::PORTS, 0x70, &[0]);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(i: &Item) -> Vec<u8> {
        let Item::Fixed(s) = i else { panic!() };
        let mut out = vec![0; s.len().unwrap() as usize];
        s.read(0, &mut out).unwrap();
        out
    }

    #[test]
    fn a_pc_of_5_gib() {
        let t = Told { below: 2 << 30, above: 3 << 30, taken: vec![(0xfeff_c000, 0x4000)], cpus: 4, hpet: Some((0x8086_a201, 0xfed0_0000)), ..Told::default() };
        let mut s = Setup::default();
        tell(&mut s, &t);
        assert_eq!(bytes(&s.items[&key::RAM_SIZE]), (5u64 << 30).to_le_bytes());
        assert_eq!((bytes(&s.items[&key::NB_CPUS]), bytes(&s.items[&key::NUMA]).len()), (vec![4, 0], 40));
        assert_eq!(bytes(&s.items[&HPET]), [1, 1, 0xa2, 0x86, 0x80, 0, 0, 0xd0, 0xfe, 0, 0, 0, 0, 0, 0, 0]);
        let map = bytes(&s.files["etc/e820"]);
        assert_eq!((map.len(), &map[40..52], map[56]), (60, &[0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0][..], 1));
        let c: std::collections::BTreeMap<u8, u8> = clock(&t).into_iter().collect();
        let two = |at: u8| u16::from_le_bytes([c[&at], c[&(at + 1)]]);
        assert_eq!((two(0x15), two(0x17), two(0x34), two(0x5b), c[&0x5d], c[&0x5f]), (640, 0xffff, 0x7f00, 0xc000, 0, 3));
    }
}
