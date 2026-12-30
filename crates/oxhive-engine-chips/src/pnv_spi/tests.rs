// Own
use super::*;
use std::sync::{Arc, Mutex};

#[test]
fn it_keeps_the_laws() {
    trial::laws::<PnvSpi>(&());
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<PnvSpi>(&(), &[include_str!("states/1.hex")]);
}

struct Drive(Arc<Mutex<Vec<u8>>>);
impl Outside for Drive {
    fn ask(&mut self, _: Token, what: Request) -> Option<Answer> {
        let mut disk = self.0.lock().unwrap();
        Some(match what {
            Request::Read { at, len } => disk.get(at as usize..(at + u64::from(len)) as usize).map_or(Answer::Failed, |b| Answer::Bytes(b.into())),
            Request::Write { at, bytes } => {
                disk[at as usize..][..bytes.len()].copy_from_slice(&bytes);
                Answer::Done
            }
            other => panic!("{other:?}"),
        })
    }
    fn forget(&mut self, _: Token) {}
    fn tell(&mut self, _: Tell) {}
}

struct Bus {
    machine: Arc<Machine>,
    door: Door,
}
fn bus(memory: Option<Arc<Mutex<Vec<u8>>>>) -> Bus {
    let machine = Machine::new(Setup { memory: oxhive_engine_base::Memory::default(), held: true, nobody_in_ports: 0, nobody: 0 });
    let slot = machine.add("spi", Made::of::<PnvSpi>(()).unwrap()).unwrap();
    machine.place(&slot, 0, Some((Space::MEMORY, 0)));
    let has = memory.is_some();
    if let Some(disk) = memory {
        machine.set_outside(&slot, |_| Box::new(Drive(disk)));
    }
    machine.message(&slot, PUTS, 0, has.into());
    machine.reset_all(Reset::On);
    let door = machine.door();
    Bus { machine, door }
}
impl Bus {
    fn set(&mut self, n: u64, value: u64) {
        self.door.write(Space::MEMORY, n * 8, &value.to_be_bytes());
    }
    fn get(&mut self, n: u64) -> u64 {
        let mut b = [0; 8];
        self.door.read(Space::MEMORY, n * 8, &mut b);
        u64::from_be_bytes(b)
    }
    /// A sequence with what it sends, from a controller that had nothing.
    fn does(&mut self, orders: u64, send: u64) {
        self.set(register::ORDERS, orders);
        self.set(register::SEND, send);
    }
}
const FULL: u64 = bit(0);
const IS_STOPPED: u64 = 1 << 48 | 1 << 36;

#[test]
fn a_memory_is_written_and_read() {
    let mut b = bus(None);
    // Without correction.
    b.set(register::CLOCK, bit(30));
    b.does(0x1131_1000_0000_0000, 6 << 56);
    assert_eq!(b.get(register::STATE) & !(0xf << 32), IS_STOPPED);
    // Its state, by a second part that goes with the first one.
    b.does(0x1131_4110_0000_0000, 5 << 56);
    assert_ne!(b.get(register::STATE) & FULL, 0);
    assert_eq!(b.get(register::RECEIVED) & 0xff, 2);
    assert_eq!(b.get(register::STATE) & FULL, 0);
    b.does(0x1138_1000_0000_0000, 0x0200_0100_dead_beef);
    b.does(0x1134_4410_0000_0000, 0x0300_0100_0000_0000);
    assert_eq!(b.get(register::RECEIVED) & 0xffff_ffff, 0xdead_beef);
}

#[test]
fn what_a_drive_has_comes_first_and_what_changes_goes_to_it() {
    let mut bytes = vec![0; MEMORY];
    bytes[0x7_0123] = 0x5a;
    let disk = Arc::new(Mutex::new(bytes));
    let mut b = bus(Some(disk.clone()));
    b.set(register::CLOCK, bit(30));
    b.does(0x1134_4110_0000_0000, 0x0307_0123 << 32);
    assert_eq!(b.get(register::RECEIVED) & 0xff, 0x5a);
    b.does(0x1131_1000_0000_0000, 6 << 56);
    b.does(0x1135_1000_0000_0000, 0x0207_0123_a500_0000);
    assert_eq!(disk.lock().unwrap()[0x7_0122..0x7_0125], [0, 0xa5, 0]);
}

#[test]
fn it_waits_for_what_is_to_be_sent_and_for_room() {
    let mut b = bus(None);
    b.set(register::CLOCK, bit(30));
    // The second first part has nothing to send yet.
    b.does(0x1131_3110_0000_0000, 5 << 56);
    let state = b.get(register::STATE);
    assert_eq!((state >> 48 & 0xff, state >> 36 & 0xfff, state >> 32 & 0xf), (u64::from(sequence::DOES), u64::from(shifter::WAITS), 2));
    b.set(register::SEND, 0);
    assert_eq!(b.get(register::STATE) >> 48 & 0xff, u64::from(sequence::STOPPED));
    // Two that receive: the next one waits until somebody takes the first.
    b.does(0x1131_4141_1000_0000, 5 << 56);
    assert_eq!(b.get(register::STATE) >> 48 & 0xff, u64::from(sequence::DOES));
    b.get(register::RECEIVED);
    assert_eq!(b.get(register::STATE) >> 48 & 0xff, u64::from(sequence::STOPPED));
}

#[test]
fn wrong_sequences_stop_and_none_has_no_end() {
    let mut b = bus(None);
    for orders in [0x3100_0000_0000_0000, 0x1141_0000_0000_0000] {
        b.does(orders, 0);
        assert_eq!(b.get(register::STATE) & (bit(35) | IS_STOPPED), bit(35) | IS_STOPPED, "{orders:#x}");
    }
    // One loop in another, both with the greatest number of turns: 65535 times and more.
    b.set(register::COUNTS, 0xffff << 24);
    b.does(0x11c0_c0c0_f1e1_0000, 0);
    assert_eq!(b.get(register::STATE) & (bit(35) | IS_STOPPED), bit(35) | IS_STOPPED);
    // To an order that is not there.
    b.does(0x11ef_0000_0000_0000, 0);
    assert_eq!(b.get(register::STATE) & IS_STOPPED, IS_STOPPED);
}

#[test]
fn it_begins_again_by_its_clock() {
    let mut b = bus(None);
    b.set(register::EXPECTED, 7);
    b.set(register::CLOCK, 5 << 36);
    assert_eq!(b.get(register::EXPECTED), 7);
    b.set(register::CLOCK, 10 << 36);
    assert_eq!((b.get(register::EXPECTED), b.get(register::CLOCK), b.get(register::STATE)), (0, CLOCK, IS_STOPPED));
    assert_eq!(b.get(0x1f), u64::MAX);
    // A reset leaves the registers as they were.
    b.set(register::EXPECTED, 7);
    b.machine.reset_all(Reset::On);
    assert_eq!(b.get(register::EXPECTED), 7);
}
