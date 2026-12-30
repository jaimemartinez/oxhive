// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ppc4xxEbc>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ppc4xxEbc>(&(), &[include_str!("states/1.hex")]);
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
    let slot = machine.add("it", Made::of::<Ppc4xxEbc>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((DEVICE_CONTROL, FIRST * 4)));
    machine.reset_all(Reset::On);
    let door = machine.door();
    (machine, door)
}

#[test]
fn it_answers_as_after_a_reset() {
    let (_machine, mut d) = made();
    for index in [0, 0x10, 0x20, 0x23, !0] {
        put(&mut d, 0x12, index);
        put(&mut d, 0x13, !0);
        assert_eq!((get(&mut d, 0x12), get(&mut d, 0x13)), (index, if index == 0x23 { 0x8040_0000 } else { 0 }));
    }
}
