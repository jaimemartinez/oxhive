// Own
use super::*;
use oxhive_engine_base::{Door, Machine, Made, Memory, Setup, Sink, Slot, Space, trial};
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Plugging>(&());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Plugging>(&(), &[include_str!("states/1.hex")]);
}

/// How many events there were, and what was let go.
type Seen = (u32, Vec<(u64, u64)>);
#[derive(Default)]
struct Ends(Mutex<Seen>);
impl Sink for Ends {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().0 += u32::from(high);
    }
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap().1.push((at, data));
        true
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    ends: Arc<Ends>,
}
impl Bench {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::PORTS, 0xae00 + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::PORTS, 0xae00 + at, &value.to_le_bytes());
    }
    fn say(&self, line: u16, bus: u64, data: u64) {
        self.machine.message(&self.slot, line, bus, data);
    }
    fn ends(&self) -> Seen {
        std::mem::take(&mut *self.ends.0.lock().unwrap())
    }
}

fn bench() -> Bench {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("plugging", Made::of::<Plugging>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0xae00)));
    let ends = Arc::new(Ends::default());
    machine.join_sink(&slot, EVENT, ends.clone(), 0);
    machine.join_sink(&slot, OUT, ends.clone(), 1);
    machine.reset(&slot, Reset::On);
    let b = Bench { door: machine.door(), machine, slot, ends };
    b.say(MAY, 0, 0xffff_fff8);
    b.say(MAY, 2, u32::MAX.into());
    b
}

#[test]
fn put_and_taken_out() {
    let mut b = bench();
    b.say(PUT, 0, 5);
    b.say(PUT, 2, 1);
    assert_eq!(b.ends(), (2, vec![]));
    assert_eq!((b.get(0xc), b.get(0), b.get(0)), (0xffff_fff8, 1 << 5, 0));
    b.set(0x10, 2);
    assert_eq!((b.get(0x10), b.get(0)), (2, 1 << 1));
    b.say(ASK, 2, 1);
    assert_eq!((b.ends(), b.get(4), b.get(4)), ((1, vec![]), 2, 2));
    // Only the lowest one.
    b.set(8, 0x82);
    assert_eq!((b.ends(), b.get(4)), ((0, vec![(2, 1)]), 0));
    // What cannot go stays, and in a bus that does not exist there is nothing.
    b.set(0x10, 0);
    b.set(8, 1);
    b.set(8, 0);
    b.set(0x10, 77);
    b.set(8, 1);
    assert_eq!((b.ends(), b.get(0), b.get(4), b.get(0xc)), ((0, vec![]), 0, 0, 0));
}

#[test]
fn the_number_of_a_card() {
    let mut b = bench();
    b.say(INDEX, 0, 7 << 32 | 4);
    b.set(0x14, 1 << 4);
    assert_eq!((b.get(0x14), b.get(0x14)), (7, 0));
    b.set(0x14, 1 << 4);
    b.set(0x10, 0);
    assert_eq!(b.get(0x14), 0);
    b.set(0x14, 1 << 9);
    assert_eq!(b.get(0x14), 0);
}

#[test]
fn a_reset_lets_go_what_was_asked() {
    let mut b = bench();
    b.say(ASK, 0, 9);
    b.say(ASK, 0, 1);
    b.ends();
    b.machine.reset(&b.slot, Reset::Machine);
    assert_eq!((b.ends(), b.get(4), b.get(0xc)), ((0, vec![(0, 9)]), 0, 0xffff_fff8));
}
