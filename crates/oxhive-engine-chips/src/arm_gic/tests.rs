// Own
use super::*;
use std::sync::Arc;

const TWO: GicSetup = GicSetup { cpus: 2, irqs: 96, revision: 2, security: false, virtualization: false, priority_bits: 8, nonsecure: false };
const SAFE: GicSetup = GicSetup { security: true, ..TWO };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Gic>(&GicSetup::default());
    trial::laws::<Gic>(&GicSetup { virtualization: true, priority_bits: 5, ..SAFE });
    trial::laws::<Gic>(&GicSetup { cpus: 8, irqs: 992, revision: 1, priority_bits: 4, nonsecure: true, ..SAFE });
    trial::laws::<Gic>(&GicSetup { revision: 0, ..TWO });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Gic>(&GicSetup { irqs: 64, ..SAFE }, &[include_str!("states/1.hex")]);
}

#[test]
fn what_cannot_be() {
    let no = |s: GicSetup| Gic::new(s).err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(no(GicSetup { cpus: 9, ..TWO }), "requested 9 CPUs exceeds GIC maximum 8");
    assert_eq!(no(GicSetup { irqs: 1024, ..TWO }), "requested 1024 interrupt lines exceeds GIC maximum 1020");
    assert_eq!(no(GicSetup { irqs: 100, ..TWO }), "100 interrupt lines unsupported: not divisible by 32");
    assert_eq!(no(GicSetup { revision: 0, ..SAFE }), "this GIC revision does not implement the security extensions");
    assert_eq!(no(GicSetup { revision: 1, virtualization: true, ..TWO }), "GIC virtualization extensions are only supported by revision 2");
    assert_eq!(no(GicSetup { priority_bits: 4, virtualization: true, ..TWO }), "num-priority-bits cannot be greater than 8 or less than 5");
    assert_eq!(no(GicSetup { priority_bits: 9, ..TWO }), "num-priority-bits cannot be greater than 8 or less than 4");
    assert!([GicSetup { cpus: 0, ..TWO }, GicSetup { irqs: 0, ..TWO }, GicSetup { revision: 3, ..TWO }].into_iter().all(|s| !no(s).is_empty()));
}

/// Each area is by itself, one after another.
const STEP: u64 = 0x1_0000;
struct Chip {
    setup: GicSetup,
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
/// The distributor or another part, as a processor sees it from one side.
#[derive(Clone, Copy)]
struct Seen(What, u8, bool);
fn chip(setup: GicSetup) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("gic", Made::of::<Gic>(setup).unwrap()).unwrap();
    (0..setup.views().len() as u16).for_each(|n| machine.place(&slot, n, Some((Space::MEMORY, STEP * u64::from(n)))));
    machine.reset_all(Reset::On);
    Chip { setup, door: machine.door(), machine, slot }
}
impl Chip {
    fn at(&self, Seen(what, cpu, secure): Seen) -> u64 {
        STEP * self.setup.views().iter().position(|v| v.own && (v.what, v.cpu, v.secure) == (what, cpu, secure)).unwrap() as u64
    }
    fn get(&mut self, from: Seen, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, self.at(from) + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, from: Seen, at: u64, value: u32) {
        self.door.write(Space::MEMORY, self.at(from) + at, &value.to_le_bytes());
    }
    fn byte(&mut self, from: Seen, at: u64, value: u8) {
        self.door.write(Space::MEMORY, self.at(from) + at, &[value]);
    }
    fn line(&self, irq: u16, cpu: u8, high: bool) {
        self.machine.set_line(&self.slot, self.setup.line(irq, cpu), high);
    }
    fn high(&self, kind: Out) -> Vec<usize> {
        let first = usize::from(self.setup.out(kind));
        let holds = self.slot.holds();
        (0..usize::from(self.setup.cpus)).filter(|cpu| holds.0.get(first + cpu) == Some(&true)).collect()
    }
    /// Everything on for each processor, with any priority.
    fn on(&mut self, secure: bool) {
        self.set(Seen(What::Distributor, 0, secure), CTLR, 3);
        for cpu in 0..self.setup.cpus {
            self.set(Seen(What::Interface, cpu, secure), 0, 3);
            self.set(Seen(What::Interface, cpu, secure), PMR, 0xff);
        }
    }
}
/// Those of processor 0 and 1 without another side.
const D: Seen = Seen(What::Distributor, 0, false);
const D1: Seen = Seen(What::Distributor, 1, false);
const C: Seen = Seen(What::Interface, 0, false);
const C1: Seen = Seen(What::Interface, 1, false);
/// And of the secure side.
const DS: Seen = Seen(What::Distributor, 0, true);
const CS: Seen = Seen(What::Interface, 0, true);
const CTLR: u64 = 0;
const PMR: u64 = 4;
const BPR: u64 = 8;
const IAR: u64 = 0xc;
const EOIR: u64 = 0x10;
const RPR: u64 = 0x14;
const HPPIR: u64 = 0x18;
const ABPR: u64 = 0x1c;
const DIR: u64 = 0x1000;
const GROUP: u64 = 0x80;
const ENABLE: u64 = 0x100;
const PENDING: u64 = 0x200;
const CLEAR: u64 = 0x280;
const ACTIVE: u64 = 0x300;
const PRIORITY: u64 = 0x400;
const TARGET: u64 = 0x800;
const CONFIG: u64 = 0xc00;
const SEND: u64 = 0xf00;

