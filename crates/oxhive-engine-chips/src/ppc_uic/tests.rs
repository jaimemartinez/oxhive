// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<PpcUic>(&Setup { vectors: true });
    trial::laws::<PpcUic>(&Setup { vectors: false });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<PpcUic>(&Setup { vectors: true }, &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Outputs(Mutex<[bool; 2]>);
impl Sink for Outputs {
    fn line(&self, line: u16, high: bool) {
        self.0.lock().unwrap()[usize::from(line)] = high;
    }
}

#[test]
fn what_enters_goes_where_it_is_told() {
    const DEVICE_CONTROL: Space = Space(5);
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("uic", Made::of::<PpcUic>(Setup { vectors: true }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((DEVICE_CONTROL, 0xc0 * 4)));
    let outputs = Arc::new(Outputs::default());
    machine.watch_out(&slot, 0, 2, outputs.clone());
    machine.reset_all(Reset::On);
    let mut door = machine.door();
    let mut put = |n: u64, value: u32| door.write(DEVICE_CONTROL, (0xc0 + n) * 4, &value.to_be_bytes());
    let mut door = machine.door();
    let mut get = |n: u64| {
        let mut b = [0; 4];
        door.read(DEVICE_CONTROL, (0xc0 + n) * 4, &mut b);
        u32::from_be_bytes(b)
    };
    let now = || *outputs.0.lock().unwrap();
    machine.set_line(&slot, 1, true);
    assert_eq!((get(register::STATUS), get(register::MASKED), now()), (0x4000_0000, 0, [false, false]));
    put(register::ENABLED, 0x6000_0000);
    assert_eq!((get(register::MASKED), now()), (0x4000_0000, [true, false]));
    // By level: it does not go while it is up.
    put(register::STATUS, !0);
    assert_eq!(now(), [true, false]);
    put(register::CRITICAL, 0x6000_0000);
    put(register::VECTORS, 0x1000);
    assert_eq!((get(register::VECTOR), now()), (0x1000 + 30 * 512, [false, true]));
    put(register::VECTORS, 0x1001);
    assert_eq!(get(register::VECTOR), 0x1001 & !3 | 512);
    machine.set_line(&slot, 1, false);
    assert_eq!((get(register::STATUS), get(register::VECTOR), now()), (0, 0, [false, false]));
    // By edge: it stays until it is taken away.
    put(register::EDGE, 0x2000_0000);
    machine.set_line(&slot, 2, true);
    machine.set_line(&slot, 2, false);
    assert_eq!(now(), [false, true]);
    put(register::STATUS, 0x2000_0000);
    assert_eq!(now(), [false, false]);
}
