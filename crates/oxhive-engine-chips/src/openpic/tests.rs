// Own
use super::*;
use std::sync::Arc;

const TWO: Setup = Setup { model: Model::Freescale20, processors: 2 };
const NEW: Setup = Setup { model: Model::Freescale42, processors: 1 };
const MAC: Setup = Setup { model: Model::KeyLargo, processors: 1 };

#[test]
fn it_keeps_the_laws() {
    for setup in [TWO, NEW, MAC] {
        trial::laws::<Openpic>(&setup);
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Openpic>(&TWO, &[include_str!("states/1.hex")]);
}

struct One {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    little: bool,
}
impl One {
    fn new(setup: Setup) -> One {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
        let slot = machine.add("pic", Made::of::<Openpic>(setup).unwrap()).unwrap();
        machine.place(&slot, 0, Some((Space::MEMORY, 0)));
        machine.reset_all(Reset::On);
        One { machine, slot, little: setup.model == Model::KeyLargo }
    }
    fn put(&self, at: u64, value: u32) {
        let bytes = if self.little { value.to_le_bytes() } else { value.to_be_bytes() };
        self.machine.door().write(Space::MEMORY, at, &bytes);
    }
    fn get(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.machine.door().read(Space::MEMORY, at, &mut b);
        if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }
    }
    fn up(&self, cpu: usize, output: u8) -> bool {
        self.slot.holds().0[cpu * usize::from(output::ALL) + usize::from(output)]
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.slot, n, high);
    }
}

fn source(n: u64) -> u64 {
    area::SOURCES + n * 0x20
}
fn cpu(n: u64, register: u64) -> u64 {
    area::PROCESSORS + n * 0x1000 + register
}
const TASK: u64 = 0x80;
const TAKE: u64 = 0xa0;
const END: u64 = 0xb0;

#[test]
fn what_it_says_that_it_is() {
    let said = |setup| {
        let p = One::new(setup);
        [0, 0x1000, 0x1020, 0x10e0, area::TIMERS, source(0), source(0) + 0x10, source(20), 0x40, 1].map(|at| p.get(at))
    };
    let none = u32::MAX;
    assert_eq!(said(TWO)[..9], [0x0040_0200, 0x004f_0102, 0, 0xffff, 0, MASKED, 1, MASKED | POLARITY, none]);
    assert_eq!(said(NEW)[..9], [0x0040_0402, 0x00c3_0002, 0, 0xffff, 0, MASKED, 1, MASKED | POLARITY, none]);
    assert_eq!(said(MAC)[..9], [none, 0x003f_0002, 0, 0xff, 4_160_000, MASKED | MODE, 0, MASKED | MODE, none]);
}

#[test]
fn the_best_first_and_one_inside_of_another() {
    let p = One::new(TWO);
    p.put(cpu(0, TASK), 0);
    p.put(source(1), 3 << 16 | 0x31);
    p.put(source(2), 7 << 16 | BY_LEVEL | 0x72);
    p.line(1, true);
    assert!(p.up(0, output::ORDINARY) && !p.up(1, output::ORDINARY));
    assert_eq!(p.get(cpu(0, TAKE)), 0x31);
    assert!(!p.up(0, output::ORDINARY));
    // A better one comes while that one is served.
    p.line(2, true);
    assert!(p.up(0, output::ORDINARY));
    assert_eq!(p.get(source(2)) & ACTIVE, ACTIVE);
    assert_eq!(p.get(cpu(0, TAKE)), 0x72);
    // By level: it is still up when it ends.
    p.put(cpu(0, END), 0);
    assert!(p.up(0, output::ORDINARY));
    p.line(2, false);
    assert!(!p.up(0, output::ORDINARY));
    // The same as what is served, or less, waits.
    p.line(1, false);
    p.line(1, true);
    assert!(!p.up(0, output::ORDINARY));
    p.put(cpu(0, END), 0);
    assert!(p.up(0, output::ORDINARY));
    p.put(cpu(0, TASK), 3);
    assert!(!p.up(0, output::ORDINARY));
    // Nothing to take.
    assert_eq!(p.get(cpu(0, TAKE)), 0xffff);
    // Without anything to end nothing happens, nor for a processor that is not there.
    p.put(cpu(0, END), 0);
    p.put(cpu(9, TASK), 0);
    assert_eq!(p.get(cpu(9, TASK)), u32::MAX);
}

