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
