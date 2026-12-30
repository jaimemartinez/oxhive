// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Hpet>(&Setup::default());
    trial::laws::<Hpet>(&Setup { timers: 32, messages: true, lines: 0xff_0104 });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Hpet>(&Setup::default(), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Seen(Mutex<Vec<u16>>);
impl Sink for Seen {
    fn line(&self, line: u16, high: bool) {
        if high {
            self.0.lock().unwrap().push(line);
        }
    }
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    ups: Arc<Seen>,
    sent: Arc<Mutex<Vec<(u64, u32)>>>,
}

const AT: u64 = 0xfed0_0000;
const LEVEL: u64 = 2;
const ON: u64 = 4;
const PERIODIC: u64 = 8;
const SET: u64 = 0x40;
const OF_32: u64 = 0x100;

fn chip() -> Chip {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("hpet", Made::of::<Hpet>(Setup { messages: true, ..Setup::default() }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, AT)));
    let ups = Arc::new(Seen::default());
    machine.watch_out(&slot, 0, LINES + 1, ups.clone());
    let sent = Arc::new(Mutex::new(Vec::new()));
    let to = sent.clone();
    machine.set_signals(Arc::new(move |at, data| to.lock().unwrap().push((at, data))));
    machine.reset(&slot, Reset::On);
    Chip { door: machine.door(), machine, slot, ups, sent }
}

impl Chip {
    fn set(&mut self, at: u64, value: u64) {
        self.door.write(Space::MEMORY, AT + at, &value.to_le_bytes());
    }
    fn get(&mut self, at: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(Space::MEMORY, AT + at, &mut b);
        u64::from_le_bytes(b)
    }
    fn timer(&mut self, n: u64, config: u64, comparator: u64) {
        self.set(0x100 + 0x20 * n, config);
        self.set(0x108 + 0x20 * n, comparator);
    }
    fn to(&self, counts: u64) {
        self.machine.step(Ns(counts * COUNT)).unwrap();
    }
    fn ups(&self) -> Vec<u16> {
        std::mem::take(&mut self.ups.0.lock().unwrap())
    }
    fn due(&self) -> Option<u64> {
        self.machine.next_due().map(|at| at.0 / COUNT)
    }
}

#[test]
fn its_registers() {
    let mut c = chip();
    assert_eq!((c.get(0), c.get(0x100), c.get(0x108), c.get(0x160)), (0x0098_9680_8086_a201, 0x4_0000_8030, u64::MAX, 0));
    c.set(0x100, u64::MAX);
    assert_eq!(c.get(0x100), 0x4_0000_ff7e | 0x30);
    // By halves, and nothing narrower.
    c.door.write(Space::MEMORY, AT + 0x114, &7u32.to_le_bytes());
    c.door.write(Space::MEMORY, AT + 0x110, &[9]);
    let mut b = [1; 4];
    c.door.read(Space::MEMORY, AT + 4, &mut b);
    assert_eq!((c.get(0x110), u32::from_le_bytes(b)), (7 << 32, 10_000_000));
    // The counter is written while it is off.
    c.set(0xf0, 100);
    c.set(0x10, 1);
    c.set(0xf0, 5);
    c.to(50);
    assert_eq!(c.get(0xf0), 150);
    c.set(0x10, 0);
    c.to(90);
    assert_eq!((c.get(0xf0), c.due()), (150, None));
}

#[test]
fn once_of_edge() {
    let mut c = chip();
    c.timer(0, ON | 5 << 9, 1000);
    c.set(0x10, 1);
    assert_eq!(c.due(), Some(1000));
    c.to(999);
    assert_eq!(c.ups(), []);
    c.to(5000);
    assert_eq!((c.ups(), c.due(), c.get(0x20)), (vec![5], None, 0));
    // Behind the counter, at once.
    c.set(0x108, 10);
    c.to(5000);
    assert_eq!(c.ups(), [5]);
    // By message.
    c.set(0x110, 0xfee0_0000 << 32 | 0x31);
    c.set(0x108, 6000);
    c.set(0x100, ON | 1 << 14);
    c.to(6000);
    assert_eq!((c.ups(), c.sent.lock().unwrap().as_slice()), (vec![], &[(0xfee0_0000, 0x31)][..]));
}

