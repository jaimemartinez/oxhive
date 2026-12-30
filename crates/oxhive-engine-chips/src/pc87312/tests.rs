// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pc87312>(&Setup { config: 12 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pc87312>(&Setup { config: 12 }, &[include_str!("states/1.hex")]);
}

#[test]
fn it_says_who_it_is_once() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("sio", Made::of::<Pc87312>(Setup { config: 12 }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x398)));
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let mut get = |d: &mut Door, at| {
        let mut b = [0];
        d.read(Space::PORTS, at, &mut b);
        b[0]
    };
    assert_eq!([0x398, 0x398, 0x399].map(|at| get(&mut d, at)), [0x88, 0, 0x0f]);
    for (n, value) in [(0, 0x0f), (1, 0x10), (2, 0), (3, 0), (0xff, 0)] {
        d.write(Space::PORTS, 0x398, &[n]);
        assert_eq!((get(&mut d, 0x398), get(&mut d, 0x399)), (n, value));
        d.write(Space::PORTS, 0x399, &[n.wrapping_add(5)]);
        assert_eq!(get(&mut d, 0x399), if n < 3 { n + 5 } else { 0 });
    }
}
