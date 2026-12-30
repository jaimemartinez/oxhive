// Own
use super::interface::{SIDE, reg, register};
use super::*;
use std::sync::Arc;

const MEMORY: u64 = 0x4000_0000;
/// The tables of the messages of each processor.
const LIKE: u64 = MEMORY;
const WAITS: u64 = MEMORY + 0x2_0000;

fn of(cpus: u64) -> GicSetup {
    GicSetup { cpus: (0..cpus).map(|n| n / 16 << 8 | n % 16).collect(), regions: vec![cpus as u16], irqs: 96, messages: true, ..GicSetup::default() }
}
fn safe() -> GicSetup {
    GicSetup { security: true, ..of(2) }
}
fn guests() -> GicSetup {
    GicSetup { virtualization: true, ..of(1) }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Gic>(&GicSetup::default());
    trial::laws::<Gic>(&GicSetup { virtualization: true, nonsecure: true, ..safe() });
    trial::laws::<Gic>(&GicSetup { regions: vec![3, 1], priority_bits: 8, irqs: 992, ..of(4) });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Gic>(&GicSetup { irqs: 64, ..of(1) }, &[include_str!("states/1.hex")]);
}

#[test]
fn what_cannot_be() {
    let no = |s: GicSetup| Gic::new(s).err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(no(GicSetup { cpus: Vec::new(), ..of(1) }), "num-cpu must be at least 1");
    assert_eq!(no(GicSetup { irqs: 1024, ..of(1) }), "requested 1024 interrupt lines exceeds GIC maximum 1020");
    assert_eq!(no(GicSetup { irqs: 0, ..of(1) }), "requested 0 interrupt lines is below GIC minimum 32");
    assert_eq!(no(GicSetup { irqs: 100, ..of(1) }), "100 interrupt lines unsupported: not divisible by 32");
    assert_eq!(no(GicSetup { regions: vec![1], ..of(2) }), "Capacity of the redist regions(1) does not match the number of vcpus(2)");
    assert!([GicSetup { cpus: vec![1, 1], ..of(2) }, GicSetup { cpus: vec![1 << 31], ..of(1) }, GicSetup { priority_bits: 3, ..of(1) }, of(513)].into_iter().all(|s| !no(s).is_empty()));
}