#[test]
fn a_minute_of_periods_is_a_minute() {
    let mut c = chip();
    c.set(0x10, 1);
    c.timer(0, ON | PERIODIC | SET | 2 << 9, 100_003);
    c.set(0x108, 100_003);
    // Once, when it was turned on without a comparator.
    assert_eq!(c.ups(), [2]);
    for n in 1..=777 {
        c.to(60 * 100_000_000 * n / 777);
    }
    assert_eq!(c.ups().len() as u64, 60 * 100_000_000 / 100_003);
    assert_eq!(c.get(0x108), (60 * 100_000_000 / 100_003 + 1) * 100_003);
}

#[test]
fn of_level_it_waits_to_be_seen() {
    let mut c = chip();
    c.set(0x10, 1);
    c.timer(1, LEVEL | ON | PERIODIC | SET | 9 << 9, 10_000);
    c.to(10_000);
    assert_eq!((c.ups(), c.due()), (vec![9], None), "more of them would change nothing");
    c.to(35_000);
    assert_eq!(c.get(0x20), 2);
    c.set(0x20, 2);
    assert_eq!((c.slot.holds().0[9], c.due()), (false, Some(40_000)));
    // Without interrupts it is noted all the same, and it wakes nobody.
    c.set(0x120, LEVEL | PERIODIC | 9 << 9);
    assert_eq!(c.due(), None);
    c.to(95_000);
    assert_eq!((c.get(0x20), c.get(0x128), c.ups()), (2, 100_000, vec![]));
    c.set(0x120, LEVEL | ON | PERIODIC | 9 << 9);
    assert_eq!(c.ups(), [9]);
    c.set(0x10, 0);
    assert!(!c.slot.holds().0[9]);
}

#[test]
fn of_32_bits_it_goes_off_at_the_turn_too() {
    let mut c = chip();
    c.set(0xf0, 0xffff_ff00);
    c.set(0x10, 1);
    c.timer(0, ON | OF_32 | 3 << 9, 0x7_0000_0050);
    assert_eq!((c.get(0x108), c.due()), (0x50, Some(0x100)));
    c.to(0x100);
    assert_eq!((c.ups(), c.due()), (vec![3], Some(0x150)));
    c.to(0x150);
    assert_eq!((c.ups(), c.due()), (vec![3], None));
}

#[test]
fn in_the_place_of_the_others() {
    let mut c = chip();
    let line = |c: &Chip, n, high| c.machine.set_line(&c.slot, n, high);
    line(&c, 0, true);
    line(&c, 1, true);
    assert_eq!(c.ups(), [0, 8]);
    c.timer(0, ON | 7 << 9, 100);
    c.timer(1, ON, 200);
    c.set(0x10, 3);
    assert_eq!((c.ups(), c.slot.holds().0[0], c.slot.holds().0[8]), (vec![REPLACES], false, false));
    line(&c, 0, false);
    line(&c, 0, true);
    assert_eq!(c.ups(), []);
    c.to(300);
    assert_eq!(c.ups(), [0, 8]);
    c.set(0x10, 1);
    assert_eq!(c.ups(), [0, 8]);
}

#[test]
fn one_whose_time_has_passed_goes_off_at_once() {
    let mut c = chip();
    c.set(0x10, 1);
    c.to(100_000);
    c.timer(1, LEVEL | 21 << 9, 1000);
    assert_eq!((c.ups(), c.get(0x20)), (vec![], 2));
    c.set(0x120, LEVEL | ON | 21 << 9);
    assert_eq!((c.ups(), c.slot.holds().0[21]), (vec![21], true));
    c.set(0x120, ON | 21 << 9);
    assert_eq!((c.ups(), c.slot.holds().0[21], c.get(0x20), c.due()), (vec![21], false, 0, None));
    // All ones is behind too, and what goes off is once.
    c.set(0x100, ON | 20 << 9);
    assert_eq!((c.ups(), c.due()), (vec![20], None));
}