#[test]
fn who_it_is_and_how_it_begins() {
    let ids = |c: &mut Chip| (0..12).map(|n| c.get(D, 0xfd0 + 4 * n) as u8).collect::<Vec<_>>();
    let mut c = chip(TWO);
    assert_eq!([c.get(D, 4), c.get(D, 8), c.get(C, 0xfc)], [2 | 1 << 5, 0x43b, 0x2_043b]);
    assert_eq!(ids(&mut c), [4, 0, 0, 0, 0x90, 0xb4, 0x2b, 0, 0x0d, 0xf0, 5, 0xb1]);
    assert_eq!([c.get(D, ENABLE), c.get(D, ENABLE + 4), c.get(D, CONFIG), c.get(D, CONFIG + 4)], [0xffff, 0, 0xaaaa_aaaa, 0]);
    assert_eq!([c.get(C, PMR), c.get(C, BPR), c.get(C, ABPR), c.get(C, IAR), c.get(C, RPR), c.get(C, HPPIR)], [0, 0, 1, 1023, 0xff, 1023]);
    // The private ones go to who asks, and nothing is there over the last one.
    assert_eq!([c.get(D, TARGET), c.get(D1, TARGET), c.get(D, TARGET + 32), c.get(D, ENABLE + 12), c.get(D, 0x3f0)], [0x0101_0101, 0x0202_0202, 0, 0, 0]);
    let mut c = chip(GicSetup { revision: 1, cpus: 1, ..SAFE });
    assert_eq!([c.get(D, 4), c.get(C, 0xfc), c.get(D, TARGET), c.get(D, TARGET + 32)], [2 | 1 << 10, 0x1_043b, 0, 0]);
    assert_eq!(ids(&mut c)[4..7], [0x90, 0xb3, 0x1b]);
    let mut c = chip(GicSetup { revision: 0, ..TWO });
    assert_eq!([c.get(C, PMR), c.get(C, 0xfc), c.get(D, TARGET + 28)], [0xf0, 0, 0x0101_0100]);
    assert_eq!(ids(&mut c)[..7], [0, 0, 0, 0, 0x90, 0x13, 4]);
}

