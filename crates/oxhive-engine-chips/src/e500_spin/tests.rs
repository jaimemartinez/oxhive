// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Spin>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Spin>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn each_one_has_its_number_until_somebody_writes() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("spin", Made::of::<Spin>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let read = |door: &mut Door| {
        let mut b = [0; 32];
        b.chunks_mut(8).enumerate().for_each(|(n, b)| door.read(Space::MEMORY, 31 * 32 + 8 * n as u64, b));
        b
    };
    let numbers = |all: [u32; 8]| all.map(u32::to_be_bytes).concat();
    assert_eq!(read(&mut door)[..], numbers([0, 1, 0, 31, 0, 31, 0, 0]));
    door.write(Space::MEMORY, 31 * 32 + 8, &0x1_0000_0002u64.to_be_bytes());
    door.write(Space::MEMORY, 31 * 32 + 6, &[0x12, 0x34]);
    assert_eq!(read(&mut door)[..], numbers([0, 0x1234, 1, 2, 0, 31, 0, 0]));
}
