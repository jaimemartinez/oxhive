// Own
use super::*;
use crate::{Bus, Link};
use std::sync::{Arc, Mutex};

const SLOT: u64 = 7 << 15;
const fn seat() -> Seat {
    Seat { link: Link::Pci, zero: true, multifunction: true, ..Seat::new(Bus::ROOT, 7, 0) }
}

#[test]
fn it_keeps_the_laws() {
    for which in [Which::Vt82c686b, Which::Vt8231] {
        trial::laws::<Pci<ViaIsa>>(&(seat(), super::Setup { which }));
    }
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<ViaIsa>>(&(seat(), super::Setup { which: Which::Vt8231 }), &[include_str!("states/1.hex")]);
}

#[derive(Default)]
struct Heard(Mutex<u16>);
impl Sink for Heard {
    fn line(&self, tag: u16, high: bool) {
        let mut all = self.0.lock().unwrap();
        *all = if high { *all | 1 << tag } else { *all & !(1 << tag) };
    }
}

struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    heard: Arc<Heard>,
}
impl Chip {
    fn new(which: Which) -> Chip {
        // What nobody has reads 0x11.
        let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0x11, nobody: 0x11 });
        let slot = machine.add("via", Made::of::<Pci<ViaIsa>>((seat(), super::Setup { which })).unwrap()).unwrap();
        let heard = Arc::new(Heard::default());
        for n in 0..16 {
            machine.join_sink(&slot, n, heard.clone(), n);
        }
        machine.reset_all(Reset::On);
        Chip { machine, slot, heard }
    }
    fn config(&self, function: u64, at: u64, value: u8) {
        self.machine.door().write(Bus::ROOT.config(), SLOT | function << 12 | at, &[value]);
    }
    fn chosen(&self, n: u8) -> u8 {
        let mut b = [0];
        let mut d = self.machine.door();
        d.write(Space::PORTS, 0x3f0, &[n]);
        d.read(Space::PORTS, 0x3f1, &mut b);
        b[0]
    }
    fn say(&self, n: u8, value: u8) {
        let mut d = self.machine.door();
        d.write(Space::PORTS, 0x3f0, &[n]);
        d.write(Space::PORTS, 0x3f1, &[value]);
    }
    fn high(&self) -> u16 {
        *self.heard.0.lock().unwrap()
    }
}

#[test]
fn the_registers_of_the_ports_are_closed_at_first() {
    for (which, at, bit, id, on) in [(Which::Vt82c686b, 0x85, 2, 0xe0, (0xe2, 0x0f, 0x1f)), (Which::Vt8231, 0x50, 4, 0xf0, (0xf2, 3, 0x17))] {
        let c = Chip::new(which);
        assert_eq!(c.chosen(id), 0x11);
        c.config(0, at, bit);
        assert_eq!((c.chosen(id), c.chosen(on.0), c.chosen(0), c.chosen(0x20)), (0x3c, on.1, 0, 0));
        c.say(on.0, 0xff);
        c.say(0x20, 0xff);
        assert_eq!((c.chosen(on.0), c.chosen(0x20)), (on.2, 0));
        c.say(id, 0x55);
        assert_eq!(c.chosen(id), if which == Which::Vt82c686b { 0x55 } else { 0x3c });
        c.config(0, at, 0);
        assert_eq!(c.chosen(id), 0x11);
        // All as at first.
        c.machine.reset_all(Reset::Machine);
        c.config(0, at, bit);
        assert_eq!(c.chosen(on.0), on.1);
    }
}

#[test]
fn a_chip_is_seen_where_the_guest_says() {
    let c = Chip::new(Which::Vt82c686b);
    // Something that is in the place of the second serial port: another one of these, by its registers.
    let other = c.machine.add("other", Made::of::<Pci<ViaIsa>>((Seat::new(Bus::ROOT, 9, 0), super::Setup { which: Which::Vt8231 })).unwrap()).unwrap();
    c.machine.reset(&other, Reset::On);
    c.machine.place(&other, SUPER, Some((MOVED, moved::SERIAL[1])));
    let there = |at: u64| {
        let mut b = [0];
        let mut d = c.machine.door();
        d.write(Space::PORTS, at, &[0xf0]);
        d.read(Space::PORTS, at + 1, &mut b);
        b[0]
    };
    assert_eq!((there(0x2f8), there(0x3e8)), (0x3c, 0x11));
    c.config(0, 0x85, 2);
    c.say(0xe8, 0xfa);
    assert_eq!((there(0x2f8), there(0x3e8)), (0x11, 0x3c));
    c.say(0xe2, 7);
    assert_eq!(there(0x3e8), 0x11);
}

#[test]
fn where_the_interrupts_go() {
    let c = Chip::new(Which::Vt82c686b);
    c.machine.set_line(&c.slot, 0, true);
    c.machine.set_line(&c.slot, 3, true);
    // Nowhere yet.
    assert_eq!(c.high(), 0);
    c.config(0, 0x55, 0x90);
    c.config(0, 0x57, 0x90);
    assert_eq!(c.high(), 1 << 9);
    // It is high while any of them is.
    c.machine.set_line(&c.slot, 0, false);
    assert_eq!(c.high(), 1 << 9);
    c.config(0, 0x57, 0xa0);
    assert_eq!(c.high(), 1 << 10);
    c.machine.set_line(&c.slot, 3, false);
    assert_eq!(c.high(), 0);
    // B and C share a register.
    c.config(0, 0x56, 0xb5);
    c.machine.set_line(&c.slot, 1, true);
    c.machine.set_line(&c.slot, 2, true);
    assert_eq!(c.high(), 1 << 5 | 1 << 11);
    // The one of the timer of the cascade is of nobody.
    c.config(0, 0x56, 0x22);
    assert_eq!(c.high(), 0);
}

#[test]
fn the_functions_say_their_number_in_their_configuration() {
    let c = Chip::new(Which::Vt8231);
    let read = |function: u64| {
        let mut b = [0; 4];
        c.machine.door().read(Bus::ROOT.config(), SLOT | function << 12 | 0x3c, &mut b);
        b
    };
    assert_eq!((read(2), read(4), read(5)), ([0, 4, 0, 0], [0; 4], [0, 3, 0, 0]));
    for n in 2..6u16 {
        c.config(u64::from(n), 0x3c, 9);
        assert_eq!(read(n.into())[0], 9);
        c.machine.set_line(&c.slot, FUNCTIONS + n, true);
        assert_eq!(c.high(), 1 << 9);
        // The last one is only for the power; over it there is none.
        c.config(u64::from(n), 0x3c, 15);
        assert_eq!(c.high(), if n == 4 { 1 << 15 } else { 0 });
        for none in [0, 2, 16, 0xff] {
            c.config(u64::from(n), 0x3c, none);
            assert_eq!(c.high(), 0);
        }
        c.machine.set_line(&c.slot, FUNCTIONS + n, false);
    }
}