#[test]
fn a_line_that_is_held() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(D, ENABLE + 4, 1 << 8);
    c.byte(D, TARGET + 40, 2);
    c.byte(D, PRIORITY + 40, 0x50);
    c.line(40, 0, true);
    assert_eq!((c.get(D, PENDING + 4), c.high(Out::Irq), c.high(Out::Fiq)), (1 << 8, vec![1], vec![]));
    // To another one while it waits.
    c.byte(D, TARGET + 40, 1);
    assert_eq!(c.high(Out::Irq), [0]);
    assert_eq!([c.get(C1, IAR), c.get(C, HPPIR), c.get(C, IAR)], [1023, 40, 40]);
    assert_eq!((c.high(Out::Irq), c.get(D, ACTIVE + 4), c.get(C, RPR)), (vec![], 1 << 8, 0x50));
    c.set(C, EOIR, 40);
    // It asks again, until the line goes down.
    assert_eq!((c.high(Out::Irq), c.get(C, RPR)), (vec![0], 0xff));
    c.set(D, CLEAR + 4, 1 << 8);
    assert_eq!(c.high(Out::Irq), [0]);
    c.line(40, 0, false);
    assert_eq!((c.high(Out::Irq), c.get(D, PENDING + 4)), (vec![], 0));
    // A write asks by itself, and is over when it is taken.
    c.set(D, PENDING + 4, 1 << 8);
    assert_eq!((c.high(Out::Irq), c.get(C, IAR), c.get(D, PENDING + 4)), (vec![0], 40, 0));
}

#[test]
fn an_edge_and_who_goes_first() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(D, CONFIG + 8, 0xaaaa_aaaa);
    c.set(D, ENABLE + 4, u32::MAX);
    for irq in 32..36 {
        c.byte(D, TARGET + irq, 1);
    }
    for (irq, priority) in [(32, 0x80), (33, 0x40), (34, 0x40), (35, 0x44)] {
        c.byte(D, PRIORITY + irq, priority);
        c.line(irq as u16, 0, true);
        c.line(irq as u16, 0, false);
    }
    // The lowest number of priority, and then the lowest interrupt.
    assert_eq!([c.get(C, IAR), c.get(C, IAR)], [33, 1023]);
    assert_eq!((c.get(C, HPPIR), c.high(Out::Irq)), (34, vec![]));
    // One of more importance goes over it.
    c.byte(D, PRIORITY + 32, 0x10);
    assert_eq!((c.high(Out::Irq), c.get(C, IAR), c.get(C, RPR)), (vec![0], 32, 0x10));
    c.set(C, EOIR, 32);
    assert_eq!(c.get(C, RPR), 0x40);
    c.set(C, EOIR, 33);
    assert_eq!([c.get(C, IAR), c.get(C, RPR)], [34, 0x40]);
    c.set(C, EOIR, 34);
    // The mask lets through only what is under it.
    c.set(C, PMR, 0x44);
    assert_eq!([c.get(C, IAR), c.get(C, HPPIR)], [1023, 35]);
    c.set(C, PMR, 0x45);
    assert_eq!(c.get(C, IAR), 35);
    // One that does not exist ends nothing.
    c.set(C, EOIR, 1000);
    assert_eq!(c.get(C, RPR), 0x44);
}

#[test]
fn the_binary_point_says_who_can_interrupt() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(C, BPR, 3);
    c.set(D, ENABLE, 3 << 16);
    c.byte(D, PRIORITY + 16, 0x28);
    c.byte(D, PRIORITY + 17, 0x21);
    c.line(16, 0, true);
    assert_eq!([c.get(C, IAR), c.get(C, RPR), c.get(C, 0xd0)], [16, 0x20, 1 << 16]);
    c.line(17, 0, true);
    assert_eq!(c.high(Out::Irq), []);
    c.byte(D, PRIORITY + 17, 0x1f);
    assert_eq!((c.high(Out::Irq), c.get(C, IAR)), (vec![0], 17));
    // With 4 bits of priority the rest are not there.
    let mut c = chip(GicSetup { priority_bits: 4, ..TWO });
    c.byte(D, PRIORITY + 16, 0xff);
    c.set(C, PMR, 0xff);
    c.set(C, BPR, 0);
    c.set(C, 0xd4, u32::MAX);
    c.set(C, 0xd0, u32::MAX);
    assert_eq!([c.get(D, PRIORITY + 16), c.get(C, PMR), c.get(C, BPR), c.get(C, ABPR), c.get(C, 0xd4), c.get(C, 0xd0)], [0xf0, 0xf0, 3, 4, 0, 0xffff]);
}

