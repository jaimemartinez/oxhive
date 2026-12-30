// Own
//! What is seen from 0xC0000 to 1 MiB in each way of its registers, as QEMU 10.0 shows it: `packaging/engine/pams.py` asked it.
use oxhive_engine_base::{Door, Part, Reset, Space};
use oxhive_engine_boards::{Wanted, i440fx, q35};

fn see(door: &mut Door, at: u64) -> u32 {
    let mut bytes = [0; 4];
    door.read(Space::MEMORY, at, &mut bytes);
    u32::from_le_bytes(bytes)
}

#[test]
fn as_those_of_qemu() {
    let mut wrong = String::new();
    for (board, first) in [("pc", 0x59u64), ("q35", 0x90)] {
        let firmware = (0..0x8000u32).flat_map(|n| (n * 4).to_le_bytes()).collect();
        let wanted = Wanted { memory: vec![Part { start: 0, len: 16 << 20, file: None, read_only: false }], firmware, smm: true, cpus: 1, ..Wanted::default() };
        let pc = if board == "q35" { q35(wanted) } else { i440fx(wanted) }.unwrap();
        pc.machine.reset_all(Reset::On);
        let mut door = pc.machine.door();
        for l in include_str!("pams.tsv").lines().filter(|l| l.split('\t').next() == Some(board)) {
            let all: Vec<_> = l.split('\t').skip(1).map(|t| u64::from_str_radix(t, 16).unwrap()).collect();
            let [start, how, theirs @ ..] = &all[..] else { panic!("{l}") };
            let n = if *start == 0xf0000 { 0 } else { (start - 0xbc000) / 0x4000 };
            let way = |door: &mut Door, how: u64| door.write(oxhive_engine_pci::Bus::ROOT.config(), first + n.div_ceil(2), &[(how << if n % 2 == 0 { 4 } else { 0 }) as u8]);
            let at = start + 0x100;
            way(&mut door, 3);
            door.write(Space::MEMORY, at, &0x1111_1111u32.to_le_bytes());
            way(&mut door, *how);
            let before = see(&mut door, at);
            door.write(Space::MEMORY, at, &0xa5a5_a5a5u32.to_le_bytes());
            let after = see(&mut door, at);
            way(&mut door, 3);
            let ours = [before, after, see(&mut door, at)].map(u64::from);
            // What is only read is written all the same by the tests of QEMU, but not by its guests: ours does as for a guest.
            let theirs = if *how == 1 { &[theirs[0]; 3][..] } else { theirs };
            if ours != theirs {
                wrong += &format!("{board} {start:#x} in the way {how}: ours {ours:x?}, theirs {theirs:x?}\n");
            }
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}

/// Without a firmware nobody is in the bus from 0xE0000 on: what is seen there is not the memory that the registers hide.
#[test]
fn what_is_hidden_is_not_seen_where_nobody_is() {
    for (board, first) in [("pc", 0x59u64), ("q35", 0x90)] {
        let wanted = Wanted { memory: vec![Part { start: 0, len: 16 << 20, file: None, read_only: false }], ..Wanted::default() };
        let pc = if board == "q35" { q35(wanted) } else { i440fx(wanted) }.unwrap();
        pc.machine.reset_all(Reset::On);
        let mut door = pc.machine.door();
        for n in 0..13u64 {
            let (at, len) = if n == 0 { (0xf0000, 0x10000) } else { (0xbc000 + n * 0x4000, 0x4000) };
            for value in [0x42, 0x82] {
                for (way, there) in [(3u8, true), (0, false)] {
                    door.write(oxhive_engine_pci::Bus::ROOT.config(), first + n.div_ceil(2), &[way << if n % 2 == 0 { 4 } else { 0 }]);
                    if there {
                        door.write(Space::MEMORY, at, &vec![value; len]);
                    }
                    let mut all = vec![0; len];
                    door.read(Space::MEMORY, at, &mut all);
                    assert_eq!(all.contains(&value), there, "{board}: {at:#x} in the way {way}");
                }
            }
        }
    }
}
