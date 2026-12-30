// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc4xxPlb>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc4xxPlb>(&(), &[include_str!("states/1.hex")]);
}

const DEVICE_CONTROL: Space = Space(5);
fn get(door: &mut Door, n: u64) -> u32 {
    let mut b = [0; 4];
    door.read(DEVICE_CONTROL, n * 4, &mut b);
    u32::from_be_bytes(b)
}
fn put(door: &mut Door, n: u64, value: u32) {
    door.write(DEVICE_CONTROL, n * 4, &value.to_be_bytes());
}
fn made() -> (std::sync::Arc<Machine>, Door) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("it", Made::of::<Ppc4xxPlb>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((DEVICE_CONTROL, FIRST * 4)));
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}

#[test]
fn it_keeps_the_priorities() {
    let (machine, mut d) = made();
    (FIRST..FIRST + REGISTERS).for_each(|n| put(&mut d, n, !0));
    for n in FIRST..FIRST + REGISTERS {
        assert_eq!(get(&mut d, n), if n == 0x87 { KEPT } else { 0 });
    }
    machine.reset_all(Reset::Machine);
    assert_eq!(get(&mut d, 0x87), 0);
}