#[test]
fn the_lowest_binary_point_goes_with_the_bits_of_a_priority() {
    for (priority_bits, least) in [(8, 0), (7, 0), (6, 1), (5, 2), (4, 3)] {
        let mut c = chip(GicSetup { priority_bits, ..TWO });
        assert_eq!([c.get(C, BPR), c.get(C, ABPR)], [least, least + 1], "{priority_bits}");
        c.set(C, BPR, 0);
        c.set(C, ABPR, 0);
        assert_eq!([c.get(C, BPR), c.get(C, ABPR)], [least, least + 1], "{priority_bits}");
    }
}

#[test]
fn one_processor_calls_another() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(D, SEND, 2 << 16 | 5);
    c.set(D1, SEND, 2 << 16 | 5);
    assert_eq!((c.high(Out::Irq), c.get(D, 0xf24), c.get(D1, 0xf24), c.get(D1, PENDING)), (vec![1], 0, 3 << 8, 1 << 5));
    // One for each who has sent it.
    assert_eq!(c.get(C1, IAR), 5);
    c.set(C1, EOIR, 5);
    assert_eq!(c.get(C1, IAR), 1 << 10 | 5);
    c.set(C1, EOIR, 1 << 10 | 5);
    assert_eq!(c.get(C1, IAR), 1023);
    // To all but itself, and to itself. Not by bytes, nor to who is not there.
    c.set(D, SEND, 1 << 24 | 1);
    c.set(D, SEND, 2 << 24 | 2);
    c.byte(D, SEND, 3);
    c.set(D, SEND, 0xfc << 16 | 4);
    assert_eq!([c.get(D, PENDING), c.get(D1, PENDING)], [1 << 2, 1 << 1]);
    // They are always on, and are not made to wait by the ordinary registers.
    c.set(D, ENABLE + 0x80, 0xffff);
    c.set(D, PENDING, 0xffff);
    c.set(D, CLEAR, 0xffff);
    assert_eq!([c.get(D, ENABLE), c.get(D, PENDING)], [0xffff, 1 << 2]);
}

#[test]
fn a_byte_without_a_bit_calls_nobody() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(D, 0xf20, 1 << 8);
    assert_eq!((c.get(D, PENDING), c.get(D, 0xf20)), (1 << 1, 1 << 8));
    for n in 0..16 {
        c.byte(D, 0xf20 + n, 0);
    }
    assert_eq!(c.get(D, PENDING), 1 << 1);
    c.set(D, 0xf10, u32::MAX);
    assert_eq!((c.get(D, PENDING), c.get(D, 0xf20), c.high(Out::Irq)), (0, 0, vec![]));
}

#[test]
fn what_is_of_each_processor_is_of_that_one() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(D, ENABLE, 1 << 27);
    c.set(D1, ENABLE, 1 << 27);
    c.byte(D1, PRIORITY + 27, 0x70);
    c.line(27, 1, true);
    assert_eq!((c.high(Out::Irq), c.get(D, PENDING), c.get(D, PRIORITY + 24)), (vec![1], 0, 0));
    c.set(D, PENDING, 1 << 27);
    c.set(D1, PENDING, 1 << 27);
    c.line(27, 1, false);
    c.set(D, CLEAR, 1 << 27);
    assert_eq!((c.get(D, PENDING), c.get(D1, PENDING), c.get(C1, IAR), c.get(C1, RPR)), (0, 1 << 27, 27, 0x70));
}

