// Own
use super::*;
use std::sync::{Arc, Mutex};

const MACHINE: SwiSetup = SwiSetup { first: 0, harts: 3, supervisor: false };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Swi>(&MACHINE);
    trial::laws::<Swi>(&SwiSetup { supervisor: true, ..MACHINE });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Swi>(&SwiSetup { harts: 1, ..MACHINE }, &[include_str!("states/1.hex")]);
}

type Moves = Arc<Mutex<Vec<(u16, bool)>>>;
fn chip(setup: SwiSetup) -> (Arc<Machine>, Door, Moves) {
    struct Hears(Moves);
    impl Sink for Hears {
        fn line(&self, line: u16, high: bool) {
            self.0.lock().unwrap().push((line, high));
        }
    }
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("swi", Made::of::<Swi>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x200_0000)));
    machine.reset_all(Reset::On);
    let moves = Moves::default();
    machine.watch_out(&slot, 0, setup.harts, Arc::new(Hears(moves.clone())));
    let door = machine.door();
    (machine, door, moves)
}
fn get(door: &mut Door, n: u64) -> u32 {
    let mut b = [0; 4];
    door.read(Space::MEMORY, 0x200_0000 + 4 * n, &mut b);
    u32::from_le_bytes(b)
}
fn set(door: &mut Door, n: u64, value: u32) {
    door.write(Space::MEMORY, 0x200_0000 + 4 * n, &value.to_le_bytes());
}

#[test]
fn that_of_machine_is_a_level() {
    let (_machine, mut d, moves) = chip(MACHINE);
    set(&mut d, 1, 0xffff_ffff);
    set(&mut d, 1, 1);
    assert_eq!((get(&mut d, 0), get(&mut d, 1)), (0, 1));
    set(&mut d, 1, 2);
    // One that is not there.
    set(&mut d, 3, 1);
    set(&mut d, 4095, 1);
    assert_eq!((get(&mut d, 1), get(&mut d, 3), get(&mut d, 4095)), (0, 0, 0));
    assert_eq!(*moves.lock().unwrap(), [(1, true), (1, false)]);
}

#[test]
fn that_of_supervisor_is_a_pulse() {
    let (_machine, mut d, moves) = chip(SwiSetup { supervisor: true, ..MACHINE });
    set(&mut d, 2, 1);
    set(&mut d, 2, 0);
    assert_eq!(get(&mut d, 2), 0);
    set(&mut d, 2, 1);
    assert_eq!(*moves.lock().unwrap(), [(2, true), (2, false), (2, true), (2, false)]);
}

#[test]
fn how_many_it_takes() {
    let of = |n: &str| Swi::setup(&Options(vec![("num-harts".into(), n.into())]));
    assert!(of("4095").is_ok() && of("4096").is_err() && of("0").is_err() && of("65536").is_err());
    assert!(Swi::new(SwiSetup { harts: 4096, ..MACHINE }).is_err() && Swi::new(SwiSetup { harts: 0, ..MACHINE }).is_err());
}
