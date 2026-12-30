// Own
use super::*;
use std::sync::{Arc, Mutex};

const SETUP: super::Setup = super::Setup { used: 1 << 3 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Dbdma>(&SETUP);
    trial::laws::<Dbdma>(&super::Setup { used: u32::MAX });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Dbdma>(&SETUP, &[include_str!("states/1.hex")]);
}

/// Whoever has the channel, and who hears its interrupts.
#[derive(Default)]
struct Heard(Mutex<(Vec<(u64, Piece)>, u32)>);
impl Sink for Heard {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().1 += u32::from(high);
    }
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap().0.push((at, Piece::of(data)));
        true
    }
}

struct Mac {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    memory: Memory,
    door: Door,
    heard: Arc<Heard>,
}
const PROGRAM: u32 = 0x1000;
fn mac(orders: &[(u16, u16, u32, u32)]) -> Mac {
    let memory = Memory::new(vec![Part { start: 0, len: 0x1_0000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("dbdma", Made::of::<Dbdma>(SETUP).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x8000_0000)));
    let heard = Arc::new(Heard::default());
    for line in [3, 4, PIECES + 3, PIECES + 4] {
        machine.join_sink(&slot, line, heard.clone(), line);
    }
    machine.reset_all(Reset::On);
    for (n, (what, len, at, with)) in orders.iter().enumerate() {
        let mut b = Vec::new();
        b.extend(len.to_le_bytes());
        b.extend(what.to_le_bytes());
        b.extend(at.to_le_bytes());
        b.extend(with.to_le_bytes());
        memory.write(u64::from(PROGRAM) + n as u64 * 16, &b).unwrap();
    }
    Mac { door: machine.door(), machine, slot, memory, heard }
}
impl Mac {
    fn put(&mut self, n: u64, register: usize, value: u32) {
        self.door.write(Space::MEMORY, 0x8000_0000 + (n << SHIFT) + register as u64 * 4, &value.to_le_bytes());
    }
    fn get(&mut self, n: u64, register: usize) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, 0x8000_0000 + (n << SHIFT) + register as u64 * 4, &mut b);
        u32::from_le_bytes(b)
    }
    fn wait(&mut self, ns: u64) {
        let to = self.machine.clock.now().after(ns);
        self.machine.step(to).unwrap();
    }
    fn go(&mut self, n: u64) {
        self.put(n, register::NEXT, PROGRAM);
        self.put(n, register::CONTROL, 0x8000_8000);
        self.wait(1);
    }
    /// What was left and the status, of an order.
    fn ended(&self, n: u64) -> (u16, u16) {
        let mut b = [0; 4];
        self.memory.read(u64::from(PROGRAM) + n * 16 + 12, &mut b).unwrap();
        (u16::from_le_bytes([b[0], b[1]]), u16::from_le_bytes([b[2], b[3]]))
    }
    fn heard(&self) -> (Vec<(u64, Piece)>, u32) {
        std::mem::take(&mut *self.heard.0.lock().unwrap())
    }
}
const GOING: u16 = (status::RUN | status::ACTIVE) as u16;

#[test]
fn it_brings_and_takes() {
    let mut m = mac(&[(0x0000, 0x200, 0x4000, 0), (0x3030, 0x100, 0x5000, 0), (0x7000, 0, 0, 0)]);
    m.go(3);
    assert_eq!(m.heard(), (vec![(0x4000, Piece { len: 0x200, out: true, last: false, flush: false })], 0));
    m.machine.message(&m.slot, 3, 0, 0);
    m.wait(1);
    assert_eq!((m.ended(0), m.heard()), ((0, GOING), (vec![(0x5000, Piece { len: 0x100, out: false, last: true, flush: false })], 0)));
    m.machine.message(&m.slot, 3, 0, 0x10);
    m.wait(1);
    assert_eq!((m.ended(1), m.heard()), ((0x10, GOING), (vec![], 1)));
    assert_eq!((m.get(3, register::CONTROL), m.get(3, register::NEXT)), (status::RUN, PROGRAM + 0x20));
    // What nobody asked for.
    m.machine.message(&m.slot, 3, 0, 0x33);
    m.machine.message(&m.slot, 9, 0, 0x33);
    assert_eq!((m.ended(1), m.ended(2)), ((0x10, GOING), (0, 0)));
}