#[test]
fn it_ends_in_two_steps() {
    let mut c = chip(TWO);
    c.on(false);
    c.set(C, 0, 1 | 1 << 9);
    c.set(D, ENABLE, 1 << 20);
    c.byte(D, PRIORITY + 20, 0x30);
    c.line(20, 0, true);
    assert_eq!(c.get(C, IAR), 20);
    c.set(C, EOIR, 20);
    assert_eq!((c.get(C, RPR), c.get(D, ACTIVE), c.high(Out::Irq)), (0xff, 1 << 20, vec![]));
    c.set(C, DIR, 20);
    assert_eq!((c.get(D, ACTIVE), c.high(Out::Irq)), (0, vec![0]));
    // Without it, that register does nothing.
    c.set(C, 0, 1);
    assert_eq!(c.get(C, IAR), 20);
    c.set(C, DIR, 20);
    assert_eq!(c.get(D, ACTIVE), 1 << 20);
    c.set(D, 0x380, 1 << 20);
    assert_eq!(c.get(D, ACTIVE), 0);
}

#[test]
fn the_side_that_is_not_secure_sees_only_its_own() {
    let mut c = chip(SAFE);
    c.on(true);
    c.set(DS, GROUP, 1 << 17 | 1 << 3);
    c.set(DS, ENABLE, 3 << 16);
    c.byte(DS, PRIORITY + 16, 0x20);
    c.byte(DS, PRIORITY + 17, 0xa0);
    c.line(16, 0, true);
    c.line(17, 0, true);
    // It has half of the priorities, and no register of groups.
    assert_eq!([c.get(D, GROUP), c.get(D, ENABLE), c.get(D, PENDING), c.get(D, PRIORITY + 16)], [0, 1 << 17 | 1 << 3, 1 << 17, 0x4000]);
    c.byte(D, PRIORITY + 16, 0xff);
    c.byte(D, PRIORITY + 17, 0x60);
    c.set(D, ENABLE + 0x80, u32::MAX);
    assert_eq!([c.get(DS, PRIORITY + 16) & 0xffff, c.get(DS, ENABLE)], [0xb020, 0xffff | 1 << 16]);
    c.set(D, ENABLE, 1 << 17);
    // The first one is not for it. The secure one is told that the next is of the other group, unless it takes both.
    assert_eq!([c.get(C, IAR), c.get(C, HPPIR), c.get(CS, IAR), c.get(CS, RPR), c.get(C, RPR)], [1023, 1023, 16, 0x20, 0]);
    c.set(CS, EOIR, 16);
    c.line(16, 0, false);
    assert_eq!([c.get(CS, IAR), c.get(CS, HPPIR), c.get(CS, 0x28)], [1022, 1022, 17]);
    assert_eq!([c.get(C, IAR), c.get(CS, RPR), c.get(C, RPR), c.get(C, 0xd0), c.get(CS, 0xe8)], [17, 0xb0, 0x60, 1 << 24, 1 << 24]);
    // What it may not end goes on.
    c.set(CS, 0, 7);
    c.set(CS, EOIR, 17);
    assert_eq!((c.get(CS, RPR), c.get(CS, IAR)), (0xff, 17));
    // The mask of the secure side is not changed from below.
    c.set(CS, PMR, 0x40);
    c.set(C, PMR, 0xff);
    assert_eq!([c.get(CS, PMR), c.get(C, PMR)], [0x40, 0]);
    c.set(CS, PMR, 0xf0);
    c.set(C, PMR, 0x40);
    assert_eq!([c.get(CS, PMR), c.get(C, PMR)], [0xa0, 0x40]);
    // Each side turns on its own group, and calls with it.
    c.set(D, CTLR, 0);
    assert_eq!([c.get(DS, CTLR), c.get(D, CTLR)], [1, 0]);
    c.set(D, SEND, 2 << 24 | 3);
    c.set(D, SEND, 2 << 24 | 4);
    c.set(DS, SEND, 2 << 24 | 3);
    c.set(DS, SEND, 2 << 24 | 5);
    assert_eq!(c.get(DS, PENDING) & 0xffff, 1 << 3 | 1 << 5);
}

