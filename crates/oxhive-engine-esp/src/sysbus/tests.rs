// Own
use super::*;
use crate::disks::{Disks, Pin, filled};
use std::sync::Arc;

fn setup() -> Setup {
    Setup { shift: 2, order: Order::Big, units: crate::am53c974::knows::setup() }
}
#[test]
fn it_keeps_the_laws() {
    trial::laws::<Esp>(&setup());
    trial::laws::<Esp>(&Setup { shift: 0, order: Order::Little, units: Vec::new() });
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Esp>(&setup(), &[include_str!("states/1.hex")]);
}

/// The processor brings the bytes, two each time, while the chip asks for them.
#[test]
fn by_the_second_area() {
    const AT: u64 = 0x10000;
    const BYTES: u64 = 0x20000;
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("s", Made::of::<Esp>(setup()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    machine.place(&slot, 1, Some((Space::MEMORY, BYTES)));
    let (irq, drq) = (Arc::new(Pin::default()), Arc::new(Pin::default()));
    machine.join_sink(&slot, IRQ, irq.clone(), 0);
    machine.join_sink(&slot, DRQ, drq.clone(), 0);
    let disks = Disks::default();
    disks.0.lock().unwrap().all = vec![(0, filled(8))];
    disks.join(&machine, &slot);
    machine.reset(&slot, Reset::On);
    machine.set_line(&slot, ENABLE, true);
    let mut door = machine.door();
    let set = |door: &mut Door, at: u64, value: u8| door.write(Space::MEMORY, AT + at * 4, &[value]);
    let get = |door: &mut Door, at: u64| {
        let mut b = [0];
        door.read(Space::MEMORY, AT + at * 4, &mut b);
        b[0]
    };
    // The first command only says that there was a reset.
    for b in [0x80, 0, 0, 0, 0, 0, 0] {
        set(&mut door, 2, b);
    }
    set(&mut door, 3, 0x42);
    assert_eq!((get(&mut door, 4) & 7, get(&mut door, 5)), (3, 0x18));
    set(&mut door, 3, 0x11);
    assert_eq!((get(&mut door, 5), get(&mut door, 2), get(&mut door, 2)), (8, 2, 0));
    set(&mut door, 3, 0x12);
    assert_eq!(get(&mut door, 5), 0x20);
    for write in [true, false] {
        set(&mut door, 2, 0x80);
        for b in [if write { 0x2a } else { 0x28 }, 0, 0, 0, 0, 3, 0, 0, 1, 0] {
            set(&mut door, 2, b);
        }
        set(&mut door, 3, 0x42);
        assert!(irq.high());
        assert_eq!((get(&mut door, 4) & 7, get(&mut door, 5)), (if write { 0 } else { 1 }, 0x18));
        set(&mut door, 0, 0);
        set(&mut door, 1, 2);
        set(&mut door, 3, 0x90);
        for n in 0..256u16 {
            assert!(drq.high(), "{write} {n}");
            if write {
                door.write(Space::MEMORY, BYTES, &(n * 3).to_be_bytes());
            } else {
                let mut b = [0; 2];
                door.read(Space::MEMORY, BYTES, &mut b);
                assert_eq!(u16::from_be_bytes(b), n * 3);
            }
        }
        assert!(irq.high() && !drq.high());
        assert_eq!((get(&mut door, 4) & 7, get(&mut door, 5)), (3, 0x10));
        set(&mut door, 3, 0x11);
        assert_eq!((get(&mut door, 5), get(&mut door, 2), get(&mut door, 2)), (8, 0, 0));
        set(&mut door, 3, 0x12);
        assert_eq!(get(&mut door, 5), 0x20);
    }
}
