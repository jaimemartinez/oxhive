// Own
use super::*;
use std::sync::Arc;

const ONE: ImsicSetup = ImsicSetup { hart: 0, machine: true, pages: 1, numbers: 255 };
const GUESTS: ImsicSetup = ImsicSetup { hart: 3, machine: false, pages: 3, numbers: 127 };

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Imsic>(&ONE);
    trial::laws::<Imsic>(&GUESTS);
    trial::laws::<Imsic>(&ImsicSetup { numbers: 63, ..ONE });
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Imsic>(&ONE, &[include_str!("states/1.hex")]);
}

const FILES: Space = Space(4);
struct Chip {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
}
fn chip(setup: ImsicSetup) -> Chip {
    let machine = Machine::new(Setup { memory: Memory::default(), held: true, nobody_in_ports: 0xff, nobody: 0 });
    let slot = machine.add("imsic", Made::of::<Imsic>(setup).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0x2800_0000)));
    machine.place(&slot, 1, Some((FILES, 0)));
    machine.reset_all(Reset::On);
    Chip { door: machine.door(), machine, slot }
}
impl Chip {
    fn send(&mut self, page: u64, number: u32) {
        self.door.write(Space::MEMORY, 0x2800_0000 + 0x1000 * page, &number.to_le_bytes());
    }
    fn get(&mut self, file: u64, register: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(FILES, file << files::FILE | register << files::REGISTER, &mut b);
        u64::from_le_bytes(b)
    }
    fn set(&mut self, file: u64, does: u64, register: u64, value: u64) {
        self.door.write(FILES, file << files::FILE | does | register << files::REGISTER, &value.to_le_bytes());
    }
    fn take(&mut self, file: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(FILES, file << files::FILE | files::TAKE, &mut b);
        u64::from_le_bytes(b)
    }
    fn high(&self, n: usize) -> bool {
        self.slot.holds().0.get(n).copied().unwrap_or(false)
    }
}

#[test]
fn a_message_comes_and_is_taken() {
    let mut c = chip(ONE);
    c.set(0, 0, files::ENABLED, u64::MAX);
    c.set(0, 0, files::DELIVERY, 1);
    for n in [0, 9, 5, 200, 256, u32::MAX] {
        c.send(0, n);
    }
    assert_eq!((c.get(0, files::PENDING), c.get(0, files::ENABLED), c.high(0)), (1 << 9 | 1 << 5, !1, true));
    assert_eq!([c.take(0), c.get(0, 0), c.take(0), c.take(0)], [5 << 16 | 5, 9 << 16 | 9, 9 << 16 | 9, 0]);
    assert!(!c.high(0));
    // The other one was not on. Register 0x86 is the seventh word of 32 bits.
    assert_eq!(c.get(0, files::PENDING + 6), 1 << 8);
    c.set(0, files::SET, files::ENABLED + 6, 1 << 8);
    assert!(c.high(0));
    c.set(0, 0, files::DELIVERY, 0);
    assert_eq!((c.high(0), c.get(0, 0)), (false, 200 << 16 | 200));
    // What is read in memory is always 0, and the place for the highest byte first does nothing.
    let mut b = [1; 4];
    c.door.write(Space::MEMORY, 0x2800_0004, &7u32.to_le_bytes());
    c.door.read(Space::MEMORY, 0x2800_0000, &mut b);
    assert_eq!((b, c.get(0, files::PENDING)), ([0; 4], 0));
}

#[test]
fn from_which_number_on_it_is_quiet() {
    let mut c = chip(ONE);
    c.set(0, 0, files::ENABLED, u64::MAX);
    c.set(0, 0, files::DELIVERY, 1);
    c.send(0, 5);
    c.set(0, 0, files::THRESHOLD, 5);
    assert_eq!((c.high(0), c.get(0, 0), c.get(0, files::THRESHOLD)), (false, 0, 5));
    c.set(0, 0, files::THRESHOLD, 6);
    assert_eq!((c.high(0), c.get(0, 0)), (true, 5 << 16 | 5));
    c.set(0, 0, files::THRESHOLD, 0);
    assert!(c.high(0));
}

#[test]
fn bits_go_on_and_off_by_themselves() {
    let mut c = chip(ONE);
    c.set(0, files::SET, files::PENDING, 0b1110);
    c.set(0, files::CLEAR, files::PENDING, 0b0100);
    assert_eq!(c.get(0, files::PENDING), 0b1010);
    // In words of 32 bits, as a processor of 32 has them.
    c.door.write(FILES, (files::PENDING + 1) << files::REGISTER, &1u32.to_le_bytes());
    assert_eq!(c.get(0, files::PENDING), 1 << 32 | 0b1010);
    // Past the last word there is nothing.
    c.set(0, 0, files::PENDING + 7, u64::MAX);
    assert_eq!((c.get(0, files::PENDING + 7), c.get(0, files::PENDING + 8)), (0xffff_ffff, 0));
}

#[test]
fn each_guest_has_its_own() {
    let mut c = chip(GUESTS);
    for file in 0..3 {
        c.set(file, 0, files::ENABLED, u64::MAX);
        c.set(file, 0, files::DELIVERY, 1);
    }
    c.send(1, 4);
    c.machine.message(&c.slot, MESSAGES, 0x2000, 127);
    c.machine.message(&c.slot, MESSAGES, 0x2004, 3);
    c.machine.message(&c.slot, MESSAGES, 0x3000, 3);
    c.machine.message(&c.slot, MESSAGES, 0x2000, 128);
    assert_eq!([c.high(0), c.high(1), c.high(2)], [false, true, false]);
    c.set(2, 0, files::ENABLED + 2, u64::MAX);
    assert_eq!((c.take(2), c.take(1), c.take(0)), (127 << 16 | 127, 4 << 16 | 4, 0));
}

#[test]
fn what_does_not_fit_is_refused() {
    let no = |s: ImsicSetup| assert!(Imsic::new(s).is_err(), "{s:?}");
    assert!(Imsic::new(ImsicSetup { numbers: 2047, pages: 64, ..GUESTS }).is_ok());
    no(ImsicSetup { numbers: 2111, ..ONE });
    no(ImsicSetup { numbers: 64, ..ONE });
    no(ImsicSetup { numbers: 0, ..ONE });
    no(ImsicSetup { pages: 2, ..ONE });
    no(ImsicSetup { pages: 65, ..GUESTS });
    no(ImsicSetup { pages: 0, ..GUESTS });
}