#[test]
fn group_0_by_the_fast_line() {
    let mut c = chip(SAFE);
    c.on(true);
    c.set(CS, 0, 3 | 1 << 3);
    c.set(DS, GROUP, 1 << 17);
    c.set(DS, ENABLE, 3 << 16);
    c.byte(DS, PRIORITY + 16, 0x80);
    c.line(17, 0, true);
    assert_eq!((c.high(Out::Irq), c.high(Out::Fiq)), (vec![0], vec![]));
    c.byte(DS, PRIORITY + 17, 0x90);
    c.line(16, 0, true);
    assert_eq!((c.high(Out::Irq), c.high(Out::Fiq)), (vec![], vec![0]));
}

#[test]
fn as_a_firmware_leaves_it() {
    let mut c = chip(GicSetup { nonsecure: true, ..SAFE });
    let all = |c: &mut Chip| [c.get(DS, GROUP), c.get(DS, GROUP + 8), c.get(DS, PRIORITY + 64), c.get(CS, PMR), c.get(C, PMR)];
    let ready = [u32::MAX, u32::MAX, 0x8080_8080, 0x80, 0];
    assert_eq!(all(&mut c), ready);
    c.set(DS, GROUP, 0);
    c.set(CS, PMR, 0);
    c.machine.reset_all(Reset::Machine);
    assert_eq!(all(&mut c), ready);
    // Without another side it is as always.
    let mut c = chip(GicSetup { nonsecure: true, ..TWO });
    assert_eq!([c.get(D, GROUP), c.get(D, PRIORITY + 64), c.get(C, PMR)], [0, 0, 0]);
}

#[test]
fn the_older_one_remembers_the_rise() {
    let mut c = chip(GicSetup { revision: 0, ..TWO });
    c.set(D, CTLR, 1);
    c.set(C, 0, 1);
    c.byte(D, TARGET + 33, 1);
    c.line(33, 0, true);
    assert_eq!(c.get(D, PENDING + 4), 0);
    c.set(D, ENABLE + 4, 1 << 1);
    c.line(33, 0, false);
    assert_eq!((c.get(D, PENDING + 4), c.high(Out::Irq), c.get(C, IAR)), (1 << 1, vec![0], 33));
    c.line(33, 0, true);
    c.set(C, EOIR, 33);
    assert_eq!((c.get(D, PENDING + 4), c.high(Out::Irq)), (1 << 1, vec![0]));
}

#[test]
fn a_reset_leaves_the_lines_as_they_are() {
    let mut c = chip(TWO);
    let ready = |c: &mut Chip| {
        c.on(false);
        c.set(D, ENABLE, 1 << 18);
    };
    ready(&mut c);
    // By a line that is joined: what is put by hand is not told again.
    let key = c.machine.add("key", crate::gpio_key::KIND.make(&Options::default()).unwrap()).unwrap();
    c.machine.join(&key, 0, &c.slot, c.setup.line(18, 0));
    c.machine.set_line(&key, 0, true);
    c.machine.reset(&c.slot, Reset::Machine);
    assert_eq!((c.high(Out::Irq), c.get(D, CTLR), c.get(D, ENABLE)), (vec![], 0, 0xffff));
    ready(&mut c);
    assert_eq!(c.high(Out::Irq), [0]);
}

const H: Seen = Seen(What::Hypervisor, 0, false);
const V: Seen = Seen(What::Virtual, 0, false);
const LIST: u64 = 0x100;

