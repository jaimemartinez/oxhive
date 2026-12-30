// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Gpio>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Gpio>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn pins_come_in_and_go_out() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("gpio", Made::of::<Gpio>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let mut at = |at, value: Option<u32>| {
        if let Some(v) = value {
            door.write(Space::MEMORY, at, &v.to_be_bytes());
        }
        let mut b = [0; 4];
        door.read(Space::MEMORY, at, &mut b);
        u32::from_be_bytes(b)
    };
    at(0, Some(1 << 31));
    at(8, Some(u32::MAX));
    // Only the first one goes out.
    assert_eq!(at(8, None), 1 << 31);
    at(0x14, Some(1));
    machine.set_line(&slot, 31, true);
    machine.set_line(&slot, 30, true);
    machine.set_line(&slot, 0, false);
    assert_eq!((at(8, None), at(0xc, None)), (1 << 31 | 3, 2));
    machine.set_line(&slot, 31, false);
    assert_eq!((at(0xc, None), at(0xc, Some(2))), (3, 1));
    // A place where there is nothing.
    assert_eq!(at(0xffc, Some(5)), 0);
}
