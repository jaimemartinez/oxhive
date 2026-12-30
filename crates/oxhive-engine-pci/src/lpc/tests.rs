// Own
use super::*;
use crate::{Bus, Link};
use oxhive_engine_base::{Answer, Door, Machine, Made, Memory, Outside, Request, Sink, Slot, Space, Token, trial};
use std::sync::{Arc, Mutex};

const NEW: Setup = Setup { smm: true, quick: true, slow: true, watchdog: true, never: false, decodes: 1, to_disk: 2 };
const SEAT: Seat = Seat { multifunction: true, link: Link::Root, ..Seat::new(Bus::ROOT, 0x1f, 0) };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Lpc>>(&(SEAT, NEW));
    trial::laws::<Pci<Lpc>>(&(SEAT, Setup { smm: false, quick: false, ..NEW }));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Lpc>>(&(SEAT, NEW), &[include_str!("states/1.hex"), include_str!("states/2.hex"), include_str!("states/3.hex")]);
}

#[derive(Default)]
struct Ends {
    high: Mutex<u32>,
    said: Mutex<Vec<(u16, u64)>>,
}
/// In `said`, for the watchdog.
const BITE: u16 = 99;
struct Hears(Arc<Ends>);
impl Outside for Hears {
    fn ask(&mut self, _: Token, _: Request) -> Option<Answer> {
        None
    }
    fn tell(&mut self, what: Tell) {
        if matches!(what, Tell::Watchdog) {
            self.0.said.lock().unwrap().push((BITE, 0));
        }
    }
}
impl Sink for Ends {
    fn line(&self, line: u16, high: bool) {
        let mut all = self.high.lock().unwrap();
        *all = *all & !(1 << line) | u32::from(high) << line;
    }
    fn message(&self, line: u16, at: u64, _: u64) -> bool {
        self.said.lock().unwrap().push((line, at));
        true
    }
}

struct Bench {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    ends: Arc<Ends>,
}

fn bench() -> Bench {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("lpc", Made::of::<Pci<Lpc>>((SEAT, NEW)).unwrap()).unwrap();
    let ends = Arc::new(Ends::default());
    for n in 0..=SUSPEND {
        machine.join_sink(&slot, n, ends.clone(), n);
    }
    machine.set_outside(&slot, |_| Box::new(Hears(ends.clone())));
    machine.reset(&slot, Reset::On);
    Bench { door: machine.door(), machine, slot, ends }
}

