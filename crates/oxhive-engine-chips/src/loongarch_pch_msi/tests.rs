// Own
use super::*;
use std::sync::{Arc, Mutex};

const ALL: MsiSetup = MsiSetup { first: 32, count: 224 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Msi>(&ALL);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Msi>(&ALL, &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Heard(Mutex<Vec<u64>>);
impl Sink for Heard {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, _: u64, data: u64) -> bool {
        self.0.lock().unwrap().push(data);
        true
    }
}

#[test]
fn only_those_that_it_has() {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("msi", Made::of::<Msi>(MsiSetup { first: 32, count: 100 }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x2ff0_0000)));
    let heard = Arc::new(Heard::default());
    machine.join_sink(&slot, 0, heard.clone(), 0);
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    for data in [31u32, 32, 131, 132, 0xffff_ff28, 0] {
        door.write(Space::MEMORY, 0x2ff0_0000, &data.to_le_bytes());
    }
    machine.message(&slot, 0, 0, 33);
    let mut b = [1; 4];
    door.read(Space::MEMORY, 0x2ff0_0000, &mut b);
    assert_eq!((b, &*heard.0.lock().unwrap()), ([0; 4], &vec![32, 131, 0x28, 33]));
}

#[test]
fn what_does_not_fit_is_refused() {
    let good = |first, count| Msi::new(MsiSetup { first, count }).is_ok();
    assert!(good(32, 224) && good(1, 255) && good(0, 1) && good(255, 1));
    assert!(!good(33, 224) && !good(0, 0) && !good(0, 256) && !good(256, 1) && !good(u16::MAX, 255));
}
