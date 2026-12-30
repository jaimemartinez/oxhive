// Own
use super::*;
use crate::arm_gicv3::{DISTRIBUTOR, Gic, GicSetup, Out, REDISTRIBUTOR, REGISTERS, interface::reg};
use std::sync::Arc;

const MEMORY: u64 = 0x4000_0000;
const LEN: u64 = 0x10_0000;
const LIKE: u64 = MEMORY;
const WAITS: u64 = MEMORY + 0x2_0000;
const DEVICES: u64 = MEMORY + 0x4_0000;
const COLLECTIONS: u64 = MEMORY + 0x5_0000;
const QUEUE_AT: u64 = MEMORY + 0x6_0000;
const EVENTS: u64 = MEMORY + 0x7_0000;
const ITS: u64 = 0x0808_0000;
const CPUS: Space = Space(4);
const SETUP: ItsSetup = ItsSetup { cpus: 2, one_side: true };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Its>(&SETUP);
    trial::laws::<Its>(&ItsSetup { cpus: 1, one_side: false });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Its>(&SETUP, &[include_str!("states/1.hex")]);
}

struct Both {
    machine: Arc<Machine>,
    gic: Arc<Slot>,
    its: Arc<Slot>,
    door: Door,
    written: u64,
}
fn of() -> GicSetup {
    GicSetup { cpus: vec![0, 1], regions: vec![2], irqs: 64, messages: true, ..GicSetup::default() }
}
/// The two with their tables, all of one level, and the queue of 4 KiB.
fn both() -> Both {
    let memory = Memory::new(vec![Part { start: MEMORY, len: LEN, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let gic = machine.add("gic", Made::of::<Gic>(of()).unwrap()).unwrap();
    machine.place(&gic, 0, Some((Space::MEMORY, 0)));
    machine.place(&gic, 1, Some((Space::MEMORY, DISTRIBUTOR)));
    (0..2).for_each(|n| machine.place(&gic, of().registers(n), Some((CPUS, u64::from(n) * REGISTERS))));
    let its = machine.add("its", Made::of::<Its>(SETUP).unwrap()).unwrap();
    (0..2).for_each(|n| machine.place(&its, n, Some((Space::MEMORY, ITS + u64::from(n) * HALF))));
    machine.join(&its, TO_GIC, &gic, of().from_its());
    machine.reset_all(Reset::On);
    let mut b = Both { door: machine.door(), machine, gic, its, written: 0 };
    b.set(0, 2);
    b.machine.memory().write(LIKE, &vec![0x41; 0xe000]).unwrap();
    for cpu in 0..2 {
        let own = DISTRIBUTOR + cpu * REDISTRIBUTOR;
        b.long(own + 0x70, LIKE | 15);
        b.long(own + 0x78, WAITS + (cpu << 16));
        b.set(own, 1);
        b.register(cpu, reg::PMR, 0xff);
        b.register(cpu, reg::IGRPEN1, 1);
    }
    b.long(ITS + 0x100, VALID | DEVICES);
    b.long(ITS + 0x108, VALID | COLLECTIONS);
    b.long(ITS + 0x80, VALID | QUEUE_AT);
    b.set(ITS, 1);
    b
}
impl Both {
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn long(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(Space::MEMORY, at, &mut b);
        u64::from_le_bytes(b)
    }
    fn register(&mut self, cpu: u64, reg: u64, value: u64) {
        self.door.write(CPUS, cpu * REGISTERS + reg, &value.to_le_bytes());
    }
    /// The number that a processor takes, and ends.
    fn take(&mut self, cpu: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(CPUS, cpu * REGISTERS + reg::IAR1, &mut b);
        let irq = u64::from_le_bytes(b);
        self.register(cpu, reg::EOIR1, irq);
        irq
    }
    fn put(&mut self, words: [u64; 4]) {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        self.machine.memory().write(QUEUE_AT + self.written, &bytes).unwrap();
        self.written = (self.written + 32) % 0x1000;
    }
    fn go(&mut self) {
        self.long(ITS + 0x88, self.written);
    }
    /// What was left of a long queue, a part each time.
    fn rest(&mut self) {
        for _ in 0..8 {
            self.machine.step(self.machine.clock.now()).unwrap();
        }
    }
    fn order(&mut self, words: [u64; 4]) {
        self.put(words);
        self.go();
        assert_eq!(self.get(ITS + 0x90), self.written, "{words:x?}");
    }
    fn message(&self, device: u16, event: u32) {
        self.machine.message(&self.its, 0, from(device), event.into());
    }
    /// The device 8 with 4 events, of which the 1 is the interrupt 8200 in the collection 0, that is of processor 0. The collection 1 is of processor 1.
    fn usual(&mut self) {
        self.order([8 << 32 | 0x08, 1, VALID | EVENTS, 0]);
        self.order([0x09, 0, VALID, 0]);
        self.order([0x09, 0, VALID | 1 << 16 | 1, 0]);
        self.order([8 << 32 | 0x0a, 8200 << 32 | 1, 0, 0]);
    }
}

#[test]
fn what_it_says_of_itself() {
    let mut b = both();
    let mut word = |at: u64| {
        let mut b4 = [0; 4];
        b.door.read(Space::MEMORY, ITS + at, &mut b4);
        u32::from_le_bytes(b4)
    };
    assert_eq!([word(0), word(4), word(0xffe0)], [1 << 31 | 1, 0x43b, 0x94]);
    assert_eq!(b.get(ITS + 8), 0x1f_0001_efb1);
    assert_eq!((b.get(ITS + 0x100) >> 48, b.get(ITS + 0x108) >> 48, b.get(ITS + 0x110)), (0x8107, 0x8407, 0));
    // They do not move while it is on.
    b.long(ITS + 0x80, 0);
    assert_eq!(b.get(ITS + 0x80), VALID | QUEUE_AT);
}

#[test]
fn a_message_goes_to_its_processor() {
    let mut b = both();
    b.usual();
    b.message(8, 1);
    assert_eq!((b.take(1), b.take(0), b.take(0)), (1023, 8200, 1023));
    // Another device, another event, and one that a processor writes, that is of the device 0.
    b.message(9, 1);
    b.message(8, 2);
    b.message(8, 4);
    b.set(ITS + HALF + TRANSLATER, 1);
    assert_eq!(b.take(0), 1023);
    // To the other one, also what waits.
    b.message(8, 1);
    b.order([8 << 32 | 0x01, 1, 1, 0]);
    assert_eq!((b.take(0), b.take(1)), (1023, 8200));
    b.order([8 << 32 | 0x03, 1, 0, 0]);
    assert!(b.gic.holds().0[usize::from(of().out(Out::Irq, 1))]);
    b.order([8 << 32 | 0x04, 1, 0, 0]);
    assert_eq!(b.take(1), 1023);
    b.message(8, 1);
    b.order([0x0e, 0, 1 << 16, 0]);
    assert_eq!((b.take(1), b.take(0)), (1023, 8200));
    // Its number is on again only when it is looked at.
    b.machine.memory().write(LIKE + 8, &[0]).unwrap();
    b.message(8, 1);
    assert_eq!(b.take(1), 1023);
    b.machine.memory().write(LIKE + 8, &[1]).unwrap();
    b.order([8 << 32 | 0x0c, 1, 0, 0]);
    assert_eq!(b.take(1), 8200);
    b.order([8 << 32 | 0x0f, 1, 0, 0]);
    b.message(8, 1);
    assert_eq!(b.take(1), 1023);
}

#[test]
fn tables_of_two_levels() {
    let mut b = both();
    b.set(ITS, 0);
    // Pages of 4 KiB: 512 in each one.
    b.long(ITS + 0x100, VALID | base::TWO_LEVELS | DEVICES);
    b.set(ITS, 1);
    b.machine.memory().write(DEVICES + 8, &(VALID | (DEVICES + 0x1000)).to_le_bytes()).unwrap();
    b.usual();
    b.message(8, 1);
    assert_eq!(b.take(0), 1023, "that part of the table is not there");
    b.order([520 << 32 | 0x08, 1, VALID | EVENTS, 0]);
    b.order([520 << 32 | 0x0a, 8200 << 32 | 1, 0, 0]);
    b.message(520, 1);
    assert_eq!(b.take(0), 8200);
    assert_eq!(b.get(DEVICES + 0x1000 + 8 * 8) & 1, 1);
}

/// Each command with each of its fields wrong does nothing, and the next one is done.
#[test]
fn commands_that_cannot_be() {
    let mut b = both();
    b.usual();
    let bad = [
        [1 << 48 | 0x08, 1, VALID | EVENTS, 0],
        [8 << 32 | 0x08, 16, VALID | EVENTS, 0],
        [0x09, 0, VALID | 2 << 16, 0],
        [0x09, 0, VALID | 0xf_ffff_ffff << 16, 0],
        [8 << 32 | 0x0a, 8200 << 32 | 4, 0, 0],
        [8 << 32 | 0x0a, 8191 << 32 | 1, 0, 0],
        [8 << 32 | 0x0a, 0x1_0000 << 32 | 1, 0, 0],
        [8 << 32 | 0x0b, 1, 0, 0],
        [8 << 32 | 0x01, 1, 7, 0],
        [8 << 32 | 0x01, 2, 1, 0],
        [9 << 32 | 0x0f, 1, 0, 0],
        [8 << 32 | 0x03, u64::MAX, 0, 0],
        [0x0d, 0, 9, 0],
        [0x0e, 0, 0, 5 << 16],
        [0xff, u64::MAX, u64::MAX, u64::MAX],
        [0x05, 0, 0, 0],
    ];
    bad.into_iter().for_each(|c| b.order(c));
    b.message(8, 1);
    assert_eq!(b.take(0), 8200);
}

#[test]
fn a_table_that_cannot_be_read_stops_it() {
    let mut b = both();
    b.usual();
    let at = b.written;
    b.order([8 << 32 | 0x08, 1, VALID, 0]);
    // Its table is at 0, where there is no memory.
    b.put([8 << 32 | 0x0a, 8200 << 32 | 1, 0, 0]);
    b.go();
    assert_eq!(b.get(ITS + 0x90), at + 32 | 1);
    // The guest puts another one in its place, and says that it goes on.
    b.written = at + 32;
    b.order([8 << 32 | 0x08, 1, VALID | EVENTS, 0]);
    // A queue that is nowhere is passed over, as the original does; and with a pointer out of it nothing is done.
    b.set(ITS, 0);
    b.long(ITS + 0x80, VALID | 0x000f_ffff_ffff_f000);
    b.set(ITS, 1);
    b.long(ITS + 0x88, 32);
    b.rest();
    assert_eq!(b.get(ITS + 0x90), 32);
    b.long(ITS + 0x88, 0xf_ffe0);
    b.rest();
    assert_eq!(b.get(ITS + 0x90), 32);
}

/// A long queue is done in parts, and nobody waits for all of it.
#[test]
fn a_long_queue_goes_on_by_itself() {
    let mut b = both();
    b.usual();
    (0..100).for_each(|_| b.put([0x05, 0, 0, 0]));
    b.put([8 << 32 | 0x03, 1, 0, 0]);
    let before = b.get(ITS + 0x90);
    b.go();
    assert_eq!((b.get(ITS + 0x90) - before, b.take(0)), (64 * 32, 1023));
    b.machine.step(Ns(1)).unwrap();
    assert_eq!((b.get(ITS + 0x90), b.take(0)), (b.written, 8200));
}
