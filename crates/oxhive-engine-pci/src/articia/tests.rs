// Own
use super::*;
use crate::{Bus, Link, sample};
use std::sync::Arc;

const fn seat(function: u8) -> Seat {
    Seat { link: Link::Pci, zero: true, multifunction: true, ..Seat::new(Bus::ROOT, 0, function) }
}
const fn setup(mib: u64) -> super::Setup {
    super::Setup { memory: mib << 20 }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Articia>>(&(seat(0), setup(1024)));
    trial::laws::<Pci<Articia>>(&(seat(1), setup(0)));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Articia>>(&(seat(0), setup(512)), &[include_str!("states/1.hex")]);
}

fn machine(mib: u64) -> (Arc<Machine>, Arc<Slot>) {
    let machine = Machine::new(oxhive_engine_base::Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("bridge", Made::of::<Pci<Articia>>((seat(0), setup(mib))).unwrap()).unwrap();
    machine.add("second", Made::of::<Pci<Articia>>((seat(1), setup(0))).unwrap()).unwrap();
    machine.add("card", Made::of::<Pci<sample::Sample>>((Seat { devfn: 8 << 3, ..seat(0) }, sample::Setup { messages: 1 })).unwrap()).unwrap();
    machine.reset_all(Reset::On);
    (machine, slot)
}
fn read(d: &mut Door, at: u64) -> u32 {
    let mut b = [0; 4];
    d.read(Space::MEMORY, at, &mut b);
    u32::from_le_bytes(b)
}
fn write(d: &mut Door, at: u64, value: u32) {
    d.write(Space::MEMORY, at, &value.to_le_bytes());
}

#[test]
fn the_configuration_and_what_is_around_it() {
    let (machine, _) = machine(512);
    let mut d = machine.door();
    let mut get = |address: u32| {
        write(&mut d, CONFIG[0], address);
        read(&mut d, CONFIG[1])
    };
    assert_eq!([0x8000_0000, 0x8000_0100, 0x8000_4000, 0x8000_4800, 0].map(&mut get), [0x0660_10cc, 0x0661_10cc, 0x10ff_1af4, !0, !0]);
    assert_eq!([0xfec0_0000, 0xfee0_0000, 0xfeff_fffc].map(|at| read(&mut d, at)), [!0; 3]);
}

#[test]
fn where_the_pins_go() {
    let (machine, slot) = machine(512);
    for (device, pin, wire) in [(6, 0, 3), (6, 2, 3), (7, 0, 0), (7, 2, 2), (8, 0, 0), (9, 1, 2), (11, 1, 0)] {
        machine.set_line(&slot, device * 4 + pin, true);
        let wanted: Vec<bool> = (0..4).map(|n| n == wire).collect();
        assert_eq!(slot.holds().0[..4], wanted, "{device} {pin}");
        machine.set_line(&slot, device * 4 + pin, false);
    }
}

/// The bus moved by hand, as a firmware does it.
struct Hand(Door);
impl Hand {
    /// Both let go or low.
    fn wires(&mut self, clock: bool, data: bool) {
        self.0.write(Space::PORTS, 0x1038 + 2, &[u8::from(!clock) << 1 | u8::from(!data)]);
    }
    fn bit(&mut self, data: bool) -> bool {
        self.wires(false, data);
        self.wires(true, data);
        let mut b = [0];
        self.0.read(Space::PORTS, 0x1038, &mut b);
        self.wires(false, data);
        b[0] & 1 != 0
    }
    fn start(&mut self) {
        self.wires(false, true);
        self.wires(true, true);
        self.wires(true, false);
        self.wires(false, false);
    }
    /// Whether somebody took it.
    fn send(&mut self, byte: u8) -> bool {
        (0..8).rev().for_each(|n| {
            self.bit(byte >> n & 1 != 0);
        });
        !self.bit(true)
    }
    fn get(&mut self) -> u8 {
        let byte = (0..8).fold(0, |all, _| all << 1 | u8::from(self.bit(true)));
        self.bit(true);
        byte
    }
    /// One byte of one of the modules.
    fn byte(&mut self, who: u8, at: u8) -> Option<u8> {
        self.start();
        if !self.send(who << 1) {
            return None;
        }
        self.send(at);
        self.start();
        self.send(who << 1 | 1);
        let got = self.get();
        self.wires(false, false);
        self.wires(true, false);
        self.wires(true, true);
        Some(got)
    }
}

#[test]
fn the_modules_by_the_pins() {
    for (mib, second) in [(512, false), (1024, true)] {
        let (machine, _) = machine(mib);
        let mut d = machine.door();
        let config = |d: &mut Door, at: u32, value: u32| {
            write(d, CONFIG[0], 0x8000_0000 | at);
            write(d, CONFIG[1], value);
        };
        config(&mut d, 0x40, 0x1000);
        let mut b = [0];
        d.read(Space::PORTS, 0x1039, &mut b);
        assert_eq!(b[0], 0xff);
        config(&mut d, 0x44, 0x11);
        let mut hand = Hand(machine.door());
        // With what goes out low, a wire is low when its pin goes out.
        let said = modules(mib << 20).unwrap()[0];
        assert_eq!([2, 3, 5, 31, 63].map(|at| hand.byte(0x51, at)), [2, 3, 5, 31, 63].map(|at| Some(said[at as usize])));
        assert_eq!((hand.byte(0x52, 2), hand.byte(0x50, 2)), (second.then_some(4), None));
        // It moves only when it is said again.
        config(&mut d, 0x40, 0x2000);
        d.read(Space::PORTS, 0x103a, &mut b);
        assert_ne!(b[0], 0xff);
        config(&mut d, 0x44, 0x11);
        d.read(Space::PORTS, 0x103a, &mut b);
        assert_eq!(b[0], 0xff);
    }
}

#[test]
fn the_row_that_the_firmware_wants() {
    // Two banks of 256 MiB: 2^28 bytes, over 8 of width and 4 banks, are 2^23, less the 10 of the column.
    let one = modules(512 << 20).unwrap()[0];
    assert_eq!((one[3], one[31], one[4]), (13, 64, 10));
    assert_eq!((modules(100 << 20), modules(2 << 20), modules(0)), (None, None, None));
}
