// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    for listeners in 0..3 {
        trial::laws::<Pit>(&Setup { listeners });
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pit>(&Setup::default(), &[include_str!("states/1.hex")]);
}

/// How the line moved.
#[derive(Default)]
struct Ups(Mutex<Vec<bool>>);
impl Sink for Ups {
    fn line(&self, _: u16, high: bool) {
        self.0.lock().unwrap().push(high);
    }
}

struct Timer {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    ups: Arc<Ups>,
}

fn timer(listeners: u8) -> Timer {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
    let slot = machine.add("pit", Made::of::<Pit>(Setup { listeners }).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::PORTS, 0x40)));
    machine.place(&slot, PORT_B, Some((Space::PORTS, 0x61)));
    let ups = Arc::new(Ups::default());
    machine.join_sink(&slot, TICK, ups.clone(), 0);
    machine.reset(&slot, Reset::On);
    let t = Timer { door: machine.door(), machine, slot, ups };
    t.ups();
    t
}

impl Timer {
    fn set(&mut self, port: u64, value: u8) {
        self.door.write(Space::PORTS, port, &[value]);
    }
    fn get(&mut self, port: u64) -> u8 {
        let mut b = [0];
        self.door.read(Space::PORTS, port, &mut b);
        b[0]
    }
    fn load(&mut self, n: u8, mode: u8, count: u16) {
        self.set(0x43, n << 6 | 0x30 | mode << 1);
        let [low, high] = count.to_le_bytes();
        self.set(0x40 + u64::from(n), low);
        self.set(0x40 + u64::from(n), high);
    }
    fn count(&mut self, n: u8) -> u16 {
        self.set(0x43, n << 6);
        let port = 0x40 + u64::from(n);
        u16::from_le_bytes([self.get(port), self.get(port)])
    }
    /// How many times it went up since the last time that it was asked.
    fn ups(&self) -> usize {
        self.ups.0.lock().unwrap().drain(..).filter(|high| *high).count()
    }
    fn to(&self, at: u64) {
        assert!(self.machine.step(Ns(at)).unwrap());
    }
}

fn ns(counts: u64) -> u64 {
    (counts * Ns::SECOND).div_ceil(SPEED)
}

#[test]
fn an_hour_of_interrupts_is_an_hour() {
    for mode in [2, 3] {
        let mut t = timer(0);
        t.load(0, mode, 11932);
        t.ups();
        // In steps that fit nothing.
        for n in 1..=1000 {
            t.to(3_600 * Ns::SECOND * n / 1000);
        }
        assert_eq!(t.ups() as u64, 3_600 * SPEED / 11932, "mode {mode}");
    }
}

#[test]
fn it_wakes_once_for_each_interrupt_and_no_more() {
    let mut t = timer(0);
    t.load(0, 2, 11932);
    let before = t.slot.spent().calls[3];
    t.to(ns(11932 * 100));
    assert_eq!(t.slot.spent().calls[3] - before, 100);
    // Once only, and then nothing.
    t.load(0, 0, 1000);
    t.ups();
    let now = t.machine.clock.now();
    assert_eq!(t.machine.next_due(), Some(now.after(ns(1000))));
    t.to(now.0 + Ns::SECOND);
    assert_eq!((t.ups(), t.machine.next_due()), (1, None));
    // A guest that wants more than is sensible.
    t.load(0, 2, 1);
    let before = t.slot.spent().calls[3];
    t.to(t.machine.clock.now().0 + Ns::SECOND);
    assert!(t.slot.spent().calls[3] - before <= Ns::SECOND / LEAST);
}

