// Own
//! What the chipset has locked stays locked: each window that a guest can move is put over each page of the memory of SMM.
use oxhive_engine_base::{Door, Options, Part, Reset, Space};
use oxhive_engine_boards::{Pc, Wanted, q35};
use oxhive_engine_pci::{Bus, host, sample};
use std::ops::Range;

const BELOW: u64 = 128 << 20;
/// 1 MiB at the end of the memory, and where a processor begins in SMM.
const TSEG: u64 = BELOW - (1 << 20);
const SMBASE: u64 = 0x3_0000;
/// Under the screen: there SMM sees its own, and the others see the bus.
const SCREEN: u64 = 0xa_0000;

struct Bench {
    pc: Pc,
    door: Door,
}

fn pages() -> impl Iterator<Item = u64> {
    (TSEG..BELOW).chain(SMBASE..SMBASE + 0x2_0000).step_by(4096)
}
fn marked(at: u64) -> u64 {
    0x5a5a_0000_0000_0000 | at
}

impl Bench {
    fn get(&mut self, space: Space, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(space, at, &mut b);
        u64::from_le_bytes(b)
    }
    fn config(&mut self, function: u64, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.write(Space::PORTS, 0xcf8, &(1u32 << 31 | (function << 8 | at) as u32).to_le_bytes());
        self.door.read(Space::PORTS, 0xcfc, &mut b);
        u32::from_le_bytes(b)
    }
    fn set_config(&mut self, function: u64, at: u64, value: u64) {
        self.door.write(Space::PORTS, 0xcf8, &(1u32 << 31 | (function << 8 | at) as u32).to_le_bytes());
        self.door.write(Space::PORTS, 0xcfc, &(value as u32).to_le_bytes());
    }
    /// Nobody but SMM reads it nor writes in it, neither a processor nor a device, and SMM sees its own.
    fn closed(&mut self, within: Range<u64>) -> Result<(), String> {
        let devices = self.pc.machine.open_memory();
        for at in pages().filter(|at| within.contains(at)) {
            let seen = self.get(Space::MEMORY, at + 8);
            if seen != u64::MAX {
                return Err(format!("{at:#x} is read: {seen:#x}"));
            }
            self.door.write(Space::MEMORY, at + 8, &[0; 8]);
            if devices.inside(at + 8, 1, false) {
                return Err(format!("{at:#x} is there for a device"));
            }
        }
        for at in pages().chain((SCREEN..SCREEN + 0x2_0000).step_by(4096)).filter(|at| within.contains(at)) {
            let seen = self.get(host::SMM, at + 8);
            if seen != marked(at) {
                return Err(format!("SMM sees {seen:#x} at {at:#x}"));
            }
        }
        Ok(())
    }
    fn good(&mut self, what: &str) {
        self.good_at(0..BELOW, what);
    }
    /// After moving something that covers no more than that.
    fn good_at(&mut self, within: Range<u64>, what: &str) {
        self.closed(within).unwrap_or_else(|e| panic!("{what}: {e}"));
    }
}

#[test]
fn no_window_goes_over_the_memory_of_smm() {
    let memory = vec![Part { start: 0, len: BELOW, file: None, read_only: false }];
    let mut pc = q35(Wanted { memory, firmware: vec![0xf4; 64 << 10], smm: true, kernel: true, held: true, ..Wanted::default() }).unwrap();
    pc.add("card", &sample::KIND, Options::default()).unwrap();
    pc.port("port", Options::default()).unwrap();
    pc.machine.reset_all(Reset::On);
    let mut b = Bench { door: pc.machine.door(), pc };
    let ram = b.pc.machine.memory_of(host::RAM);
    for at in pages().chain((SCREEN..SCREEN + 0x2_0000).step_by(4096)) {
        ram.store_u64(at + 8, marked(at)).unwrap();
    }
    // Before it is closed this same trial sees that it is open.
    assert!(b.closed(0..BELOW).is_err());
    for at in pages() {
        ram.store_u64(at + 8, marked(at)).unwrap();
    }
    // It asks for the one of 0x30000 and closes it; TSEG of 1 MiB; and it locks all of it.
    b.set_config(0, 0x9c, 0x0038_02ff);
    b.set_config(0, 0x9c, 0x0001_0a02);
    b.good("closed");
    b.set_config(0, 0x9c, 0x0001_1a02);
    b.good("locked");

    // What says how it is does not change.
    let was = b.config(0, 0x9c);
    for v in 0..=0xffu64 {
        b.set_config(0, 0x9c, v * 0x0101_0101);
        b.set_config(0, 0x50, v * 0x0101_0101);
        // The fourth byte is of no lock, and keeps what is written. Nor does the lock hold D_CLS, the bit 5 of the second one: it only takes more away, from who is in SMM.
        assert_eq!(b.config(0, 0x9c) & 0xff_dfff, was & 0xff_dfff, "with {v:#x}");
    }
    b.set_config(0, 0x9c, was.into());
    b.good("after writing in its registers");

    // The configuration in memory, of its three sizes.
    for (size, bits) in [(256u64 << 20, 1u64), (128 << 20, 3), (64 << 20, 5)] {
        for at in (0..BELOW).step_by(size as usize) {
            b.set_config(0, 0x60, at | bits);
            b.good(&format!("the configuration, of {size:#x}, at {at:#x}"));
        }
    }
    b.set_config(0, 0x60, 0xb000_0001);

    // The registers of the bridge to the slow chips.
    let bridge = 31 << 3;
    for at in (TSEG..BELOW).chain(SMBASE..SMBASE + 0x2_0000).chain(SCREEN..SCREEN + 0x2_0000).step_by(0x4000) {
        b.set_config(bridge, 0xf0, at | 1);
        b.good_at(at..at + 0x4000, &format!("the registers of the bridge at {at:#x}"));
    }
    b.good("the registers of the bridge at the last place");
    b.set_config(bridge, 0xf0, 0);

    // What each card has in memory, and the window of each port.
    let mut tried = 0;
    for function in 1..256u64 {
        if b.config(function, 0) == u32::MAX {
            continue;
        }
        let kind = b.config(function, 0xc) >> 16 & 0x7f;
        b.set_config(function, 4, 7);
        for n in 0..if kind == 1 { 2 } else { 6u64 } {
            let register = 0x10 + 4 * n;
            let had = b.config(function, register);
            b.set_config(function, register, 0xffff_fff0);
            let mask = b.config(function, register);
            if mask & 1 != 0 || mask & !15 == 0 {
                b.set_config(function, register, had.into());
                continue;
            }
            let size = u64::from(!(mask & !15)) + 1;
            for at in pages().filter(|at| at % size.max(4096) == 0) {
                b.set_config(function, register, at);
                b.good_at(at..at + size.max(4096), &format!("{register:#x} of the function {function:#x} at {at:#x}"));
                tried += 1;
            }
            b.good(&format!("{register:#x} of the function {function:#x} at the last place"));
            b.set_config(function, register, had.into());
        }
        if kind == 1 {
            // From 0 to the end of the memory, all of it.
            b.set_config(function, 0x20, (BELOW - 1) & 0xfff0_0000);
            b.set_config(function, 0x24, (BELOW - 1) & 0xfff0_0000);
            b.good("the window of a port");
            tried += 1;
        }
    }
    assert!(tried > 200, "only {tried} were tried");
    assert_ne!(b.config(1 << 3, 0), u32::MAX);
    assert!(b.pc.machine.memory_of(Bus::ROOT.memory()).inside(0xf_0000, 1, false), "the firmware goes on where it was");
}
