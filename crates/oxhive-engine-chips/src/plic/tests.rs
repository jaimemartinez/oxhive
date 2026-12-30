// Own
use super::*;
use std::sync::Arc;

fn setup(harts: &str) -> PlicSetup {
    Plic::setup(&Options(vec![("hart-config".into(), harts.into())])).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Plic>(&setup("MS,MS"));
    trial::laws::<Plic>(&PlicSetup { sources: 33, priorities: u32::MAX, ..setup("M,MS") });
    trial::laws::<Plic>(&PlicSetup { sources: 1, priorities: 0, ..setup("M") });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Plic>(&PlicSetup { sources: 32, ..setup("MS") }, &[include_str!("states/1.hex")]);
}

const AT: u64 = 0xc00_0000;
struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(harts: &str) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("plic", Made::of::<Plic>(setup(harts)).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn get(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn set(&mut self, at: u64, value: u32) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn line(&self, n: u16, high: bool) {
        self.machine.set_line(&self.slot, n, high);
    }
    fn high(&self) -> Vec<usize> {
        self.slot.holds().0.iter().enumerate().filter(|(_, h)| **h).map(|(n, _)| n).collect()
    }
}
const fn enable(context: u64, word: u64) -> u64 {
    0x2000 + 0x80 * context + 4 * word
}
const fn threshold(context: u64) -> u64 {
    0x20_0000 + 0x1000 * context
}
const fn claim(context: u64) -> u64 {
    threshold(context) + 4
}

#[test]
fn who_is_asked_and_what_is_taken() {
    let mut c = chip("MS,MS");
    for (n, priority) in [(5, 3), (40, 7), (41, 7), (95, 9)] {
        c.set(4 * n, priority);
    }
    assert_eq!((c.get(4 * 40), c.get(4 * 95)), (7, 1));
    for n in [5, 41, 40] {
        c.line(n, true);
    }
    assert_eq!((c.get(0x1000), c.get(0x1004), c.high()), (1 << 5, 3 << 8, vec![]));
    // The supervisor of the second processor, that is the fourth context; its line goes after those of machine.
    c.set(enable(3, 0), 1 << 5);
    c.set(enable(3, 1), 3 << 8);
    assert_eq!(c.high(), [3]);
    c.set(threshold(3), 7);
    assert_eq!((c.high(), c.get(claim(3))), (vec![], 0));
    c.set(threshold(3), 3);
    assert_eq!([c.get(claim(3)), c.get(claim(3)), c.get(claim(3))], [40, 41, 0]);
    assert_eq!((c.high(), c.get(0x1004)), (vec![], 0));
    c.set(threshold(3), 0xff);
    assert_eq!(c.get(threshold(3)), 7);
    // What waits cannot be written.
    c.set(0x1004, u32::MAX);
    assert_eq!(c.get(0x1004), 0);
}

#[test]
fn one_that_is_claimed_waits_for_its_end() {
    let mut c = chip("MS");
    c.set(4 * 7, 1);
    c.set(enable(0, 0), 1 << 7);
    c.line(7, true);
    assert_eq!((c.high(), c.get(claim(0)), c.high()), (vec![0], 7, vec![]));
    c.line(7, false);
    c.line(7, true);
    assert_eq!((c.get(0x1000), c.high()), (1 << 7, vec![]));
    // Numbers of nobody, of another one and of a context that does not have it.
    for (at, n) in [(claim(0), 0), (claim(0), 96), (claim(0), u32::MAX), (claim(0), 8), (claim(1), 7)] {
        c.set(at, n);
        assert_eq!(c.high(), [], "{n}");
    }
    c.set(claim(0), 7);
    assert_eq!(c.high(), [0]);
}

/// Different on purpose. The original loses it.
#[test]
fn a_line_that_is_still_high_asks_again() {
    let mut c = chip("MS");
    c.set(4 * 7, 1);
    c.set(enable(1, 0), 1 << 7);
    c.line(7, true);
    assert_eq!((c.get(claim(1)), c.get(0x1000)), (7, 0));
    c.set(claim(1), 7);
    assert_eq!((c.high(), c.get(claim(1))), (vec![1], 7));
    c.line(7, false);
    c.set(claim(1), 7);
    assert_eq!((c.high(), c.get(claim(1))), (vec![], 0));
}

#[test]
fn the_ends_of_its_registers() {
    let mut c = chip("MS,MS");
    // Input 0 is of nobody, 95 is the last one and 96 is not there; nor is a fifth context.
    for at in [0, 4 * 96, 0x1000 + 12, enable(0, 3), enable(4, 0), threshold(4), claim(4), threshold(0) + 8, 0x5f_fffc] {
        c.set(at, u32::MAX);
        assert_eq!(c.get(at), 0, "{at:#x}");
    }
    c.set(enable(0, 0), u32::MAX);
    c.set(enable(3, 2), u32::MAX);
    c.set(4 * 95, 1);
    assert_eq!((c.get(enable(0, 0)), c.get(enable(3, 2)), c.get(4 * 95)), (!1, u32::MAX, 1));
    c.line(0, true);
    assert_eq!(c.get(0x1000), 0);
    // No other size.
    let mut b = [1; 2];
    c.door.read(Space::MEMORY, AT + enable(0, 0), &mut b);
    assert_eq!(b, [0; 2]);
}

#[test]
fn how_its_processors_are_said() {
    use Mode::*;
    assert_eq!(PlicSetup::contexts("M,MS"), Ok((2, vec![(0, Machine), (1, Machine), (1, Supervisor)])));
    assert!(PlicSetup::contexts("MX").is_err());
    let no = |s: PlicSetup| assert!(Plic::new(s).is_err());
    no(PlicSetup { sources: 0, ..setup("M") });
    no(PlicSetup { sources: 1025, ..setup("M") });
    no(PlicSetup { size: 0x20_0004, ..setup("M") });
    no(PlicSetup { enable_step: 8, ..setup("M") });
    no(PlicSetup { context_at: 0x1000, ..setup("M") });
    assert!(Plic::new(PlicSetup { size: 0x20_0008, ..setup("M") }).is_ok());
}
