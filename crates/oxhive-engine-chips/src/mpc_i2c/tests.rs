// Own
use super::*;
use crate::i2c::ds1338::Ds1338;

fn setup() -> Bus {
    let mut bus = Bus::new();
    bus.chip(0x68, None, Ds1338::new()).unwrap();
    bus
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<MpcI2c>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<MpcI2c>(&setup(), &[include_str!("states/1.hex")]);
}

fn made() -> (std::sync::Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("i2c", Made::of::<MpcI2c>(setup()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}
fn get(door: &mut Door, at: u64) -> u8 {
    let mut b = [0];
    door.read(Space::MEMORY, at, &mut b);
    b[0]
}
fn put(door: &mut Door, at: u64, value: u8) {
    door.write(Space::MEMORY, at, &[value]);
}

/// As a guest does: it says the register, begins again, throws the first byte away, and stops before it takes the last one.
#[test]
fn it_reads_a_chip() {
    let (_machine, mut d) = made();
    assert_eq!(get(&mut d, 0xc), 0x81);
    put(&mut d, 8, 0x80);
    put(&mut d, 8, 0xf0);
    assert_eq!(get(&mut d, 0xc) & 0x20, 0x20);
    for byte in [0xd0, 8, 0x5a, 0xa5] {
        put(&mut d, 0x10, byte);
        assert_eq!(get(&mut d, 0xc), 0xa2);
        put(&mut d, 0xc, 0);
        assert_eq!(get(&mut d, 0xc), 0xa0);
    }
    put(&mut d, 8, 0xf4);
    [0xd0, 8].into_iter().for_each(|b| put(&mut d, 0x10, b));
    put(&mut d, 8, 0xf4);
    put(&mut d, 0x10, 0xd1);
    put(&mut d, 8, 0xe0);
    get(&mut d, 0x10);
    assert_eq!(get(&mut d, 0x10), 0x5a);
    put(&mut d, 8, 0xc0);
    assert_eq!((get(&mut d, 0x10), get(&mut d, 0x10), get(&mut d, 0xc) & 0x20), (0xa5, 0xa5, 0));
}

#[test]
fn nobody_answers_and_it_is_turned_off() {
    let (_machine, mut d) = made();
    put(&mut d, 0, 0xff);
    // Off, it does nothing.
    put(&mut d, 0x10, 0x20);
    assert_eq!(get(&mut d, 0xc), 0x81);
    put(&mut d, 8, 0xb0);
    put(&mut d, 0x10, 0x20);
    assert_eq!(get(&mut d, 0xc), 0xa3);
    put(&mut d, 8, 0);
    assert_eq!([0, 8, 0xc].map(|at| get(&mut d, at)), [0xfe, 0, 0x81]);
}
