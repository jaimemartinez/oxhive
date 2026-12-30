// Own
use super::*;
use oxhive_engine_base::{Answer, Back, Door, Input, Machine, Made, Memory, Outside, Part, Slot, Token, trial};
use oxhive_engine_pci::{Bus, Link};
use std::sync::{Arc, Mutex};

const OUT: u32 = 1 << 19;
const IN: u32 = 2 << 19;
const SETUP: u32 = 0;
const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const AT: u64 = 0xe000_0000;
const AREA: u32 = 0x1000;
/// An end.
const QUEUE: u32 = 0x2000;
const BLOCKS: u32 = 0x3000;
const BUFFER: u32 = 0x4000;

fn setup() -> (Seat, Setup) {
    (SEAT, <Ohci>::setup(&Options::default()).unwrap())
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Ohci>>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Ohci>>(&setup(), &[include_str!("states/1.hex")]);
}

#[derive(Clone, Default)]
struct Eyes(Arc<Mutex<Vec<Token>>>);
impl Outside for Eyes {
    fn ask(&mut self, token: Token, _: oxhive_engine_base::Request) -> Option<Answer> {
        self.0.lock().unwrap().push(token);
        None
    }
}
struct Driver {
    machine: Arc<Machine>,
    door: Door,
    memory: Memory,
    device: Arc<Slot>,
    eyes: Eyes,
    back: Back,
}
impl Driver {
    fn new() -> Driver {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 16, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let host = machine.add("host", Made::of::<Pci<Ohci>>(setup()).unwrap()).unwrap();
        let device = machine.add("device", crate::tablet::KIND.make(&Options::default()).unwrap()).unwrap();
        let eyes = Eyes::default();
        let mut back = None;
        machine.set_outside(&device, |b| {
            back = Some(b);
            Box::new(eyes.clone())
        });
        wire::plug(&machine, &host, 0, &device).unwrap();
        machine.reset_all(Reset::On);
        let mut d = Driver { door: machine.door(), machine, memory, device, eyes, back: back.unwrap() };
        for (at, value) in [(0x10, AT as u32), (4, 6)] {
            d.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &u32::to_le_bytes(value));
        }
        assert_eq!(d.read(0x54), port::POWER | port::CONNECTED | port::CONNECT_CHANGE);
        d.out(0x54, port::RESET | port::CONNECT_CHANGE);
        assert_eq!(d.read(0x54), port::POWER | port::CONNECTED | port::ENABLED | port::RESET_CHANGE);
        d.out(0x54, port::RESET_CHANGE);
        d.out(0x18, AREA);
        d.out(0xc, u32::MAX);
        d.out(0x10, sts::MASTER | sts::DONE | sts::LOST);
        d.out(4, ctl::RUNS | ctl::CONTROL | ctl::PERIODIC | ctl::TIMED);
        d
    }
    fn read(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Bus::ROOT.memory(), AT + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn out(&mut self, at: u64, value: u32) {
        self.door.write(Bus::ROOT.memory(), AT + at, &value.to_le_bytes());
    }
    fn put(&self, at: u32, word: u32) {
        self.memory.write(at.into(), &word.to_le_bytes()).unwrap();
    }
    fn get(&self, at: u32) -> u32 {
        let mut b = [0; 4];
        self.memory.read(at.into(), &mut b).unwrap();
        u32::from_le_bytes(b)
    }
    fn step(&mut self, frames: u64) {
        self.machine.step(self.machine.clock.now().after(frames * FRAME)).unwrap();
    }
    /// Transfers one after another: which way each one goes, how many bytes, and from where.
    fn lists(&self, address: u32, end: u32, all: &[(u32, u32, u32)]) {
        for (n, (way, len, buffer)) in all.iter().enumerate() {
            let at = BLOCKS + 16 * n as u32;
            self.put(at, 15 << 28 | way | 1 << 18);
            self.put(at + 4, if *len == 0 { 0 } else { *buffer });
            self.put(at + 8, at + 16);
            self.put(at + 12, if *len == 0 { 0 } else { buffer + len - 1 });
        }
        self.put(QUEUE, 64 << 16 | end << 7 | address);
        self.put(QUEUE + 4, BLOCKS + 16 * all.len() as u32);
        self.put(QUEUE + 8, BLOCKS);
        self.put(QUEUE + 12, 0);
    }
    fn request(&mut self, address: u32, bytes: [u8; 8], len: u32) {
        self.memory.write(BUFFER.into(), &bytes).unwrap();
        let mut all = vec![(SETUP, 8, BUFFER)];
        if len != 0 {
            all.push((IN, len, BUFFER + 16));
        }
        all.push((if len == 0 { IN } else { OUT }, 0, 0));
        self.lists(address, 0, &all);
        self.out(0x20, QUEUE);
        self.out(8, 2);
        self.step(3);
        assert_eq!((self.get(QUEUE + 8) & !2, self.read(0xc) & sts::DONE), (BLOCKS + 16 * all.len() as u32, sts::DONE));
        // The last one that was done is the first of those that the guest is given.
        assert_eq!(self.get(AREA + 0x84) & !1, BLOCKS + 16 * (all.len() as u32 - 1));
        assert_eq!(self.get(BLOCKS) >> 28, 0);
        self.out(0xc, sts::DONE);
        assert_eq!(self.read(8), 0);
    }
    /// For the end of the tablet, in the list of each frame.
    fn listen(&self, address: u32) {
        self.lists(address, 1, &[(IN, 8, BUFFER)]);
        for n in 0..32 {
            self.put(AREA + 4 * n, QUEUE);
        }
    }
    fn does(&mut self, what: &[Input]) {
        let token = self.eyes.0.lock().unwrap().pop().expect("it asked for what the person does");
        self.back.answer(token, Answer::Input(what.into()));
    }
}