#[test]
fn words_and_branches() {
    let mut m = mac(&[(0x4600, 4, 0x2002, 0x1122_3344), (0x5600, 2, 0x2001, 0xaaaa_bbbb), (0x600c, 0, 0, PROGRAM + 0x40), (0x7000, 0, 0, 0), (0x7000, 0, 0, 0)]);
    m.go(3);
    let mut b = [0; 4];
    m.memory.read(0x2000, &mut b).unwrap();
    assert_eq!(b, [0x44, 0x33, 0x22, 0x11]);
    m.memory.read(u64::from(PROGRAM) + 0x18, &mut b).unwrap();
    assert_eq!(b, [0x44, 0x33, 0xaa, 0xaa]);
    assert_eq!((m.get(3, register::STATUS), m.get(3, register::NEXT)), (status::RUN | status::BRANCHED, PROGRAM + 0x40));
}

/// To stop it in the middle of a piece ends the piece first, and what the order says of it is as it was.
#[test]
fn it_ends_the_piece_before_it_stops() {
    let mut m = mac(&[(0x1000, 0x200, 0x4000, 0), (0x7000, 0, 0, 0)]);
    m.go(3);
    m.heard();
    m.put(3, register::CONTROL, 0x8000_0000);
    assert_eq!(m.heard().0, [(0, Piece { len: 0, out: false, last: false, flush: true })]);
    assert_eq!(m.get(3, register::STATUS), u32::from(GOING));
    m.machine.message(&m.slot, 3, 0, 0x80);
    m.wait(1);
    assert_eq!((m.ended(0), m.get(3, register::STATUS)), ((0x80, GOING), 0));
}

#[test]
fn what_is_wrong_kills_the_channel() {
    for bad in [(0x1000, 4, 0, 0), (0x1600, 4, 0x2000, 0), (0x4400, 4, 0x2000, 0), (0x4500, 4, 0x2000, 0)] {
        let mut m = mac(&[bad]);
        m.go(3);
        assert_eq!((m.get(3, register::STATUS), m.heard()), (status::RUN | status::DEAD, (vec![], 1)), "{bad:x?}");
        m.put(3, register::CONTROL, 0x8000_0000);
        assert_eq!(m.get(3, register::STATUS), 0);
    }
    // A channel that nobody has says that nothing went, and stays there.
    let mut m = mac(&[(0x1000, 4, 0x2000, 0)]);
    m.go(4);
    assert_eq!((m.ended(0), m.heard()), ((4, GOING), (vec![], 0)));
}

/// A program that goes round for ever leaves time for the rest, and one that waits takes none.
#[test]
fn a_program_without_end() {
    let mut m = mac(&[(0x600c, 0, 0, PROGRAM)]);
    m.go(3);
    m.wait(REST * 10);
    assert_eq!(m.get(3, register::STATUS), u32::from(GOING) | status::BRANCHED);
    m.put(3, register::CONTROL, 0x8000_0000);
    m.wait(REST * 2);
    assert_eq!(m.slot.holds().1.first().copied().flatten(), None);
    let mut m = mac(&[(0x6001, 0, 0, 0), (0x7000, 0, 0, 0)]);
    m.put(3, register::WAIT, 1 << 16);
    m.go(3);
    assert_eq!((m.get(3, register::NEXT), m.slot.holds().1.first().copied().flatten()), (PROGRAM, None));
    m.put(3, register::WAIT, 1 << 16 | 1);
    m.wait(1);
    assert_eq!(m.get(3, register::NEXT), PROGRAM + 0x10);
}
