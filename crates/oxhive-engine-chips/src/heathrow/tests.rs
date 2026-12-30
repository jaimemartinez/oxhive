// Own
use super::*;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Heathrow>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Heathrow>(&(), &[include_str!("states/1.hex")]);
}

#[test]
fn by_edge_and_by_level() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("pic", Made::of::<Heathrow>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    let mut d = machine.door();
    let mut put = |at: u64, value: u32| d.write(Space::MEMORY, at, &value.to_le_bytes());
    let mut e = machine.door();
    let mut get = |at: u64| {
        let mut b = [0; 4];
        e.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    };
    let out = || slot.holds().0[0];
    // One of the second registers by edge, and one by level: it stays after it goes only the first.
    for (line, clears) in [(16u16, true), (20, false)] {
        put(0x24, 1 << line);
        machine.set_line(&slot, line, true);
        assert_eq!((get(0x20), get(0x2c), out()), (if clears { 1 << line } else { 0 }, 1 << line, true));
        put(0x28, !0);
        assert_eq!(out(), !clears);
        machine.set_line(&slot, line, false);
        assert_eq!((get(0x2c), out()), (0, false));
    }
    // The inputs from 32 on are in the first ones.
    machine.set_line(&slot, 33, true);
    machine.set_line(&slot, 33, false);
    assert_eq!((get(0x10), out()), (2, false));
    put(0x14, 2);
    assert!(out());
    assert_eq!([0, 0x30, 0xffc].map(&mut get), [0; 3]);
}