#[test]
fn a_tablet_is_found_and_read() {
    let mut d = Driver::new();
    d.request(0, [0x80, 6, 0, 1, 0, 0, 18, 0], 18);
    assert_eq!((d.get(BUFFER + 16), d.get(BUFFER + 24)), (0x0100_0112, 0x0001_0627));
    d.request(0, [0, 5, 7, 0, 0, 0, 0, 0], 0);
    d.request(7, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.listen(7);
    d.step(100);
    assert_eq!((d.get(BLOCKS) >> 28, d.get(QUEUE + 8)), (15, BLOCKS));
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(3);
    // 6 bytes of the 8 came, and its next packet is of the other kind.
    assert_eq!((d.get(BLOCKS) >> 28, d.get(BLOCKS + 4), d.get(QUEUE + 8)), (0, BUFFER + 6, (BLOCKS + 16) | 2));
    assert_eq!((d.get(BUFFER), d.read(0xc) & sts::DONE), (0xff12_3400, sts::DONE));
    let before = d.read(0x3c);
    d.step(403);
    assert_eq!(d.read(0x3c) - before, 403);
}

#[test]
fn nothing_goes_to_memory_that_the_guest_took_back() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.listen(0);
    d.step(3);
    // The end is put aside.
    d.put(QUEUE, d.get(QUEUE) | 1 << 14);
    d.put(BUFFER, 0x5555_5555);
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(50);
    assert_eq!(d.get(BUFFER), 0x5555_5555);
    // The device left: with nothing under way its transfers stay as they were.
    d.listen(0);
    let device = d.device.clone();
    d.machine.remove(&device);
    d.step(5);
    assert_eq!(d.get(QUEUE + 8), BLOCKS);
    assert_eq!(d.read(0x54), port::POWER | port::CONNECT_CHANGE | port::ENABLE_CHANGE);
    assert_eq!(d.read(0xc) & (sts::HUB | sts::LOST), sts::HUB);
}

#[test]
fn an_end_that_is_of_the_other_kind() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    let frame = d.read(0x3c);
    // The guest takes the end of the tablet for one that goes by the clock.
    d.put(BLOCKS, (15 << 28) | (frame + 2));
    d.put(BLOCKS + 4, BUFFER);
    d.put(BLOCKS + 8, BLOCKS + 32);
    d.put(BLOCKS + 12, BUFFER + 7);
    d.put(BLOCKS + 16, 0xe000);
    d.put(QUEUE, 64 << 16 | 1 << 15 | 2 << 11 | 1 << 7);
    d.put(QUEUE + 4, BLOCKS + 32);
    d.put(QUEUE + 8, BLOCKS);
    for n in 0..32 {
        d.put(AREA + 4 * n, QUEUE);
    }
    d.step(12);
    assert_eq!((d.get(BLOCKS) >> 28, d.get(BLOCKS + 16) & 0xffff, d.get(QUEUE + 8) & !3), (0, 0x4000, BLOCKS + 32));
}

#[test]
fn lists_that_are_wrong() {
    // A list that goes round, a transfer that ends before it begins, and one that is nowhere.
    let wrong: [fn(&Driver); 3] = [|d| d.put(QUEUE + 12, QUEUE), |d| d.put(BLOCKS + 12, BUFFER - 1 + 0x10), |d| d.put(QUEUE + 8, 0)];
    for (n, wrong) in wrong.into_iter().enumerate() {
        let mut d = Driver::new();
        d.listen(9);
        d.put(BLOCKS + 4, BUFFER + 0x20);
        d.put(BLOCKS + 12, BUFFER + 0x27);
        wrong(&d);
        d.step(12);
        assert_eq!(d.read(0xc) & sts::LOST, sts::LOST, "{n}");
        assert_eq!(d.machine.next_due(), None);
        // It is as new after the guest begins it again.
        d.out(8, 1);
        assert_eq!((d.read(8), d.read(4), d.read(0xc)), (0, ctl::SLEEPS, 0));
    }
}
