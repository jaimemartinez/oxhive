// Own
use super::*;

const SETUP: Setup = Setup { order: Order::Big, edge: 2 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<XpsIntc>(&SETUP);
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<XpsIntc>(&SETUP, &[include_str!("states/1.hex")]);
}

#[test]
fn by_level_and_by_edge() {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("intc", Made::of::<XpsIntc>(SETUP).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    machine.reset_all(Reset::On);
    let mut w = machine.door();
    let mut put = |n: u64, value: u32| w.write(Space::MEMORY, n * 4, &value.to_be_bytes());
    let mut r = machine.door();
    let mut get = |n: u64| {
        let mut b = [0; 4];
        r.read(Space::MEMORY, n * 4, &mut b);
        u32::from_be_bytes(b)
    };
    let high = || slot.holds().0[0];
    assert_eq!(get(register::VECTOR), u32::MAX);
    // It can be tried before it listens, and not after.
    put(register::STATUS, 4);
    assert_eq!(get(register::STATUS), 4);
    put(register::TAKEN, 4);
    put(register::MASTER, 0xff);
    put(register::STATUS, 4);
    assert_eq!((get(register::STATUS), get(register::MASTER)), (0, 3));
    put(register::ENABLE, 3);
    machine.set_line(&slot, 0, true);
    assert_eq!((get(register::PENDING), get(register::VECTOR), high()), (1, 0, true));
    // It is still up, so it comes back.
    put(register::TAKEN, 1);
    assert!(high());
    machine.set_line(&slot, 0, false);
    put(register::TAKEN, 1);
    assert!(!high());
    machine.set_line(&slot, 1, true);
    assert_eq!((get(register::VECTOR), high()), (1, true));
    put(register::TAKEN, 2);
    assert!(!high());
    put(register::DISABLE, 2);
    assert_eq!(get(register::ENABLED), 1);
}
