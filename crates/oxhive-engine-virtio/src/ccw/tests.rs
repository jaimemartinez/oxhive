// Own
use super::*;
use crate::agree::{features, status};
use crate::balloon::Balloon;
use crate::blk::Blk;
use crate::net::Net;
use crate::rng::{self, Rng};
use crate::serial::Serial;
use crate::testing::{Drive, End, MEMORY};
use oxhive_engine_base::{Door, Machine, Made, Part, trial};
use oxhive_engine_ccw::css::{self, Id, SHARED, SPACE};
use oxhive_engine_ccw::subchannel::{order as does, reg};
use oxhive_engine_ccw::words::{ccw, channel, device, orb, pmcw};
use oxhive_engine_ccw::{Css, Seat};
use std::sync::{Arc, Mutex};

const PROGRAM: u32 = 0x1000;
const DATA: u32 = 0x2000;
const TABLE: u64 = 0x10000;
const GOOD: (u8, u8) = (device::CHANNEL_END | device::END, 0);
const REFUSED: (u8, u8) = (device::CHECK, 0);
const WRONG: (u8, u8) = (0, channel::PROGRAM);

fn seat() -> Seat {
    Seat { id: Id::new(0, 0).unwrap(), number: 0 }
}
fn made(most_revision: u8) -> (Seat, Setup<rng::Setup>) {
    (seat(), Setup { most_revision, common: Common::default(), device: rng::Setup::default() })
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Ccw<VirtioCcw<Rng>>>(&made(2));
    trial::laws::<Ccw<VirtioCcw<Rng>>>(&made(0));
}
#[test]
fn states_of_before_are_read() {
    trial::old_states::<Ccw<VirtioCcw<Rng>>>(&made(2), &[include_str!("1.hex")]);
}
#[test]
fn their_names() {
    let names = [Ccw::<VirtioCcw<Blk>>::kind_name(), Ccw::<VirtioCcw<Net>>::kind_name(), Ccw::<VirtioCcw<Balloon>>::kind_name(), Ccw::<VirtioCcw<Rng>>::kind_name(), Ccw::<VirtioCcw<Serial>>::kind_name()];
    assert_eq!(names, ["virtio-blk-ccw", "virtio-net-ccw", "virtio-balloon-ccw", "virtio-rng-ccw", "virtio-serial-ccw"]);
}
trait Named {
    fn kind_name() -> &'static str;
}
impl<D: oxhive_engine_base::Device> Named for D {
    fn kind_name() -> &'static str {
        D::NAME
    }
}

struct Bench {
    machine: Arc<Machine>,
    door: Door,
    memory: Memory,
}
impl Bench {
    fn new(most_revision: u8) -> Bench {
        let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0 });
        let css = machine.add("css", Made::of::<Css>(()).unwrap()).unwrap();
        machine.place(&css, 0, Some((SPACE, SHARED)));
        let slot = machine.add("rng", Made::of::<Ccw<VirtioCcw<Rng>>>(made(most_revision)).unwrap()).unwrap();
        machine.join(&slot, 0, &css, 0);
        let end = End { drive: Arc::new(Mutex::new(Drive { bytes: vec![0x5a; 1 << 16], ..Drive::default() })), memory: memory.clone() };
        machine.set_outside(&slot, |_| Box::new(end));
        machine.reset_all(Reset::On);
        let mut b = Bench { door: machine.door(), machine, memory };
        b.turn(true);
        b
    }
    fn put(&mut self, at: u64, bytes: &[u8]) {
        self.door.write(SPACE, css::at(seat().id) + at, bytes);
    }
    fn order(&mut self, what: u32) -> u8 {
        self.put(reg::ORDER, &what.to_be_bytes());
        let mut b = [0; 4];
        self.door.read(SPACE, css::at(seat().id) + reg::ORDER, &mut b);
        b[3]
    }
    fn turn(&mut self, on: bool) {
        assert_eq!(self.order(does::STORE), 0);
        self.put(4, &if on { pmcw::ENABLED } else { 0 }.to_be_bytes());
        assert_eq!(self.order(does::MODIFY), 0);
    }
    /// One order with these bytes: what the device and the channel say of it.
    fn does(&mut self, code: u8, data: &[u8]) -> (u8, u8) {
        self.memory.write(DATA.into(), data).unwrap();
        self.runs(code, 0, data.len() as u16)
    }
    fn runs(&mut self, code: u8, marks: u8, count: u16) -> (u8, u8) {
        self.memory.write(PROGRAM.into(), &[&[code, marks][..], &count.to_be_bytes(), &DATA.to_be_bytes()].concat()).unwrap();
        self.put(4, &(0xff00 | orb::FORM_1).to_be_bytes());
        self.put(8, &PROGRAM.to_be_bytes());
        assert_eq!(self.order(does::START), 0);
        self.seen().expect("it did not end")
    }
    fn seen(&mut self) -> Option<(u8, u8)> {
        let there = self.order(does::TEST) == 0;
        let mut b = [0; 4];
        self.door.read(SPACE, css::at(seat().id) + 8, &mut b);
        there.then_some((b[0], b[1]))
    }
    fn data<const N: usize>(&self) -> [u8; N] {
        let mut b = [0; N];
        self.memory.read(DATA.into(), &mut b).unwrap();
        b
    }
    fn features(&mut self, which: u8) -> u32 {
        assert_eq!(self.does(order::READ_FEATURES, &[0, 0, 0, 0, which]), GOOD);
        u32::from_le_bytes(self.data())
    }
    fn revision(&mut self, n: u16) -> (u8, u8) {
        self.does(order::REVISION, &[n.to_be_bytes(), [0; 2]].concat())
    }
    fn adapter(&mut self) -> bool {
        let mut b = [0; 8];
        self.door.read(SPACE, SHARED + 8 * 3, &mut b);
        b[0] == 0x80
    }
    /// Until the driver is ready, with the queue in `TABLE`, and one buffer of 64 bytes in it.
    fn ready(&mut self) {
        assert_eq!(self.revision(2), GOOD);
        assert_eq!(self.does(order::WRITE_STATUS, &[3]), GOOD);
        assert_eq!(self.does(order::WRITE_FEATURES, &[1, 0, 0, 0, 1]), GOOD);
        assert_eq!(self.does(order::WRITE_STATUS, &[3 | status::FEATURES_OK]), GOOD);
        let at = |n: u64| (TABLE + n * 0x1000).to_be_bytes();
        assert_eq!(self.does(order::SET_QUEUE, &[&at(0)[..], &[0, 0, 0, 0, 0, 0, 0, 8], &at(1), &at(2)].concat()), GOOD);
        let m = &self.memory;
        m.write(TABLE, &[&0x20000u64.to_le_bytes()[..], &64u32.to_le_bytes(), &2u16.to_le_bytes(), &[0; 2]].concat()).unwrap();
        m.store_u16(TABLE + 0x1002, 1).unwrap();
    }
    fn go(&mut self) {
        assert_eq!(self.does(order::WRITE_STATUS, &[7 | status::FEATURES_OK]), GOOD);
        self.put(reg::BELL, &0u64.to_be_bytes());
        assert_eq!(self.memory.load_u16(TABLE + 0x2002), Ok(1));
        assert_eq!(self.memory.load_u8(0x20000 + 63), Ok(0x5a));
    }
}

