// Own
use super::*;

const SETUP: Setup = Setup { planar: 0xfc, equipment: 0xc0 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<PrepSystemio>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<PrepSystemio>(&SETUP, &[include_str!("states/1.hex")]);
}

#[test]
fn what_each_port_says() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("ports", Made::of::<PrepSystemio>(SETUP).unwrap()).unwrap();
    for (n, at) in (0..).zip(PORTS) {
        machine.place(&slot, n, Some((Space::PORTS, at)));
    }
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let all = |d: &mut Door| {
        PORTS.map(|at| {
            let mut b = [0];
            d.read(Space::PORTS, at, &mut b);
            b[0]
        })
    };
    // As QEMU 10.0 answers in a 40p.
    assert_eq!(all(&mut d), [0, 0xff, 0xc0, 0xff, 0xff, 0xff, 0, 0, 1, 0xfc]);
    assert_eq!(slot.holds().0, [true, false]);
    PORTS.iter().for_each(|at| d.write(Space::PORTS, *at, &[0xfd]));
    assert_eq!(all(&mut d), [1, 0xff, 0xc0, 0xff, 0xff, 0xff, 0, 0xf0, 1, 0xfc]);
    assert_eq!(slot.holds().0, [true, true]);
    d.write(Space::PORTS, 0x92, &[0]);
    d.write(Space::PORTS, 0x850, &[0xfe]);
    assert_eq!(slot.holds().0, [false, false]);
}
