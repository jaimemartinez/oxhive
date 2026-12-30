// Own
use super::*;
use std::sync::{Arc, Mutex};

fn setup() -> WaysSetup {
    WaysSetup(vec![(0x2000, 0x1000), (0x1000, 0x800)])
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ways>(&setup());
    trial::laws::<Ways>(&WaysSetup::default());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ways>(&setup(), &[include_str!("states/1.hex")]);
}

type All = Arc<Mutex<Vec<(u16, u64, u64)>>>;
struct Hears(All);
impl Sink for Hears {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, line: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap().push((line, at, data));
        true
    }
}

#[test]
fn each_one_gets_its_own() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x4000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("ways", Made::of::<Ways>(setup()).unwrap()).unwrap();
    let all = All::default();
    for line in 0..2 {
        machine.join_sink(&slot, line, Arc::new(Hears(all.clone())), line);
    }
    machine.reset_all(Reset::On);
    for at in [0xffc, 0x1000, 0x17fc, 0x1800, 0x2000, 0x2ffc, 0x3000, 0x4000, u64::MAX] {
        machine.message(&slot, 0, at, 0x1234_5678);
    }
    assert_eq!(*all.lock().unwrap(), [(1, 0, 0x1234_5678), (1, 0x7fc, 0x1234_5678), (0, 0, 0x1234_5678), (0, 0xffc, 0x1234_5678)]);
    let word = |at| {
        let mut b = [0; 4];
        machine.memory().read(at, &mut b).unwrap();
        u32::from_le_bytes(b)
    };
    assert_eq!([word(0xffc), word(0x1000), word(0x1800), word(0x2ffc), word(0x3000)], [0x1234_5678, 0, 0x1234_5678, 0, 0x1234_5678]);
}

#[test]
fn two_in_the_same_place() {
    for bad in [vec![(0, 0x1001), (0x1000, 1)], vec![(0, 0)], vec![(u64::MAX, 1)]] {
        assert!(Ways::new(WaysSetup(bad)).is_err());
    }
    assert!(Ways::new(WaysSetup(vec![(0, 0x1000), (0x1000, 1)])).is_ok());
}
