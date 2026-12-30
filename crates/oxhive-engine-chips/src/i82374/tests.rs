// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<I82374>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<I82374>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn it_answers_as_the_original() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("lists", Made::of::<I82374>(()).unwrap()).unwrap();
    for (n, at) in (0..).zip(PORTS) {
        machine.place(&slot, n, Some((Space::PORTS, at)));
    }
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    for _ in 0..2 {
        for at in [0x40a].into_iter().chain(0x410..0x440) {
            let mut b = [1];
            d.read(Space::PORTS, at, &mut b);
            assert_eq!(b[0], if (0x410..0x418).contains(&at) { 0xff } else { 0 }, "{at:#x}");
            d.write(Space::PORTS, at, &[0xff]);
        }
        let mut b = [0; 4];
        d.read(Space::PORTS, 0x420, &mut b);
        assert_eq!(b, [0xff; 4]);
    }
}
