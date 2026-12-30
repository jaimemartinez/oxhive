// Own
//! What the guest does most asks for no memory.
use oxhive_engine_base::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local!(static ASKED: Cell<u64> = const { Cell::new(0) });
// SAFETY: it only counts, and the one of the system does the rest.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let _ = ASKED.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static ALL: Counting = Counting;

#[test]
fn reads_and_writes_ask_for_no_memory() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
    let kind = oxhive_engine_chips::KINDS.iter().find(|k| k.name == "serial").unwrap();
    let slot = machine.add("com1", kind.make(&Options::default()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x3f8)));
    machine.reset(&slot, Reset::On);
    machine.clock.start();
    let mut door = machine.door();
    let mut round = || {
        for (at, value) in [(1, 2), (0, b'x'), (7, 1), (3, 3), (2, 1), (4, 0x1f), (0, b'y'), (4, 0xb)] {
            door.write(Space::PORTS, 0x3f8 + at, &[value]);
            for at in 0..8 {
                door.read(Space::PORTS, 0x3f8 + at, &mut [0]);
            }
        }
    };
    round();
    let before = ASKED.get();
    for _ in 0..1000 {
        round();
    }
    assert_eq!(ASKED.get() - before, 0);
}

/// What a system does at each of its ticks: it looks at the time, sets the next one, and ends the interrupt.
#[test]
fn a_tick_asks_for_no_memory() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: false, nobody_in_ports: 0xff, nobody: 0xff });
    let places: [(&str, u16, Space, u64); 9] = [
        ("apic", 0, Space::MEMORY, 0xfee0_0000),
        ("ioapic", 0, Space::MEMORY, 0xfec0_0000),
        ("hpet", 0, Space::MEMORY, 0xfed0_0000),
        ("isa-i8259", 0, Space::PORTS, 0x20),
        ("isa-pit", 0, Space::PORTS, 0x40),
        ("isa-pit", 1, Space::PORTS, 0x61),
        ("mc146818rtc", 0, Space::PORTS, 0x70),
        ("i8042", 0, Space::PORTS, 0x60),
        ("i8042", 1, Space::PORTS, 0x64),
    ];
    for (name, area, space, at) in places {
        let slot = machine.slot(name).unwrap_or_else(|| {
            let kind = oxhive_engine_chips::KINDS.iter().find(|k| k.name == name).unwrap();
            machine.add(name, kind.make(&Options::default()).unwrap()).unwrap()
        });
        machine.place(&slot, area, Some((space, at)));
    }
    machine.reset_all(Reset::On);
    machine.clock.start();
    let mut door = machine.door();
    let mut round = || {
        for (at, value) in [(0xfee0_00f0, 0x1ffu32), (0xfee0_0320, 0x30), (0xfee0_0380, 1_000_000), (0xfee0_00b0, 0), (0xfee0_0080, 0), (0xfec0_0000, 0x12), (0xfec0_0010, 0x1_0031), (0xfed0_0010, 1), (0xfed0_0108, 1 << 30)] {
            door.write(Space::MEMORY, at, &value.to_le_bytes());
            door.read(Space::MEMORY, at, &mut [0; 4]);
        }
        door.read(Space::MEMORY, 0xfee0_0390, &mut [0; 4]);
        door.read(Space::MEMORY, 0xfed0_00f0, &mut [0; 8]);
        for (at, value) in [(0x43, 0x30), (0x40, 0xff), (0x40, 0xff), (0x43, 0), (0x20, 0x20), (0x21, 0xff), (0x70, 0xc)] {
            door.write(Space::PORTS, at, &[value]);
        }
        for at in [0x40, 0x40, 0x61, 0x71, 0x64, 0x60, 0x21] {
            door.read(Space::PORTS, at, &mut [0]);
        }
    };
    round();
    let before = ASKED.get();
    for _ in 0..1000 {
        round();
    }
    assert_eq!(ASKED.get() - before, 0);
}