struct Chip {
    setup: GicSetup,
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
const REGISTERS_AT: Space = Space(4);
fn chip(setup: GicSetup) -> Chip {
    let memory = Memory::new(vec![Part { start: MEMORY, len: 0x10_0000, file: None, read_only: false }]).unwrap();
    let machine = Machine::new(Setup { memory, held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("gic", Made::of::<Gic>(setup.clone()).unwrap()).unwrap();
    for secure in [false, setup.security] {
        let mut at = area(secure);
        machine.place(&slot, setup.areas(secure), Some((Space::MEMORY, at)));
        at += DISTRIBUTOR;
        for (n, cpus) in setup.regions.iter().enumerate() {
            machine.place(&slot, setup.areas(secure) + 1 + n as u16, Some((Space::MEMORY, at)));
            at += u64::from(*cpus) * REDISTRIBUTOR;
        }
    }
    (0..setup.cpus.len() as u16).for_each(|n| machine.place(&slot, setup.registers(n), Some((REGISTERS_AT, u64::from(n) * REGISTERS))));
    machine.reset_all(Reset::On);
    Chip { setup, door: machine.door(), machine, slot }
}
fn area(secure: bool) -> u64 {
    if secure { 0x1000_0000 } else { 0 }
}
/// From one processor and side.
#[derive(Clone, Copy)]
struct From(u16, u64);
const ONE: From = From(0, 0);
const TWO: From = From(1, 0);
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn byte(&mut self, at: u64, value: u8) {
        self.door.write(Space::MEMORY, at, &[value]);
    }
    fn long(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, at, &value.to_le_bytes());
    }
    fn ask(&mut self, From(cpu, side): From, reg: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(REGISTERS_AT, u64::from(cpu) * REGISTERS + side * SIDE + reg, &mut b);
        u64::from_le_bytes(b)
    }
    fn put(&mut self, From(cpu, side): From, reg: u64, value: u64) {
        self.door.write(REGISTERS_AT, u64::from(cpu) * REGISTERS + side * SIDE + reg, &value.to_le_bytes());
    }
    fn line(&self, irq: u16, cpu: u16, high: bool) {
        self.machine.set_line(&self.slot, self.setup.line(irq, cpu), high);
    }
    fn message(&self, what: u64, cpu: u64, irq: u32) {
        self.machine.message(&self.slot, self.setup.from_its(), what | cpu, irq.into());
    }
    fn high(&self, kind: Out) -> Vec<u16> {
        let holds = self.slot.holds();
        (0..self.setup.cpus.len() as u16).filter(|cpu| holds.0[usize::from(self.setup.out(kind, *cpu))]).collect()
    }
    fn frame(&self, cpu: u64, secure: bool) -> u64 {
        area(secure) + DISTRIBUTOR + cpu * REDISTRIBUTOR
    }
    /// All in group 1 and on, with any priority.
    fn on(&mut self) {
        self.set(0, 3);
        (1..3).for_each(|n| {
            self.set(0x80 + 4 * n, u32::MAX);
            self.set(0x100 + 4 * n, u32::MAX);
        });
        for cpu in 0..self.setup.cpus.len() as u16 {
            let own = self.frame(cpu.into(), false) + 0x1_0000;
            self.set(own + 0x80, u32::MAX);
            self.set(own + 0x100, u32::MAX);
            self.put(From(cpu, 0), reg::PMR, 0xff);
            self.put(From(cpu, 0), reg::IGRPEN1, 1);
        }
    }
    /// With messages: all on, of priority 0x40.
    fn with_messages(&mut self) {
        self.on();
        let memory = self.machine.memory();
        memory.write(LIKE, &vec![0x41; 0x1_0000 - 8192]).unwrap();
        for cpu in 0..self.setup.cpus.len() as u64 {
            let own = self.frame(cpu, false);
            self.long(own + 0x70, LIKE | 15);
            self.long(own + 0x78, WAITS + (cpu << 16));
            self.set(own, 1);
        }
    }
    fn waits(&self, cpu: u64, irq: u64) -> bool {
        let mut byte = [0];
        self.machine.memory().read(WAITS + (cpu << 16) + irq / 8, &mut byte).unwrap();
        byte[0] >> (irq % 8) & 1 != 0
    }
}

#[test]
fn what_it_says_of_itself() {
    let mut c = chip(GicSetup { irqs: 288, ..of(2) });
    assert_eq!((c.get(0), c.get(4), c.get(8)), (0x50, 0x037a_0008, 0x43b));
    assert_eq!((c.get(0xffe0), c.get(0xffe4), c.get(0xffe8), c.get(0xfffc)), (0x92, 0xb4, 0x3b, 0xb1));
    let (one, two) = (c.frame(0, false), c.frame(1, false));
    assert_eq!((c.get(one + 8), c.get(one + 12), c.get(two + 8), c.get(two + 12)), (0x0100_0001, 0, 0x0100_0111, 1), "the last one says so");
    assert_eq!((c.get(one), c.get(one + 0x14), c.get(one + 0xffe0)), (2, 6, 0x93));
    c.set(one + 0x14, 0);
    assert_eq!(c.get(one + 0x14), 0);
    assert_eq!((c.ask(ONE, reg::SRE), c.ask(ONE, reg::SRE_EL2), c.ask(ONE, reg::CTLR)), (7, 0xf, 0x8400));
    // One that nobody has.
    c.set(0x1c8, 1);
    assert_eq!((c.get(0x1c8), c.get(0x100), c.get(0xf000)), (0, 0, 0));
    let mut c = chip(safe());
    assert_eq!((c.get(area(true)), c.get(0), c.get(4) >> 10 & 1), (0x30, 0x10, 1));
}

#[test]
fn an_interrupt_goes_where_its_route_says() {
    let mut c = chip(of(2));
    c.on();
    c.line(40, 0, true);
    assert_eq!(c.high(Out::Irq), [0]);
    c.long(0x6000 + 8 * 40, 1);
    assert_eq!(c.high(Out::Irq), [1]);
    assert_eq!((c.ask(ONE, reg::IAR1), c.ask(TWO, reg::HPPIR1), c.ask(TWO, reg::IAR1)), (1023, 40, 40));
    assert_eq!((c.high(Out::Irq).len(), c.ask(TWO, reg::RPR), c.get(0x304)), (0, 0, 1 << 8));
    // It is still held: it comes again once it has ended.
    c.put(TWO, reg::EOIR1, 40);
    assert_eq!(c.high(Out::Irq), [1]);
    c.line(40, 0, false);
    assert!(c.high(Out::Irq).is_empty());
    // To nobody: it waits.
    c.long(0x6000 + 8 * 40, 7);
    c.line(40, 0, true);
    assert_eq!((c.high(Out::Irq).len(), c.get(0x204)), (0, 1 << 8));
}

#[test]
fn an_edge_is_kept() {
    let mut c = chip(of(1));
    c.on();
    c.set(0xc08, 2);
    c.line(32, 0, true);
    c.line(32, 0, false);
    assert_eq!((c.ask(ONE, reg::IAR1), c.ask(ONE, reg::IAR1)), (32, 1023));
    c.line(32, 0, true);
    c.put(ONE, reg::EOIR1, 32);
    assert_eq!(c.ask(ONE, reg::IAR1), 32, "it came while it ran");
}

#[test]
fn the_most_urgent_first_and_over_what_runs() {
    let mut c = chip(of(1));
    c.on();
    c.byte(0x400 + 40, 0x80);
    c.byte(0x400 + 41, 0x40);
    c.byte(0x400 + 42, 0x42);
    c.line(40, 0, true);
    assert_eq!(c.ask(ONE, reg::IAR1), 40);
    c.line(42, 0, true);
    c.line(41, 0, true);
    assert_eq!((c.ask(ONE, reg::IAR1), c.ask(ONE, reg::RPR)), (41, 0x40));
    // One that is as urgent does not enter: five bits count.
    assert_eq!((c.ask(ONE, reg::IAR1), c.ask(ONE, reg::HPPIR1)), (1023, 42));
    assert_eq!(c.ask(ONE, reg::AP1R0), 1 << 8 | 1 << 16);
    c.put(ONE, reg::EOIR1, 41);
    assert_eq!(c.ask(ONE, reg::IAR1), 41);
    c.put(ONE, reg::PMR, 0x40);
    c.put(ONE, reg::EOIR1, 41);
    assert!(c.high(Out::Irq).is_empty(), "the mask holds it");
}

#[test]
fn an_end_in_two_steps() {
    let mut c = chip(of(1));
    c.on();
    c.put(ONE, reg::CTLR, 2);
    c.line(33, 0, true);
    assert_eq!(c.ask(ONE, reg::IAR1), 33);
    c.put(ONE, reg::EOIR1, 33);
    assert_eq!((c.ask(ONE, reg::RPR), c.get(0x304), c.high(Out::Irq).len()), (0xff, 2, 0));
    c.put(ONE, reg::DIR, 33);
    assert_eq!((c.get(0x304), c.high(Out::Irq)), (0, vec![0]));
}

/// With each number: only what ran changes, and nothing outside.
#[test]
fn an_end_of_what_does_not_exist() {
    let mut c = chip(of(1));
    c.on();
    c.line(33, 0, true);
    for irq in (0..0x100_0000).step_by(1021).chain([1019, 1020, 1023, 1024, 8191, 0xff_ffff]) {
        assert_eq!(c.ask(ONE, reg::IAR1), 33);
        c.put(ONE, reg::EOIR1, irq);
        let ended = !(1020..8192).contains(&irq);
        assert_eq!(c.ask(ONE, reg::RPR) == 0xff, ended, "{irq}");
        if !ended {
            c.put(ONE, reg::EOIR1, 33);
        }
        c.set(0x384, 2);
    }
}

#[test]
fn processors_call_each_other() {
    let mut c = chip(of(18));
    c.on();
    c.put(ONE, reg::SGI1R, 5 << 24 | 0b110);
    assert_eq!(c.high(Out::Irq), [1, 2]);
    c.put(ONE, reg::SGI1R, 5 << 24 | 1 << 16 | 0b10);
    assert_eq!(c.high(Out::Irq), [1, 2, 17]);
    assert_eq!(c.ask(From(17, 0), reg::IAR1), 5);
    c.put(TWO, reg::SGI1R, 1 << 40 | 3 << 24);
    assert_eq!(c.high(Out::Irq).len(), 17, "who runs the other one does not hear it, and who asked still has that one");
    c.put(ONE, reg::SGI1R, 1 << 44 | 9 << 24 | 1);
    assert_eq!(c.get(c.frame(0, false) + 0x1_0200), 1 << 3);
}

#[test]
fn messages_wait_in_the_memory() {
    let mut c = chip(of(2));
    c.with_messages();
    c.message(its::SET, 0, 8200);
    c.message(its::SET, 0, 8193);
    assert_eq!((c.high(Out::Irq), c.waits(0, 8193), c.waits(0, 8200)), (vec![0], true, true));
    assert_eq!((c.ask(ONE, reg::IAR1), c.waits(0, 8193), c.waits(0, 8200)), (8193, false, true));
    // It has no active state: only the priority was held.
    c.put(ONE, reg::EOIR1, 8193);
    assert_eq!(c.high(Out::Irq), [0]);
    c.message(its::MOVE, 0, 8200);
    assert_eq!(c.high(Out::Irq), [0], "to itself");
    c.machine.message(&c.slot, c.setup.from_its(), its::MOVE, 1 << 32 | 8200);
    assert_eq!((c.high(Out::Irq), c.waits(0, 8200), c.waits(1, 8200)), (vec![1], false, true));
    c.machine.message(&c.slot, c.setup.from_its(), its::MOVE_ALL | 1, 0);
    assert_eq!((c.high(Out::Irq), c.waits(1, 8200)), (vec![0], false));
    c.message(its::CLEAR, 0, 8200);
    assert!(c.high(Out::Irq).is_empty() && !c.waits(0, 8200));
    // One that is not on.
    c.machine.memory().write(LIKE + 8, &[0]).unwrap();
    c.message(its::SET, 0, 8200);
    assert!(c.high(Out::Irq).is_empty() && c.waits(0, 8200));
    c.machine.memory().write(LIKE + 8, &[1]).unwrap();
    c.message(its::LOOK, 0, 0);
    assert_eq!(c.high(Out::Irq), [0]);
}

#[test]
fn messages_out_of_the_tables() {
    let mut c = chip(of(2));
    c.with_messages();
    for irq in [0, 33, 8191, 0x1_0000, u32::MAX] {
        c.message(its::SET, 0, irq);
        c.message(its::MOVE, 1, irq);
    }
    c.message(its::SET, 2, 8192);
    c.message(its::SET, 0xffff_ffff, 8192);
    c.machine.message(&c.slot, c.setup.from_its(), its::MOVE_ALL, 7 << 32);
    assert!(c.high(Out::Irq).is_empty());
    // Tables where there is no memory.
    let own = c.frame(0, false);
    c.long(own + 0x78, 0);
    assert_eq!(c.get(own + 0x78), WAITS as u32, "it does not move while it is used");
    c.set(own, 0);
    c.long(own + 0x78, 0x000f_ffff_ffff_0000);
    c.set(own, 1);
    c.message(its::SET, 0, 8192);
    assert!(c.high(Out::Irq).is_empty());
}

#[test]
fn what_is_secure_is_hidden() {
    let mut c = chip(safe());
    let (secure, el3) = (From(0, 1), From(0, 2));
    let top = area(true);
    c.set(top, 7);
    // 40 is of group 0, 41 of the secure group 1, 42 of the other one.
    c.set(top + 0x84, 1 << 10);
    c.set(top + 0xd04, 1 << 9);
    c.set(top + 0x104, 7 << 8);
    (40..43).for_each(|irq| c.byte(top + 0x400 + irq, 0x90));
    assert_eq!((c.get(0x104), c.get(0x84), c.get(0x428), c.get(top + 0x428)), (1 << 10, 0, 0x20_0000, 0x90_9090));
    c.byte(0x42a, 0x10);
    c.byte(0x429, 0x10);
    assert_eq!(c.get(top + 0x428), 0x88_9090);
    c.set(0x184, u32::MAX);
    assert_eq!(c.get(top + 0x104), 3 << 8);
    c.set(0x104, 1 << 10);
    c.put(el3, reg::CTLR_EL3, 0);
    c.put(secure, reg::PMR, 0xf8);
    c.put(el3, reg::IGRPEN1_EL3, 3);
    c.put(secure, reg::IGRPEN0, 1);
    c.line(42, 0, true);
    assert_eq!((c.high(Out::Low), c.high(Out::Secure).len(), c.high(Out::Irq).len()), (vec![0], 0, 0));
    assert_eq!((c.ask(secure, reg::IAR1), c.ask(el3, reg::IAR1), c.ask(ONE, reg::IAR1)), (1023, 1021, 42));
    assert_eq!((c.ask(ONE, reg::RPR), c.ask(secure, reg::RPR)), (0x10, 0x88));
    c.put(secure, reg::EOIR1, 42);
    assert_eq!(c.ask(secure, reg::RPR), 0x88, "it is not of that side");
    c.put(ONE, reg::EOIR1, 42);
    c.line(42, 0, false);
    c.line(41, 0, true);
    assert_eq!(c.high(Out::Secure), [0]);
    assert_eq!((c.ask(ONE, reg::HPPIR1), c.ask(secure, reg::IAR1)), (1023, 41));
    c.put(secure, reg::EOIR1, 41);
    c.line(41, 0, false);
    c.line(40, 0, true);
    assert_eq!(c.high(Out::Fiq), [0]);
    assert_eq!((c.ask(ONE, reg::IAR0), c.ask(secure, reg::IAR0)), (1023, 40));
    // The mask of the secure one below the half is not touched.
    c.put(secure, reg::PMR, 0x40);
    c.put(ONE, reg::PMR, 0xff);
    assert_eq!((c.ask(secure, reg::PMR), c.ask(ONE, reg::PMR)), (0x40, 0));
    c.put(ONE, reg::AP1R0, u64::MAX);
    assert_eq!(c.ask(ONE, reg::AP1R0), 0xffff_0000);
}

#[test]
fn with_one_side_there_is_no_way_back() {
    let mut c = chip(safe());
    c.set(0, 0x40);
    assert_eq!(c.get(area(true)), 0x30, "the other side does not decide it");
    c.set(area(true), 0x47);
    assert_eq!((c.get(area(true)), c.get(0)), (0x53, 0x53));
    c.set(area(true), 0);
    assert_eq!(c.get(0), 0x50);
}

const HCR: u64 = register(4, 12, 11, 0);
const MISR: u64 = register(4, 12, 11, 2);
const VMCR: u64 = register(4, 12, 11, 7);
const LR0: u64 = register(4, 12, 12, 0);
const PENDING: u64 = 1 << 62;
const ACTIVE: u64 = 1 << 63;
const GROUP_1: u64 = 1 << 60;
const REAL: u64 = 1 << 61;
const GUEST: From = From(0, 3);
fn with_guest() -> Chip {
    let mut c = chip(guests());
    c.on();
    c.put(ONE, HCR, 1);
    c.put(ONE, VMCR, 0xf8 << 24 | 3 << 18 | 2 << 21 | 2);
    c
}

#[test]
fn a_guest_takes_what_its_hypervisor_gives() {
    let mut c = with_guest();
    c.line(27, 0, true);
    assert_eq!(c.ask(ONE, reg::IAR1), 27);
    c.put(ONE, reg::CTLR, 2);
    c.put(ONE, reg::EOIR1, 27);
    c.put(ONE, LR0, PENDING | GROUP_1 | REAL | 0x80 << 48 | 27 << 32 | 27);
    assert_eq!(c.high(Out::VirtualIrq), [0]);
    assert_eq!((c.ask(GUEST, reg::IAR0), c.ask(GUEST, reg::IAR1), c.ask(GUEST, reg::RPR)), (1023, 27, 0x80));
    assert_eq!(c.ask(ONE, LR0) >> 62, 2);
    c.put(GUEST, reg::EOIR1, 27);
    let own = c.frame(0, false) + 0x1_0300;
    assert_eq!((c.ask(ONE, LR0) >> 62, c.get(own)), (0, 0), "the real one rests with it");
    assert_eq!((c.high(Out::Irq), c.ask(GUEST, reg::RPR)), (vec![0], 0xff));
}

#[test]
fn a_hypervisor_is_told() {
    let mut c = with_guest();
    c.put(ONE, HCR, 1 | 1 << 3);
    assert_eq!((c.high(Out::Maintenance), c.ask(ONE, MISR)), (vec![0], 8));
    c.put(ONE, LR0 + 8, PENDING | GROUP_1 | 1 << 41 | 50);
    assert!(c.high(Out::Maintenance).is_empty());
    assert_eq!(c.ask(GUEST, reg::IAR1), 50);
    c.put(GUEST, reg::EOIR1, 50);
    assert_eq!((c.ask(ONE, MISR), c.ask(ONE, MISR + 8), c.ask(ONE, MISR + 24)), (9, 2, 0xd));
    // An end of one that is in no list is counted.
    c.put(ONE, register(4, 12, 9, 0), 1);
    c.put(GUEST, reg::EOIR1, 60);
    assert_eq!(c.ask(ONE, HCR) >> 27, 1);
    c.put(GUEST, reg::EOIR1, 60);
    assert_eq!(c.ask(ONE, HCR) >> 27, 1, "nothing ran");
    c.put(ONE, LR0, ACTIVE | GROUP_1 | 9000);
    c.put(GUEST, reg::DIR, 9000);
    assert_eq!(c.ask(ONE, LR0) >> 63, 1, "not without the two steps");
}

#[test]
fn it_goes_and_comes() {
    let mut c = chip(of(2));
    c.with_messages();
    c.long(0x6000 + 8 * 40, 1);
    c.line(40, 0, true);
    c.message(its::SET, 0, 8200);
    let all = c.machine.take();
    let mut other = chip(of(2));
    other.machine.put(&all).unwrap();
    // The common one goes by the route that arrived.
    assert_eq!(other.high(Out::Irq), [0, 1]);
    assert_eq!(other.ask(TWO, reg::IAR1), 40);
}