#[test]
fn the_revision_is_the_first_order() {
    let mut b = Bench::new(2);
    assert_eq!(b.revision(3), REFUSED);
    assert_eq!(b.does(order::REVISION, &[0, 1, 0, 1, 0]), REFUSED);
    assert_eq!((b.revision(1), b.revision(1)), (GOOD, REFUSED));
    assert_eq!(b.features(1) & 1, 1);
    // The status is only read from 2 on.
    assert_eq!(b.does(order::READ_STATUS, &[0]), REFUSED);
    b.turn(false);
    b.turn(true);
    assert_eq!(b.revision(2), GOOD);
    assert_eq!(b.does(order::READ_STATUS, &[0xee]), GOOD);
    assert_eq!(b.data(), [0]);
    // Whoever says nothing is of before.
    let mut b = Bench::new(2);
    assert_eq!((b.features(1), b.revision(1)), (0, REFUSED));
    // And one that has only the old one.
    let mut b = Bench::new(0);
    assert_eq!((b.revision(1), b.revision(0), b.features(1)), (REFUSED, GOOD, 0));
}

#[test]
fn the_length_of_each_order() {
    for (code, len) in [
        (order::REVISION, 4),
        (order::SET_QUEUE, 32),
        (order::READ_FEATURES, 5),
        (order::WRITE_FEATURES, 5),
        (order::WRITE_STATUS, 1),
        (order::READ_STATUS, 1),
        (order::QUEUE_SIZE, 4),
        (order::INDICATORS, 8),
        (order::CONFIG_INDICATORS, 8),
        (order::ADAPTER, 25),
    ] {
        let mut b = Bench::new(2);
        if code != order::REVISION {
            assert_eq!(b.revision(2), GOOD);
        }
        b.memory.write(DATA.into(), &[0; 64]).unwrap();
        let wants = [WRONG, WRONG, WRONG, GOOD, GOOD];
        for ((marks, n), wants) in [(0, len - 1), (0, len + 1), (ccw::ANY_LENGTH, len - 1), (ccw::ANY_LENGTH, len + 1), (0, len)].into_iter().zip(wants) {
            // The revision only once, and no order without bytes.
            if n == 0 || code == order::REVISION && marks == 0 && n == len {
                continue;
            }
            assert_eq!(b.runs(code, marks, n), wants, "{code:#x} of {n} with {marks:#x}");
        }
    }
}

