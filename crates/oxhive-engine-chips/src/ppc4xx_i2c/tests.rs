// Own
use super::*;
use crate::i2c::m41t80::M41t80;
use crate::i2c::ds1338::Ds1338;

fn setup() -> Bus {
    let mut bus = Bus::new();
    bus.chip(0x68, None, Ds1338::new()).unwrap();
    bus.chip(0x69, None, M41t80::new()).unwrap();
    bus
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc4xxI2c>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc4xxI2c>(&setup(), &[include_str!("states/1.hex")]);
}

fn made() -> (std::sync::Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("i2c", Made::of::<Ppc4xxI2c>(setup()).unwrap()).unwrap();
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

#[test]
fn it_writes_a_chip_and_reads_it() {
    let (_machine, mut d) = made();
    assert_eq!([8, 9, 16, 0].map(|at| get(&mut d, at)), [0, FREE, 0xf, 0xff]);
    put(&mut d, 7, mode::INTERRUPTS);
    put(&mut d, 13, DONE);
    put(&mut d, 4, 0xd0);
    [8, 0x5a, 0xa5, 0x3c, 0xff].into_iter().for_each(|b| put(&mut d, 0, b));
    assert_eq!(get(&mut d, 8), status::FULL | status::SOME);
    // Four bytes in one round.
    put(&mut d, 6, 0x30 | control::CHAIN | control::GO);
    assert_eq!((get(&mut d, 14), get(&mut d, 9), get(&mut d, 8) & status::INTERRUPT), (4, BUSY, status::INTERRUPT));
    put(&mut d, 6, control::HALT);
    put(&mut d, 8, status::INTERRUPT);
    assert_eq!((get(&mut d, 9), get(&mut d, 8) & status::INTERRUPT), (FREE, 0));
    // Where to read, that ends, and three bytes.
    put(&mut d, 7, mode::FLUSH);
    put(&mut d, 0, 8);
    put(&mut d, 6, control::GO);
    put(&mut d, 6, 0x20 | control::CHAIN | control::READS | control::GO);
    assert_eq!([0; 4].map(|at| get(&mut d, at)), [0x5a, 0xa5, 0x3c, 0xff]);
}

#[test]
fn nobody_answers_and_it_resets_itself() {
    let (_machine, mut d) = made();
    put(&mut d, 4, 0x20);
    put(&mut d, 10, 0x42);
    put(&mut d, 6, control::GO);
    assert_eq!((get(&mut d, 8), get(&mut d, 14), get(&mut d, 0)), (status::ERROR, 0, 0xff));
    put(&mut d, 15, 1);
    assert_eq!((get(&mut d, 8), get(&mut d, 4), get(&mut d, 10)), (0, 0x20, 0x42));
}

/// The first bits of a round, and that the chip has the wire low when it takes them.
#[test]
fn the_wires_by_hand() {
    let (_machine, mut d) = made();
    let mut set = |clock: bool, data: bool| {
        put(&mut d, 16, u8::from(clock) << 2 | u8::from(data) << 3);
        get(&mut d, 16)
    };
    assert_eq!((set(true, true), set(true, false), set(false, false)), (3, 1, 0));
    for n in (0..8).rev() {
        let bit = 0xd0 >> n & 1 != 0;
        [false, true, false].into_iter().for_each(|clock| {
            set(clock, bit);
        });
    }
    assert_eq!((set(false, true), set(true, true)), (0, 1));
    // Nothing else is reached by it while the chip has it.
    assert_eq!(set(false, true), 2);
}
