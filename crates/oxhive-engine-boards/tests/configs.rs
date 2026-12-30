// Own
//! The configuration of the chips, bridges and ports, word by word as QEMU 10.0 has it: `packaging/engine/configs.py` asked it.
use oxhive_engine_base::{Door, Options, Part, Reset};
use oxhive_engine_boards::{Wanted, i440fx, q35};
use oxhive_engine_pci::{Bus, KINDS};

/// Where ours is different on purpose: the device, the place, and the bits.
const OURS: &[(&str, u64, u32)] = &[
    // The lock of the memory of SMM of the i440FX works.
    ("pc 0", 0x70, 0x00ff_0000),
];

#[test]
fn as_those_of_qemu() {
    let mut wrong = String::new();
    let mut lines = include_str!("configs.tsv").lines().filter(|l| !l.starts_with('#')).peekable();
    while let Some(case) = lines.next() {
        let cells: Vec<_> = case.split('\t').collect();
        let [_, board, bus, devfn, devices @ ..] = &cells[..] else { panic!("{case}") };
        let hex = |t: &str| u64::from_str_radix(t, 16).unwrap();
        let wanted = Wanted { memory: vec![Part { start: 0, len: 128 << 20, file: None, read_only: false }], smm: true, cpus: 1, ..Wanted::default() };
        let mut pc = if *board == "q35" { q35(wanted) } else { i440fx(wanted) }.unwrap();
        for (n, d) in devices.iter().enumerate() {
            let mut words = d.split(',');
            let name = words.next().unwrap();
            let kind = KINDS.iter().find(|k| k.name == name).unwrap_or_else(|| panic!("there is no {name}"));
            let mut options: Vec<_> = words.map(|w| w.split_once('=').unwrap()).map(|(k, v)| (k.to_string(), v.to_string())).collect();
            if !d.contains("addr=") {
                options.push(("addr".into(), if n == 0 { "4" } else { "0" }.into()));
            }
            if n > 0 {
                options.push(("bus".into(), format!("d{}", n - 1)));
            }
            pc.add(&format!("d{n}"), kind, Options(options)).unwrap();
        }
        pc.machine.reset_all(Reset::On);
        let mut door = pc.machine.door();
        let (space, place) = (Bus::new(hex(bus) as u16).unwrap().config(), hex(devfn) << 12);
        let get = |door: &mut Door, at: u64| {
            let mut bytes = [0; 4];
            door.read(space, place | at, &mut bytes);
            u32::from_le_bytes(bytes)
        };
        if *board == "q35" {
            // They were asked by that window, so it was open.
            door.write(Bus::ROOT.config(), 0x60, &0xb000_0001u32.to_le_bytes());
        }
        let mut theirs = Vec::new();
        while let Some(l) = lines.next_if(|l| !l.starts_with('=')) {
            let all: Vec<_> = l.split('\t').map(hex).collect();
            theirs.push((all[0], [all[1] as u32, all[2] as u32, all[3] as u32]));
        }
        let end = if theirs.last().is_some_and(|l| l.0 >= 256) { 4096 } else { 256 };
        for at in (0..end).step_by(4) {
            let first = get(&mut door, at);
            door.write(space, place | at, &[0xff; 4]);
            let ones = get(&mut door, at);
            door.write(space, place | at, &[0; 4]);
            let ours = [first, ones, get(&mut door, at)];
            door.write(space, place | at, &first.to_le_bytes());
            let theirs = theirs.iter().find(|l| l.0 == at).map_or([0; 3], |l| l.1);
            // Bytes of nobody. QEMU keeps what is written there, and `configs.py` leaves out those from 0x100 on.
            let kept = [0, u32::MAX, 0];
            if at >= 0x40 && theirs == kept && ours == [0; 3] || at >= 256 && theirs == [0; 3] && ours == kept {
                continue;
            }
            let but = OURS.iter().filter(|(d, a, _)| *a == at && devices.last().map_or(format!("{board} {devfn}"), |l| l.to_string()).starts_with(d)).fold(0, |all, o| all | o.2);
            if (0..3).any(|n| (ours[n] ^ theirs[n]) & !but != 0) {
                wrong += &format!("{board} {devfn} {}: {at:#x}: ours {ours:08x?}, theirs {theirs:08x?}\n", devices.join(" "));
            }
        }
    }
    assert!(wrong.is_empty(), "\n{wrong}");
}