#[test]
fn nobody_hears_it_and_it_sleeps() {
    let mut t = timer(2);
    t.load(0, 2, 11932);
    t.machine.set_line(&t.slot, 0, true);
    assert!(t.machine.next_due().is_some(), "the other one hears");
    t.machine.set_line(&t.slot, 1, true);
    assert_eq!(t.machine.next_due(), None);
    t.ups();
    t.to(ns(11932 * 10 + 5));
    assert_eq!(t.ups(), 0);
    t.machine.set_line(&t.slot, 1, false);
    assert_eq!((t.ups(), t.machine.next_due()), (0, Some(Ns(ns(11932 * 11)))), "it goes on where it would be");
    // The HPET in its place.
    t.machine.set_line(&t.slot, REPLACED, true);
    assert_eq!(t.machine.next_due(), None);
}

#[test]
fn counts_are_read_whole() {
    let mut t = timer(0);
    t.load(1, 2, 1000);
    assert_eq!(t.count(1), 1000);
    t.to(ns(300));
    t.set(0x43, 0x40);
    t.to(ns(999));
    assert_eq!(u16::from_le_bytes([t.get(0x41), t.get(0x41)]), 700, "as it was when it was held");
    assert_eq!(t.count(1), 1);
    // Its state too, first of all.
    t.set(0x43, 0xc4);
    assert_eq!((t.get(0x41), t.get(0x41), t.get(0x41)), (0x34, 1, 0));
    t.set(0x43, 0x70);
    t.set(0x43, 0xe4);
    assert_eq!(t.get(0x41), 0x70, "it waits for its count");
    t.load(1, 3, 1000);
    let begun = t.machine.clock.now().0;
    t.to(begun + ns(300));
    assert_eq!(t.count(1), 400);
    t.to(begun + ns(600));
    assert_eq!(t.count(1), 800);
    assert_eq!(t.get(0x43), 0);
}

#[test]
fn the_third_one_and_its_gate() {
    let mut t = timer(0);
    assert_eq!(t.get(0x61), 0x30);
    t.set(0x61, 1);
    t.load(2, 0, 11932);
    assert_eq!(t.get(0x61) & 0x21, 1);
    t.to(ns(5000));
    t.set(0x61, 2);
    t.to(ns(50_000));
    assert_eq!((t.get(0x61) & 0x23, t.count(2)), (2, 6932), "with the gate closed it waits");
    t.set(0x61, 1);
    t.to(ns(50_000 + 6930));
    assert_eq!(t.get(0x61) & 0x20, 0);
    t.to(ns(50_000 + 6933));
    assert_eq!(t.get(0x61) & 0x20, 0x20);
    // The mode 1 begins when the gate opens.
    t.set(0x61, 0);
    t.load(2, 1, 100);
    assert_eq!(t.get(0x61) & 0x20, 0x20);
    t.set(0x61, 1);
    assert_eq!(t.get(0x61) & 0x20, 0);
}

#[test]
fn the_loudspeaker_is_told_only_when_it_changes() {
    let mut t = timer(0);
    let told = Arc::new(Mutex::new(Vec::new()));
    let hears = told.clone();
    t.machine.listen(Box::new(move |_, tell| {
        if let Tell::Tone(tone) = tell {
            hears.lock().unwrap().push(*tone);
        }
    }));
    let new = || std::mem::take(&mut *told.lock().unwrap());
    t.load(2, 3, 1193);
    assert_eq!(new(), []);
    t.set(0x61, 3);
    t.set(0x61, 3);
    assert_eq!(new(), [Some(1193)]);
    // Another one without a silence between them, and the longest one.
    t.load(2, 3, 2000);
    t.load(2, 3, 0);
    assert_eq!(new(), [Some(2000), Some(0)]);
    // Without its gate, without its wire, and with a counter that does not repeat by halves.
    for (port, value) in [(0x61, 2), (0x61, 3), (0x61, 1), (0x61, 3), (0x43, 0xb0)] {
        t.set(port, value);
    }
    assert_eq!(new(), [None, Some(0), None, Some(0), None]);
    t.machine.reset(&t.slot, Reset::Machine);
    assert_eq!((new(), t.machine.next_due().is_some()), (vec![None], true));
}
