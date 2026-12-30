// Own
use super::*;
use crate::testing::{Shared, filled};
use std::sync::{Arc, Mutex};

fn setup() -> Vec<Option<ata::Setup>> {
    vec![Some(ata::Setup::default()), Some(ata::Setup { cd: true, ..ata::Setup::default() })]
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<IsaIde>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<IsaIde>(&setup(), &[include_str!("states/1.hex")]);
}

struct Irq(Mutex<bool>);
impl Sink for Irq {
    fn line(&self, _: u16, high: bool) {
        *self.0.lock().unwrap() = high;
    }
}

/// What a disk and a CD do is tried with the other controllers: here, that this one is joined to them.
#[test]
fn a_disk_and_a_cd_by_program() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("ide", Made::of::<IsaIde>(setup()).unwrap()).unwrap();
    let irq = Arc::new(Irq(Mutex::new(false)));
    machine.join_sink(&slot, 0, irq.clone(), 0);
    machine.place(&slot, 0, Some((Space::PORTS, 0x1e8)));
    machine.place(&slot, 1, Some((Space::PORTS, 0x3ee)));
    let drives = Shared::join(&machine, &slot, [(0, filled(64)), (1, filled(16))]);
    machine.reset(&slot, Reset::On);
    let mut door = machine.door();
    let mut b = [0];
    door.read(Space::PORTS, 0x3ee, &mut b);
    assert_eq!(b, [0x50]);
    for (at, value) in [(2, 2), (3, 5), (4, 0), (5, 0), (6, 0xe0), (7, 0x20)] {
        door.write(Space::PORTS, 0x1e8 + at, &[value]);
    }
    assert!(*irq.0.lock().unwrap());
    let mut all = vec![0; 1024];
    all.chunks_mut(4).for_each(|w| door.read(Space::PORTS, 0x1e8, w));
    assert!(all == filled(7)[5 * 512..]);
    door.read(Space::PORTS, 0x1ef, &mut b);
    assert_eq!((b, *irq.0.lock().unwrap()), ([0x50], false));
    // The disc of the other one, by a packet.
    for (at, value) in [(6, 0xb0), (1, 0), (4, 0), (5, 8), (7, 0xa0)] {
        door.write(Space::PORTS, 0x1e8 + at, &[value]);
    }
    for w in [0x28u16, 0, 0, 0x100, 0x100, 0].map(u16::to_le_bytes) {
        door.write(Space::PORTS, 0x1e8, &w);
    }
    let mut all = vec![0; 2048];
    all.chunks_mut(2).for_each(|w| door.read(Space::PORTS, 0x1e8, w));
    assert!(all == filled(8)[2048..], "{:?}", drives.done());
}