#[test]
fn it_tells_by_the_bits_of_an_adapter() {
    let mut b = Bench::new(2);
    b.ready();
    let area = |class: u8| [&0x3000u64.to_be_bytes()[..], &0x3100u64.to_be_bytes(), &13u64.to_be_bytes(), &[class]].concat();
    assert_eq!(b.does(order::ADAPTER, &area(8)), REFUSED);
    assert_eq!(b.does(order::ADAPTER, &area(3)), GOOD);
    assert_eq!(b.does(order::INDICATORS, &0x3200u64.to_be_bytes()), REFUSED);
    b.go();
    assert_eq!((b.memory.load_u8(0x3101), b.memory.load_u8(0x3000)), (Ok(4), Ok(1)));
    assert_eq!((b.adapter(), b.adapter(), b.seen()), (true, false, None));
    // Its byte is still there: nobody is told again.
    b.memory.store_u16(TABLE + 0x1002, 2).unwrap();
    b.put(reg::BELL, &0u64.to_be_bytes());
    assert_eq!((b.memory.load_u16(TABLE + 0x2002), b.adapter()), (Ok(2), false));
    // After a reset it says nothing, and the other way can be chosen.
    assert_eq!(b.runs(order::RESET, ccw::ANY_LENGTH, 1), GOOD);
    assert_eq!(b.does(order::INDICATORS, &0x3200u64.to_be_bytes()), GOOD);
}

#[test]
fn it_tells_by_its_own_bits() {
    let mut b = Bench::new(2);
    b.ready();
    assert_eq!(b.does(order::INDICATORS, &0x3200u64.to_be_bytes()), GOOD);
    b.go();
    assert_eq!((b.memory.load_u8(0x3207), b.adapter()), (Ok(1), false));
    assert_eq!(b.seen(), Some((0, 0)));
    // Nowhere is no place, and one that is no memory hurts nobody.
    for at in [0, u64::MAX - 2, 1 << 40] {
        let mut b = Bench::new(2);
        b.ready();
        assert_eq!(b.does(order::INDICATORS, &at.to_be_bytes()), GOOD);
        b.go();
        assert_eq!(b.seen(), None, "{at:#x}");
    }
}

#[test]
fn a_queue_that_cannot_be_is_refused() {
    let mut b = Bench::new(2);
    assert_eq!(b.revision(1), GOOD);
    let queue = |n: u16, size: u16| [&TABLE.to_be_bytes()[..], &[0; 4], &n.to_be_bytes(), &size.to_be_bytes(), &TABLE.to_be_bytes(), &TABLE.to_be_bytes()].concat();
    assert_eq!(b.does(order::QUEUE_SIZE, &[0, 0, 0, 0]), GOOD);
    assert_eq!(b.data(), [0, 0, 0, 8]);
    assert_eq!(b.does(order::QUEUE_SIZE, &[0, 1, 0, 0]), REFUSED);
    for (n, size, wants) in [(1, 8, REFUSED), (0xffff, 8, REFUSED), (0, 9, REFUSED), (0, 0xffff, REFUSED), (0, 0, REFUSED), (0, 8, GOOD)] {
        assert_eq!(b.does(order::SET_QUEUE, &queue(n, size)), wants, "{n} {size}");
    }
    // The old one: its place and its size are not to be chosen.
    let mut b = Bench::new(0);
    let old = |at: u64, align: u32, n: u16, size: u16| [&at.to_be_bytes()[..], &align.to_be_bytes(), &n.to_be_bytes(), &size.to_be_bytes()].concat();
    for (order, wants) in [
        (old(TABLE, 4096, 0, 8), GOOD),
        (old(0, 0, 0, 0), GOOD),
        (old(TABLE, 4096, 0, 7), REFUSED),
        (old(TABLE, 64, 0, 8), REFUSED),
        (old(TABLE + 8, 4096, 0, 8), REFUSED),
        (old(TABLE, 4096, 1, 8), REFUSED),
    ] {
        assert_eq!(b.does(order::SET_QUEUE, &order), wants);
    }
}

#[test]
fn a_status_that_is_not_taken_is_refused() {
    let mut b = Bench::new(2);
    assert_eq!(b.revision(1), GOOD);
    // Without the feature of 1.0.
    assert_eq!(b.does(order::WRITE_STATUS, &[3 | status::FEATURES_OK]), REFUSED);
    assert_eq!(b.does(order::WRITE_FEATURES, &[(features::VERSION_1 >> 32) as u8, 0, 0, 0, 1]), GOOD);
    assert_eq!(b.does(order::WRITE_STATUS, &[3 | status::FEATURES_OK]), GOOD);
    assert_eq!(b.does(order::WRITE_STATUS, &[0]), GOOD);
}

#[test]
fn it_goes_on_in_another_machine() {
    let mut b = Bench::new(2);
    b.ready();
    assert_eq!(b.does(order::INDICATORS, &0x3200u64.to_be_bytes()), GOOD);
    let state = b.machine.take();
    let mut new = Bench::new(2);
    // The same memory, as its bytes.
    for at in [TABLE, TABLE + 0x1000] {
        let mut page = [0; 64];
        b.memory.read(at, &mut page).unwrap();
        new.memory.write(at, &page).unwrap();
    }
    new.machine.put(&state).unwrap();
    new.go();
    assert_eq!((new.memory.load_u8(0x3207), new.seen()), (Ok(1), Some((0, 0))));
}
