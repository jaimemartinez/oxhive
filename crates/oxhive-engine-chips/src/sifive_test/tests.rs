// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<SifiveTest>(&Order::Little);
    trial::laws::<SifiveTest>(&Order::Big);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<SifiveTest>(&Order::Little, &[include_str!("states/1.hex")]);
}

#[test]
fn it_ends_the_machine() {
    for (order, turn) in [(Order::Little, u32::to_le_bytes as fn(u32) -> [u8; 4]), (Order::Big, u32::to_be_bytes)] {
        let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let slot = machine.add("test", Made::of::<SifiveTest>(order).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0x100000)));
        let said = Arc::new(Mutex::new(Vec::new()));
        let to = said.clone();
        machine.listen(Box::new(move |_, tell| to.lock().unwrap().push(tell.clone())));
        machine.reset_all(Reset::On);
        let mut door = machine.door();
        for value in [0x5555, 0x7_5555, 0x1_3333, 0x7777, 0x1234, 0] {
            door.write(Space::MEMORY, 0x100000, &turn(value));
        }
        // In another place it means nothing.
        door.write(Space::MEMORY, 0x100004, &turn(0x5555));
        let mut b = [1; 4];
        door.read(Space::MEMORY, 0x100000, &mut b);
        assert_eq!(b, [0; 4]);
        assert_eq!(*said.lock().unwrap(), [Tell::End(0), Tell::End(7), Tell::End(1), Tell::Restart]);
    }
}

#[test]
fn its_option() {
    let of = |v: &str| order(&Options(vec![("endianness".into(), v.into())]));
    assert_eq!((of("1"), of("2"), order(&Options::default())), (Ok(Order::Big), Ok(Order::Little), Ok(Order::Little)));
    assert!(of("0").is_err() && of("3").is_err());
}