#[test]
fn a_message_goes_to_each_one() {
    let p = One::new(TWO);
    p.put(0x10a0, 5 << 16 | 0x55);
    p.put(cpu(0, TASK), 0);
    p.put(cpu(1, TASK), 0);
    // The rest of the bits are of nobody.
    p.put(cpu(1, 0x40), u32::MAX);
    assert!(p.up(0, output::ORDINARY) && p.up(1, output::ORDINARY));
    assert_eq!([p.get(cpu(0, TAKE)), p.get(cpu(0, TAKE))], [0x55, 0xffff]);
    assert!(p.up(1, output::ORDINARY));
    assert_eq!([p.get(cpu(1, TAKE)), p.get(cpu(1, TAKE))], [0x55, 0xffff]);
    assert_eq!(p.get(0x10a0) & ACTIVE, 0);
}

#[test]
fn critical_ones_and_reset() {
    let p = One::new(TWO);
    // For the second one, though it is masked.
    p.put(source(3) + 0x10, 1 << 29);
    p.put(source(3), MASKED | BY_LEVEL);
    p.line(3, true);
    assert!(p.up(1, output::CRITICAL) && !p.up(0, output::CRITICAL) && !p.up(1, output::ORDINARY));
    p.line(3, false);
    assert!(!p.up(1, output::CRITICAL));
    p.put(0x1090, 2);
    assert!(p.up(1, output::RESET) && !p.up(0, output::RESET));
    p.put(0x1020, MASKED);
    assert!(!p.up(1, output::RESET));

    let p = One::new(NEW);
    p.put(source(3) + 0x18, 2);
    p.put(source(3), BY_LEVEL);
    p.line(3, true);
    assert!(p.up(0, output::MACHINE_CHECK));
    p.put(source(3) + 0x18, 77);
    assert_eq!(p.get(source(3) + 0x18), 0);
}

#[test]
fn messages_of_pci() {
    let p = One::new(NEW);
    p.put(cpu(0, TASK), 0);
    p.put(source(231), 1 << 16 | 0xe7);
    p.put(area::MESSAGES + 0x140, 7 << 29 | 31 << 24);
    p.put(area::MESSAGES + 0x140, 7 << 29);
    assert_eq!((p.get(area::MESSAGES + 0x120), p.up(0, output::ORDINARY)), (1 << 7, true));
    assert_eq!([p.get(area::MESSAGES + 0x70), p.get(area::MESSAGES + 0x70)], [1 << 31 | 1, 0]);
    assert!(!p.up(0, output::ORDINARY));
}

#[test]
fn timers_go_round() {
    let p = One::new(TWO);
    let timer = |n: u64, register: u64| area::TIMERS + 0x10 + n * 0x40 + register;
    p.put(cpu(0, TASK), 0);
    p.put(timer(1, 0x20), 2 << 16 | 0x11);
    // 1000 of 40 ns.
    p.put(timer(1, 0x10), 1000);
    p.machine.step(Ns(10_000)).unwrap();
    assert_eq!((p.get(timer(1, 0)), p.up(0, output::ORDINARY)), (750, false));
    p.machine.step(Ns(40_000)).unwrap();
    assert_eq!((p.get(timer(1, 0)), p.get(cpu(0, TAKE))), (STOPPED | 1000, 0x11));
    p.put(cpu(0, END), 0);
    p.machine.step(Ns(80_000)).unwrap();
    assert_eq!((p.get(timer(1, 0)), p.get(cpu(0, TAKE))), (1000, 0x11));
    p.put(timer(1, 0x10), STOPPED | 5);
    assert_eq!(p.slot.holds().1[1], None);
    // One of nothing does not count, and a short one leaves time for others.
    p.put(timer(2, 0x10), 0);
    assert_eq!(p.slot.holds().1[2], None);
    p.put(timer(3, 0x10), 1);
    assert_eq!(p.slot.holds().1[3], Some(Ns(80_000 + LEAST)));
}

#[test]
fn how_many_processors() {
    for (model, processors) in [(Model::Freescale20, 0), (Model::Freescale42, 33), (Model::KeyLargo, 2)] {
        assert!(Openpic::new(Setup { model, processors }).is_err(), "{model:?} {processors}");
    }
    let last = One::new(Setup { processors: 32, ..NEW });
    last.put(source(0) + 0x10, u32::MAX);
    last.put(source(0), BY_LEVEL | 1 << 16);
    last.put(cpu(31, TASK), 0);
    last.line(0, true);
    assert!(last.up(31, output::ORDINARY));
}
