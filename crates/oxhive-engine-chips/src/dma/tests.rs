// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for wide in [false, true] {
        trial::laws::<Dma>(&Setup { wide });
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Dma>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// The last word that came by each line.
#[derive(Default)]
struct Heard(Mutex<[Option<Grant>; 4]>);
impl Sink for Heard {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, line: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap()[usize::from(line)] = Grant::of(at, data);
        true
    }
}

struct Pair {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    heard: Arc<Heard>,
}

fn pair(wide: bool) -> Pair {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("dma", Made::of::<Dma>(Setup { wide }).unwrap()).unwrap();
    for (area, at) in [(0, 0), (1, if wide { 16 } else { 8 }), (2, 0x81), (3, 0x87), (4, 0x481), (5, 0x487)] {
        machine.place(&slot, area, Some((Space::PORTS, at)));
    }
    let heard = Arc::new(Heard::default());
    machine.watch_out(&slot, 0, 4, heard.clone());
    machine.reset(&slot, Reset::On);
    Pair { door: machine.door(), machine, slot, heard }
}

impl Pair {
    fn out(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    fn two(&mut self, port: u64) -> u16 {
        self.out(0x0c, 0);
        u16::from_le_bytes([self.get(port), self.get(port)])
    }
    /// The channel 2, for so many bytes at 0x12_3456.
    fn set(&mut self, mode: u8, bytes: u16) {
        self.out(0x0a, 6);
        self.out(0x0c, 0);
        self.out(0x0b, mode | 2);
        let ([a, b], [c, d]) = (0x3456u16.to_le_bytes(), (bytes - 1).to_le_bytes());
        for (port, value) in [(4, a), (4, b), (5, c), (5, d), (0x81, 0x12), (0x0a, 2)] {
            self.out(port, value);
        }
    }
    fn grant(&self) -> Option<Grant> {
        self.heard.0.lock().unwrap()[2].clone()
    }
    fn moved(&self, number: u32, n: u64) {
        self.machine.message(&self.slot, 2, number.into(), n);
    }
}

#[test]
fn a_device_is_given_its_place() {
    let mut p = pair(false);
    p.set(0x44, 512);
    assert_eq!(p.grant(), None);
    p.machine.set_line(&p.slot, 2, true);
    let g = p.grant().unwrap();
    assert_eq!((g.at, g.left, g.only_counts, g.down), (0x12_3456, 512, false, false));
    assert_eq!((p.two(4), p.two(5), p.get(8)), (0x3456, 511, 0x40));
    p.moved(g.number, 200);
    assert_eq!((p.two(4), p.two(5), p.get(8)), (0x351e, 311, 0x40));
    // The guest thinks again, and goes on.
    p.out(0x0a, 6);
    assert_eq!(p.grant(), None);
    p.moved(g.number, 100);
    p.out(0x0a, 2);
    let g = p.grant().unwrap();
    assert_eq!((g.at, g.left), (0x12_351e, 312));
    p.moved(g.number, 312);
    assert_eq!((p.two(4), p.two(5), p.get(8), p.get(8)), (0x3656, 0xffff, 0x44, 0x40));
    // It does not go on by itself.
    p.machine.set_line(&p.slot, 2, false);
    p.heard.0.lock().unwrap()[2] = None;
    p.machine.set_line(&p.slot, 2, true);
    assert_eq!(p.grant(), None);
}

#[test]
fn one_that_begins_again() {
    let mut p = pair(false);
    p.set(0x54, 64);
    p.machine.set_line(&p.slot, 2, true);
    let first = p.grant().unwrap();
    p.moved(first.number, 64);
    let next = p.grant().unwrap();
    assert_eq!((next.at, next.left, next.number != first.number, p.get(8)), (0x12_3456, 64, true, 0x44));
}

#[test]
fn in_words() {
    let mut p = pair(true);
    // Its ports are every two.
    for (port, value) in [(0x18, 0), (0x16, 0x45), (4, 0), (4, 0x80), (6, 0xff), (6, 0), (0x83, 1), (0x14, 1)] {
        p.out(port, value);
    }
    p.machine.set_line(&p.slot, 1, true);
    let g = p.heard.0.lock().unwrap()[1].clone().unwrap();
    assert_eq!((g.at, g.left), (0x1_0000, 512));
}

#[test]
fn what_a_grant_copies() {
    let memory = Memory::new(vec![Part { start: 0, len: 0x1000, file: None, read_only: false }]).unwrap();
    let mut up = Grant::of(0x100, 6).unwrap();
    assert_eq!((up.write(&memory, &[1, 2, 3, 4]), up.write(&memory, &[5, 6, 7]), up.left()), (4, 2, 0));
    let copy = |at: u64, n: u64| {
        let mut b = [9; 8];
        assert_eq!(Grant::of(at, n).unwrap().read(&memory, &mut b), n as usize);
        b
    };
    assert_eq!(copy(0x100, 8), [1, 2, 3, 4, 5, 6, 0, 0]);
    assert_eq!(copy(0x105 | DOWN, 3), [6, 5, 4, 9, 9, 9, 9, 9]);
    assert_eq!(copy(0x100 | ONLY_COUNTS, 3), [0, 0, 0, 9, 9, 9, 9, 9]);
    assert_eq!(copy(0xffff_fff0, 8), [0; 8]);
}
