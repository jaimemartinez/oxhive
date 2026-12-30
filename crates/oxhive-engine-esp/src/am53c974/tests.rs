// Own
use super::*;
use crate::disks::{Disks, Pin, filled};
use knows::{Knows, SEAT, setup};
use oxhive_engine_pci::{Bus, FunctionLines};
use std::sync::Arc;

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Card<false>>>(&(SEAT, setup()));
}
#[test]
fn it_keeps_the_laws_with_whole_commands() {
    trial::laws::<Pci<Knows>>(&(SEAT, setup()));
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Card<false>>>(&(SEAT, setup()), &[include_str!("states/1.hex")]);
}

const PORTS: u64 = 0xc000;

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    disks: Disks,
    pin: Arc<Pin>,
}
fn bench<const TEKRAM: bool>() -> Bench {
    let memory = Memory::new(vec![Part { start: 0, len: 0x40000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(oxhive_engine_base::Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    machine.window(0, Some(Window { space: Space::MEMORY, at: 0, len: 1 << 32, rank: -1, shows: (Bus::ROOT.memory(), 0), read_only: false, written: None }));
    let slot = machine.add("s", Made::of::<Pci<Card<TEKRAM>>>((SEAT, setup())).unwrap()).unwrap();
    let pin = Arc::new(Pin::default());
    machine.join_sink(&slot, FunctionLines::of(slot.shape()).unwrap().out, pin.clone(), 0);
    let disks = Disks::default();
    disks.0.lock().unwrap().all = vec![(0, filled(400)), (2, filled(8))];
    disks.join(&machine, &slot);
    machine.reset(&slot, Reset::On);
    let mut b = Bench { door: machine.door(), machine, slot, disks, pin };
    b.config(0x10, &(PORTS as u32).to_le_bytes());
    b.config(4, &5u16.to_le_bytes());
    b.told();
    b
}
impl Bench {
    fn config(&mut self, at: u64, bytes: &[u8]) {
        self.door.write(Bus::ROOT.config(), 3 << 15 | at, bytes);
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::PORTS, PORTS + at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::PORTS, PORTS + at, &mut b);
        u32::from_le_bytes(b)
    }
    /// The phase, the step and why it interrupts. Reading it takes the interrupt away.
    fn why(&mut self) -> (u32, u32, u32) {
        assert!(self.pin.high());
        let all = (self.get(0x10) & 7, self.get(0x18), self.get(0x14));
        assert!(!self.pin.high());
        all
    }
    /// The next order goes with so many bytes of the memory.
    fn dma(&mut self, at: u32, len: u32, to_guest: bool, order: u32) {
        self.set(0x40, 0);
        self.set(0x44, len);
        self.set(0x48, at);
        for (r, up) in [(0, 0), (4, 8), (0x38, 16)] {
            self.set(r, len >> up & 0xff);
        }
        self.set(0xc, order | 0x80);
        self.set(0x40, if to_guest { 0x83 } else { 3 });
    }
    /// A command by the queue, for that target.
    fn command(&mut self, target: u32, command: &[u8]) {
        self.set(0x10, target);
        self.set(8, 0x80);
        for b in command {
            self.set(8, (*b).into());
        }
        self.set(0xc, 0x42);
    }
    /// The status and the message, and the bus is free.
    fn ends(&mut self) -> u32 {
        self.set(0xc, 0x11);
        assert_eq!(self.why(), (7, 4, 8));
        let status = self.get(8);
        assert_eq!(self.get(8), 0);
        self.set(0xc, 0x12);
        assert_eq!(self.why().2, 0x20);
        status
    }
    /// The first command of a unit after a reset only says that there was one.
    fn told(&mut self) {
        self.command(0, &[0; 6]);
        assert_eq!(self.why(), (3, 4, 0x18));
        assert_eq!(self.ends(), 2);
    }
    /// All that the guest reads of the chip and of the card, but for the interrupt, that reading takes away.
    fn registers(&mut self) -> Vec<u32> {
        (0..24).map(|n| n * 4).filter(|at| *at != 0x14).map(|at| self.get(at)).collect()
    }
    fn bytes(&self, at: u64, len: usize) -> Vec<u8> {
        let mut b = vec![0; len];
        self.machine.memory().read(at, &mut b).unwrap();
        b
    }
}
const READ_2: [u8; 10] = [0x28, 0, 0, 0, 0, 3, 0, 0, 2, 0];
const WRITE_2: [u8; 10] = [0x2a, 0, 0, 0, 0, 3, 0, 0, 2, 0];

#[test]
fn whose_it_is() {
    let mut b = bench::<false>();
    assert_eq!((b.get(0x38) & 0xff, b.get(0x20) & 0xff), (0x12, 7));
    // Once it is written there it is the high part of the count, that an order takes.
    b.set(0x38, 5);
    assert_eq!(b.get(0x38) & 0xff, 0);
    b.set(0xc, 0x80);
    assert_eq!(b.get(0x38) & 0xff, 5);
    // Nobody at 5.
    b.command(5, &[0; 6]);
    assert_eq!(b.why().2, 0x20);
}

#[test]
fn byte_by_byte() {
    let mut b = bench::<false>();
    b.command(0, &[0x12, 0, 0, 0, 5, 0]);
    assert_eq!(b.why(), (1, 4, 0x18));
    let mut got = Vec::new();
    for n in 0..5 {
        b.set(0xc, 0x10);
        assert_eq!(b.why(), (if n == 4 { 3 } else { 1 }, 4, 0x10));
        got.push(b.get(8) as u8);
    }
    assert_eq!((got[0], got[3]), (0, 0x12));
    assert_eq!(b.ends(), 0);
    // One that it does not know.
    b.command(0, &[0x3d, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(b.why(), (3, 4, 0x18));
    assert_eq!(b.ends(), 2);
}

#[test]
fn by_the_memory() {
    let mut b = bench::<false>();
    let m = b.machine.memory();
    m.write(0x1000, &[0x80]).unwrap();
    m.write(0x1001, &WRITE_2).unwrap();
    let new: Vec<u8> = (0..1024).map(|n| (n * 13 / 7) as u8).collect();
    m.write(0x2000, &new).unwrap();
    b.set(0x10, 0);
    b.dma(0x1000, 11, false, 0x42);
    assert_eq!(b.why(), (0, 4, 0x18));
    b.dma(0x2000, 1024, false, 0x10);
    assert_eq!(b.why(), (3, 4, 0x10));
    // Where it is, what is left, and that it is done.
    assert_eq!((b.get(0x50), b.get(0x4c), b.get(0x54) & 0x18), (0x2400, 0, 8));
    assert_eq!(b.ends(), 0);
    assert!(b.disks.0.lock().unwrap().all[0].1[3 * 512..5 * 512] == new);
    b.command(0, &READ_2);
    assert_eq!(b.why(), (1, 4, 0x18));
    // In two pieces, and the second one with too much room.
    b.dma(0x4000, 600, true, 0x10);
    assert_eq!(b.why(), (1, 4, 0x10));
    b.dma(0x4000 + 600, 600, true, 0x10);
    assert_eq!(b.why(), (3, 4, 0x10));
    assert_eq!((b.get(0x4c), b.get(0)), (176, 176));
    assert!(b.bytes(0x4000, 1024) == new && b.bytes(0x4400, 100) == [0; 100]);
    assert_eq!(b.ends(), 0);
}

#[test]
fn more_than_a_chunk() {
    let mut b = bench::<false>();
    b.disks.0.lock().unwrap().hold = true;
    b.command(0, &[0x28, 0, 0, 0, 0, 1, 0, 1, 0, 0]);
    assert!(!b.pin.high());
    b.disks.let_go();
    assert_eq!(b.why(), (1, 4, 0x18));
    b.dma(0x8000, 256 * 512, true, 0x10);
    assert!(!b.pin.high());
    b.disks.let_go();
    assert_eq!(b.why(), (3, 4, 0x10));
    assert!(b.bytes(0x8000, 256 * 512) == filled(400)[512..257 * 512]);
}

#[test]
fn in_the_wrong_way_and_where_there_is_nothing() {
    let mut b = bench::<false>();
    b.command(0, &READ_2);
    b.why();
    b.dma(0x4000, 1024, false, 0x10);
    b.why();
    assert_eq!(b.bytes(0x4000, 1024), [0; 1024]);
    b.ends();
    b.command(0, &WRITE_2);
    b.why();
    b.dma(0xf000_0000, 1024, false, 0x10);
    b.why();
    assert_eq!(b.get(0x54) & 2, 2);
}

#[test]
fn what_is_given_up() {
    let mut b = bench::<false>();
    b.disks.0.lock().unwrap().hold = true;
    b.command(0, &READ_2);
    // Another one before it ends: it waits until the first one has left.
    b.command(0, &[0x12, 0, 0, 0, 5, 0]);
    assert!(!b.pin.high());
    b.disks.let_go();
    assert_eq!(b.why(), (1, 4, 0x18));
    // A reset of the chip with one under way.
    b.command(0, &READ_2);
    b.set(0xc, 2);
    b.disks.let_go();
    assert!(!b.pin.high());
    assert_eq!((b.get(0x10), b.get(0x1c)), (0, 0));
    // And of the bus, that the guest is told.
    b.command(0, &READ_2);
    b.set(0xc, 3);
    assert_eq!(b.why().2, 0x80);
    assert!(b.disks.0.lock().unwrap().held.is_empty());
    // The queue holds 16.
    for n in 0..40 {
        b.set(8, n);
    }
    assert_eq!((b.get(0x1c), b.get(8)), (16, 0));
}

#[test]
fn it_is_as_new_after_a_reset() {
    let mut b = bench::<false>();
    b.machine.reset(&b.slot, Reset::On);
    b.config(0x10, &(PORTS as u32).to_le_bytes());
    b.config(4, &5u16.to_le_bytes());
    let new = b.registers();
    b.told();
    b.disks.0.lock().unwrap().hold = true;
    b.set(0x20, 0x43);
    b.set(0x38, 9);
    b.dma(0x2000, 0x1234, true, 0x10);
    b.command(0, &READ_2);
    for n in 0..5 {
        b.set(8, n);
    }
    assert!(b.registers() != new && !b.disks.0.lock().unwrap().held.is_empty());
    b.machine.reset(&b.slot, Reset::On);
    b.config(0x10, &(PORTS as u32).to_le_bytes());
    b.config(4, &5u16.to_le_bytes());
    assert_eq!(b.registers(), new);
    assert!(!b.pin.high() && b.disks.0.lock().unwrap().held.is_empty());
    // And the unit says again that there was one.
    b.disks.0.lock().unwrap().hold = false;
    b.told();
}

#[test]
fn it_goes_on_in_another_machine() {
    let mut a = bench::<false>();
    a.disks.0.lock().unwrap().hold = true;
    a.command(0, &READ_2);
    let mut b = bench::<false>();
    b.disks.0.lock().unwrap().hold = true;
    b.machine.put(&a.machine.take()).unwrap();
    b.disks.let_go();
    assert_eq!(b.why(), (1, 4, 0x18));
    b.dma(0x4000, 1024, true, 0x10);
    assert_eq!(b.why(), (3, 4, 0x10));
    assert!(b.bytes(0x4000, 1024) == filled(400)[3 * 512..5 * 512]);
    b.machine.reset(&b.slot, Reset::On);
    assert!(!b.pin.high());
}

#[test]
fn the_small_memory() {
    let mut b = bench::<true>();
    let mut words = Vec::new();
    for at in [0u32, 32, 33, 63] {
        b.config(0xc0, &[0]);
        for bit in (0..9).rev().map(|n| (0x180 | at) >> n & 1) {
            b.config(0x80, &[(bit as u8) << 6]);
            b.config(0x80, &[0x80 | (bit as u8) << 6]);
        }
        words.push((0..16).fold(0u16, |w, _| {
            b.config(0x80, &[0]);
            b.config(0x80, &[0x80]);
            let mut first = [0];
            b.door.read(Bus::ROOT.config(), 3 << 15, &mut first);
            w << 1 | u16::from(first[0] == 0x22)
        }));
    }
    assert_eq!((words[0], words[1], words[2]), (0x57, 0xf07, 0x400));
    assert_eq!(super::words().iter().fold(0u16, |all, w| all.wrapping_add(*w)), 0x1234);
    assert_eq!(words[3], super::words()[63]);
    let mut id = [0; 4];
    b.door.read(Bus::ROOT.config(), 3 << 15, &mut id);
    assert_eq!(u32::from_le_bytes(id), 0x2020_1022);
}