impl Bench {
    fn get(&mut self, space: Space, at: u64, bytes: usize) -> u64 {
        let mut b = [0; 8];
        self.door.read(space, at, &mut b[..bytes]);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, space: Space, at: u64, bytes: usize, value: u64) {
        self.door.write(space, at, &value.to_le_bytes()[..bytes]);
    }
    fn set_config(&mut self, at: usize, bytes: usize, value: u64) {
        self.set(Bus::ROOT.config(), 0x1f << 15 | at as u64, bytes, value);
    }
    fn config(&mut self, at: usize, bytes: usize) -> u64 {
        self.get(Bus::ROOT.config(), 0x1f << 15 | at as u64, bytes)
    }
    fn high(&self) -> u32 {
        *self.ends.high.lock().unwrap()
    }
    fn pin(&self, device: u16, pin: u16, high: bool) {
        self.machine.set_line(&self.slot, device * 4 + pin, high);
    }
    /// Its registers of power at 0x600.
    fn on(&mut self) {
        self.set_config(BASE, 4, 0x601);
        self.set_config(ACPI, 1, 0x80);
    }
    fn step(&self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn said(&self) -> Vec<(u16, u64)> {
        std::mem::take(&mut *self.ends.said.lock().unwrap())
    }
}

#[test]
fn what_it_is() {
    let mut b = bench();
    assert_eq!((b.config(0, 4), b.config(8, 4), b.config(0xe, 1)), (0x2918_8086, 0x0601_0002, 0x80));
    assert_eq!((b.config(BASE, 4), b.config(0x60, 4), b.config(0x68, 4), b.config(DECODES, 1)), (1, 0x8080_8080, 0x8080_8080, 1));
    b.set_config(BASE, 4, u32::MAX.into());
    assert_eq!(b.config(BASE, 4), 0xff87);
}

#[test]
fn to_which_interrupt_each_pin_goes() {
    let mut b = bench();
    // Pin A of device 2 is PIRQ G; of 31, by its register, PIRQ A.
    b.pin(2, 0, true);
    assert_eq!(b.high(), 1 << 22);
    b.pin(31, 0, true);
    assert_eq!(b.high(), 1 << 22 | 1 << 16);
    b.pin(2, 0, false);
    b.set_config(0x60, 1, 10);
    assert_eq!(b.high(), 1 << 16 | 1 << 10);
    b.set_config(RCBA, 4, 0xfed1_c001);
    assert_eq!(b.get(Bus::ROOT.memory(), 0xfed1_c000 + 0x3140, 2), 0x3210);
    b.set(Bus::ROOT.memory(), 0xfed1_c000 + 0x3140, 2, 0x3215);
    assert_eq!(b.high(), 1 << 21);
    // One of the slow chips and one of the bus in the same.
    b.set_config(0x60 + 8 + 1, 1, 4);
    b.machine.set_line(&b.slot, ISA + 4, true);
    assert_eq!(b.high(), 1 << 21 | 1 << 4);
    b.pin(31, 0, false);
    assert_eq!(b.high(), 1 << 4);
    b.machine.set_line(&b.slot, ISA + 4, false);
    b.pin(31, 0, true);
    // An odd one stops nothing.
    b.set_config(0x60, 4, u32::MAX.into());
    b.pin(31, 0, false);
    assert_eq!(b.high(), 0);
}

#[test]
fn the_clock_and_its_event() {
    let mut b = bench();
    b.on();
    assert_eq!(b.get(Space::PORTS, 0x608, 4), 0);
    b.step(Ns::SECOND);
    assert_eq!(b.get(Space::PORTS, 0x608, 4), 3_579_545);
    // Its event is on from the reset until it is cleared, and then its highest bit changes after 2.34 seconds.
    assert_eq!(b.get(Space::PORTS, 0x600, 2), 1);
    b.set(Space::PORTS, 0x602, 2, 1);
    assert_eq!(b.high(), 1 << 9);
    b.set(Space::PORTS, 0x600, 2, 1);
    assert_eq!(b.high(), 0);
    b.step(Ns::SECOND * 3 / 2);
    assert_eq!((b.high(), b.get(Space::PORTS, 0x600, 2)), (1 << 9, 1));
    b.set(Space::PORTS, 0x600, 2, 1);
    assert_eq!((b.high(), b.get(Space::PORTS, 0x600, 2)), (0, 0));
    b.step(Ns::SECOND * 5 / 2);
    assert_eq!(b.high(), 1 << 9);
    // Its interrupt goes where the guest says, and a place that does not exist changes nothing.
    b.set_config(ACPI, 1, 0x84);
    assert_eq!(b.high(), 1 << 20);
    b.set_config(ACPI, 1, 0x87);
    assert_eq!(b.high(), 1 << 20);
}

#[test]
fn the_button_and_what_is_plugged() {
    let mut b = bench();
    b.on();
    let press = |b: &Bench| {
        b.machine.set_line(&b.slot, BUTTON, true);
        b.machine.set_line(&b.slot, BUTTON, false);
    };
    b.set(Space::PORTS, 0x600, 2, 1);
    press(&b);
    assert_eq!(b.get(Space::PORTS, 0x600, 2), 0);
    b.set(Space::PORTS, 0x602, 2, 0x100);
    press(&b);
    assert_eq!((b.get(Space::PORTS, 0x600, 2), b.high()), (0x100, 1 << 9));
    b.set(Space::PORTS, 0x600, 2, 0x100);
    b.machine.set_line(&b.slot, EVENT + 1, true);
    assert_eq!((b.get(Space::PORTS, 0x620, 1), b.high()), (2, 0));
    b.set(Space::PORTS, 0x628, 1, 2);
    assert_eq!(b.high(), 1 << 9);
    b.set(Space::PORTS, 0x620, 1, 2);
    assert_eq!((b.get(Space::PORTS, 0x620, 1), b.high()), (0, 0));
}

#[test]
fn smi() {
    let mut b = bench();
    b.on();
    b.set(Space::PORTS, 0xb2, 1, 7);
    assert_eq!((b.said(), b.get(Space::PORTS, 0xb2, 1)), (vec![], 7));
    b.set(Space::PORTS, 0x630, 4, E_COMMAND.into());
    b.set(Space::PORTS, 0xb2, 1, 7);
    assert_eq!(b.said(), vec![(SMI_LINE, SMI_WRITER)]);
    b.machine.message(&b.slot, AGREED, 3, 0);
    b.set(Space::PORTS, 0xb2, 1, 7);
    assert_eq!(b.said(), vec![(SMI_LINE, SMI_ALL)]);
    b.set(Space::PORTS, 0xb2, 1, 2);
    assert_eq!((b.said(), b.get(Space::PORTS, 0x604, 2)), (vec![], 1));
    b.set(Space::PORTS, 0xb2, 1, 3);
    assert_eq!(b.get(Space::PORTS, 0x604, 2), 0);
    b.set(Space::PORTS, 0x630, 4, E_QUICK.into());
    b.step(1_500_000);
    assert_eq!((b.said(), b.get(Space::PORTS, 0x634, 4)), (vec![(SMI_LINE, SMI_FIRST)], E_QUICK.into()));
    // Its lowest bit can be closed.
    b.set(Space::PORTS, 0x630, 4, 1);
    b.set_config(PMCON, 1, 0x10);
    b.set(Space::PORTS, 0x630, 4, 0);
    b.set_config(PMCON, 1, 0);
    assert_eq!((b.get(Space::PORTS, 0x630, 4), b.config(PMCON, 1)), (1, 0x10));
}

#[test]
fn sleep_and_restart() {
    let mut b = bench();
    b.on();
    b.set(Space::PORTS, 0x604, 2, 0x2401);
    assert_eq!((b.said(), b.get(Space::PORTS, 0x604, 2)), (vec![(SUSPEND, 0)], 0x0401));
    b.set(Space::PORTS, 0xcf9, 1, 0x0a);
    assert_eq!(b.get(Space::PORTS, 0xcf9, 1), 0x0a);
}

/// As a Linux sets it: 30 seconds are 25 of its counts, twice. It reads back what it wrote, and refuses the watchdog if it is another number.
#[test]
fn the_time_of_the_watchdog_is_read_back() {
    const TCO: u64 = 0x660;
    const COUNT: u64 = 600_000_000;
    let mut b = bench();
    b.on();
    b.set_config(RCBA, 4, 0xfed1_c001);
    b.set(Bus::ROOT.memory(), 0xfed1_c000 + GCS as u64, 4, 0);
    for time in [25, 50, 2, 0x3ff] {
        let before = b.get(Space::PORTS, TCO + 0x12, 2);
        b.set(Space::PORTS, TCO + 0x12, 2, before & 0xfc00 | time);
        assert_eq!(b.get(Space::PORTS, TCO + 0x12, 2), time);
    }
    b.set(Space::PORTS, TCO + 0x12, 2, 25);
    b.set(Space::PORTS, TCO, 2, 1);
    b.step(50 * COUNT - 1);
    assert_eq!(b.said(), vec![]);
    b.step(1);
    assert_eq!(b.said(), vec![(BITE, 0)]);
}

#[test]
fn the_watchdog() {
    const TCO: u64 = 0x660;
    const COUNT: u64 = 600_000_000;
    let mut b = bench();
    b.on();
    let mut all = Vec::new();
    for n in (0..32).step_by(2) {
        all.push(b.get(Space::PORTS, TCO + n, 2));
    }
    assert_eq!(all, [0, 0, 0, 0, 0, 8, 0, 0, 3, 4, 0, 0, 0, 0, 0, 0]);
    // Nobody has started it.
    b.step(100 * COUNT);
    assert_eq!((b.said(), b.get(Space::PORTS, TCO + 4, 4)), (vec![], 0));
    b.set(Space::PORTS, TCO, 2, 1);
    for left in (1..=4).rev() {
        assert_eq!(b.get(Space::PORTS, TCO, 2), left);
        b.step(COUNT);
    }
    // The first, without an SMI; and the second does not bite until it is let.
    assert_eq!((b.said(), b.get(Space::PORTS, TCO + 4, 4), b.get(Space::PORTS, TCO, 2)), (vec![], 8, 4));
    b.set(Space::PORTS, 0x630, 4, E_WATCHDOG.into());
    b.step(4 * COUNT);
    assert_eq!((b.said(), b.get(Space::PORTS, TCO + 4, 4)), (vec![(SMI_LINE, SMI_FIRST)], 0x0006_0008));
    b.set(Space::PORTS, TCO + 4, 4, 0x0006_0008);
    assert_eq!(b.get(Space::PORTS, TCO + 4, 4), 0);
    // Both in one step.
    b.set_config(RCBA, 4, 0xfed1_c001);
    b.set(Bus::ROOT.memory(), 0xfed1_c000 + GCS as u64, 4, 0);
    b.set(Space::PORTS, TCO + 0x12, 2, 0xffff);
    b.set(Space::PORTS, TCO, 2, 0);
    assert_eq!(b.get(Space::PORTS, TCO, 2), 0x3ff);
    b.step(2 * 0x3ff * COUNT);
    assert_eq!((b.said(), b.get(Space::PORTS, TCO, 2)), (vec![(SMI_LINE, SMI_FIRST), (BITE, 0)], 0));
    b.step(5000 * COUNT);
    assert_eq!(b.said(), vec![]);
    // A load between them makes it begin again, and halted it does not count.
    b.set(Space::PORTS, TCO + 0x12, 2, 2);
    b.set(Space::PORTS, TCO, 2, 0);
    b.step(3 * COUNT);
    b.set(Space::PORTS, TCO, 2, 0);
    b.step(COUNT);
    b.set(Space::PORTS, TCO + 8, 2, 0x0800);
    b.step(9 * COUNT);
    assert_eq!(b.said(), vec![(SMI_LINE, SMI_FIRST)]);
    // Its lock closes its SMI, and only a reset opens it.
    b.set(Space::PORTS, TCO + 8, 2, 0x1800);
    b.set(Space::PORTS, TCO + 8, 2, 0x0800);
    b.set(Space::PORTS, 0x630, 4, 0);
    assert_eq!((b.get(Space::PORTS, TCO + 8, 2), b.get(Space::PORTS, 0x630, 4)), (0x1800, E_WATCHDOG.into()));
    b.set(Space::PORTS, TCO + 2, 1, 5);
    b.set(Space::PORTS, TCO + 3, 1, 6);
    assert_eq!((b.said(), b.get(Space::PORTS, TCO + 2, 2), b.get(Space::PORTS, TCO + 4, 2) & 6), (vec![(SMI_LINE, SMI_FIRST)], 0x0605, 6));
    b.machine.reset(&b.slot, Reset::On);
    b.on();
    assert_eq!((b.get(Space::PORTS, TCO + 8, 2), b.get(Space::PORTS, 0x630, 4)), (0, 0));
}