#[test]
fn a_guest_of_the_guest() {
    let mut c = chip(GicSetup { virtualization: true, ..TWO });
    c.on(false);
    c.set(H, 0, 1);
    c.set(V, 0, 1);
    c.set(V, PMR, 0xff);
    assert_eq!([c.get(H, 4), c.get(H, 0x30), c.get(V, PMR), c.get(V, BPR), c.get(V, ABPR)], [4 << 29 | 4 << 26 | 3, 15, 0xf8, 2, 3]);
    let waits = |irq: u32, priority: u32| 1 << 28 | priority >> 3 << 23 | irq;
    c.set(H, LIST, waits(40, 0x80));
    c.set(H, LIST + 4, waits(41, 0x40));
    c.set(H, LIST + 8, waits(42, 0x40));
    c.set(H, LIST + 16, waits(43, 0));
    assert_eq!((c.high(Out::VirtualIrq), c.high(Out::Irq), c.get(H, 0x30), c.get(H, LIST + 16)), (vec![0], vec![], 8, 0));
    assert_eq!([c.get(V, HPPIR), c.get(V, IAR), c.get(V, IAR), c.get(V, RPR), c.get(H, 0xf0)], [41, 41, 1023, 0x40, 1 << 8]);
    assert_eq!(c.get(H, LIST + 4), waits(41, 0x40) ^ 3 << 28);
    c.set(V, EOIR, 41);
    assert_eq!((c.get(H, LIST + 4), c.get(V, RPR), c.get(V, IAR)), (8 << 23 | 41, 0xff, 42));
    // One that is in no list is counted, if something ran.
    c.set(V, EOIR, 77);
    assert_eq!(c.get(H, 0), 1 << 27 | 1);
    c.set(V, EOIR, 77);
    assert_eq!(c.get(H, 0), 1 << 27 | 1);
    // The registers of the other processor are others.
    assert_eq!([c.get(Seen(What::Hypervisor, 1, false), 0), c.get(Seen(What::Virtual, 1, false), PMR)], [0, 0]);
    // What the hypervisor writes of the interface is what that guest reads of it.
    c.set(H, 8, 0x1f << 27 | 5 << 21 | 6 << 18 | 3);
    assert_eq!([c.get(V, 0), c.get(V, PMR), c.get(V, BPR), c.get(V, ABPR), c.get(H, 8)], [3, 0xf8, 5, 6, 0x1f << 27 | 5 << 21 | 6 << 18 | 3]);
}

#[test]
fn a_real_one_ends_with_that_of_the_guest() {
    let mut c = chip(GicSetup { virtualization: true, ..TWO });
    c.on(false);
    c.set(C, 0, 1 | 1 << 9);
    c.set(D, ENABLE, 1 << 27);
    c.line(27, 0, true);
    assert_eq!(c.get(C, IAR), 27);
    c.set(C, EOIR, 27);
    c.set(H, 0, 1);
    c.set(V, 0, 1);
    c.set(V, PMR, 0xff);
    c.set(H, LIST, 1 << 31 | 1 << 28 | 27 << 10 | 27);
    assert_eq!((c.get(V, IAR), c.get(D, ACTIVE), c.high(Out::Irq)), (27, 1 << 27, vec![]));
    c.set(V, EOIR, 27);
    assert_eq!((c.get(D, ACTIVE), c.high(Out::Irq)), (0, vec![0]));
    // Numbers of the ones that are sent, and those over the last one, touch nothing.
    for real in [5, 1023, 900] {
        c.set(H, LIST, 1 << 31 | 1 << 28 | real << 10 | 30);
        assert_eq!(c.get(V, IAR), 30);
        c.set(V, EOIR, 30);
    }
}

#[test]
fn the_hypervisor_is_told() {
    let mut c = chip(GicSetup { virtualization: true, ..TWO });
    c.set(H, 0, 1);
    assert_eq!((c.high(Out::Maintenance), c.get(H, 0x10)), (vec![], 0));
    // Nothing waits; one at most; and the group 0 of the guest is off.
    for (asked, says) in [(1 << 3, 1 << 3), (1 << 1, 1 << 1), (1 << 5, 1 << 5), (1 << 4, 0)] {
        c.set(H, 0, 1 | asked);
        assert_eq!((c.get(H, 0x10), c.high(Out::Maintenance).len()), (says, usize::from(says != 0)));
    }
    c.set(H, 0, 1);
    // One that wants to say when it ends.
    c.set(H, LIST, 1 << 19 | 1 << 28 | 50);
    assert_eq!([c.get(H, 0x10), c.get(H, 0x20)], [0, 0]);
    c.set(H, LIST, 1 << 19 | 50);
    assert_eq!((c.get(H, 0x10), c.get(H, 0x20), c.get(H, 0x30), c.high(Out::Maintenance)), (1, 1, 14, vec![0]));
    c.set(H, 0, 0);
    assert_eq!(c.high(Out::Maintenance), []);
}
