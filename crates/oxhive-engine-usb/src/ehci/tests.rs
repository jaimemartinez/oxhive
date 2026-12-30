// Own
use super::*;
use oxhive_engine_base::{Answer, Back, Door, Input, Machine, Made, Memory, Outside, Part, Setup as Whole, Slot, Token, trial};
use oxhive_engine_pci::{Bus, Link};
use std::sync::{Arc, Mutex};

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const SEAT_ONE: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 4, 0) };
const AT: u64 = 0xe000_0000;
const LISTS: u32 = 0x1000;
/// The head of the list of the queues, and the queue of the frames.
const HEAD: u32 = 0x2000;
const TIMED: u32 = 0x2100;
const BLOCKS: u32 = 0x3000;
const BUFFER: u32 = 0x4000;
const ACTIVE: u32 = 1 << 7;
const OUT: u32 = 0;
const IN: u32 = 1 << 8;
const SETUP: u32 = 2 << 8;

fn setup() -> (Seat, Setup) {
    (SEAT, <Ehci<0>>::setup(&Options::default()).unwrap())
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Ehci<0>>>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Ehci<0>>>(&setup(), &[include_str!("states/1.hex")]);
}

#[test]
fn how_late_it_may_be() {
    for (text, good) in [("8", true), ("512", true), ("7", false), ("513", false)] {
        assert_eq!(<Ehci<0>>::setup(&Options(vec![("maxframes".into(), text.into())])).is_ok(), good, "{text}");
    }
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
    host: Arc<Slot>,
    device: Arc<Slot>,
    eyes: Eyes,
    back: Back,
}
impl Driver {
    /// The tablet is in the first port.
    fn alone(device: &str) -> Driver {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 16, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(Whole { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let host = machine.add("host", Made::of::<Pci<Ehci<0>>>(setup()).unwrap()).unwrap();
        let options = Options(vec![("usb_version".into(), device.into())]);
        let device = machine.add("device", crate::tablet::KIND.make(&options).unwrap()).unwrap();
        let eyes = Eyes::default();
        let mut back = None;
        machine.set_outside(&device, |b| {
            back = Some(b);
            Box::new(eyes.clone())
        });
        wire::plug(&machine, &host, 0, &device).unwrap();
        Driver { door: machine.door(), machine, memory, host, device, eyes, back: back.unwrap() }
    }
    fn begin(&mut self) {
        self.machine.reset_all(Reset::On);
        for (at, value) in [(0x10, AT as u32), (4, 6)] {
            self.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &u32::to_le_bytes(value));
        }
    }
    fn new() -> Driver {
        let mut d = Driver::alone("2");
        d.begin();
        for n in 0..1024 {
            d.put(LISTS + 4 * n, TIMED | 2);
        }
        d.queue(HEAD, 0, 0, &[]);
        d.queue(TIMED, 0, 0, &[]);
        assert_eq!(d.port(0), port::POWER | port::CONNECTED | port::CONNECT_CHANGE);
        d.out(0x44, port::POWER | port::RESET | port::CONNECT_CHANGE);
        assert_eq!(d.port(0), port::POWER | port::CONNECTED | port::RESET);
        d.out(0x44, port::POWER);
        assert_eq!(d.port(0), port::POWER | port::CONNECTED | port::ENABLED);
        d.out(4, 0x3f);
        d.out(0x14, LISTS);
        d.out(0x18, HEAD);
        d.out(8, sts::DONE | sts::ERROR | sts::PORT | sts::SYSTEM | sts::BELL);
        d.out(0, 0x8_0000 | cmd::RUN | cmd::LIST | cmd::FRAMES);
        d
    }
    fn read(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Bus::ROOT.memory(), AT + 0x20 + at, &mut b);
        u32::from_le_bytes(b)
    }
    fn port(&mut self, n: u64) -> u32 {
        self.read(0x44 + 4 * n)
    }
    fn out(&mut self, at: u64, value: u32) {
        self.door.write(Bus::ROOT.memory(), AT + 0x20 + at, &value.to_le_bytes());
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
    /// A queue with its blocks one after another: what each one is, how many bytes, and from where.
    fn queue(&self, queue: u32, address: u32, end: u32, all: &[(u32, u32, u32)]) {
        for (n, (way, len, buffer)) in all.iter().enumerate() {
            let at = BLOCKS + 64 * n as u32;
            let is_last = n + 1 == all.len();
            self.put(at, if is_last { 1 } else { at + 64 });
            self.put(at + 4, 1);
            self.put(at + 8, len << 16 | if is_last { 1 << 15 } else { 0 } | 3 << 10 | way | ACTIVE);
            self.put(at + 12, *buffer);
            for page in 1..5 {
                self.put(at + 12 + 4 * page, (buffer & !0xfff) + 4096 * page);
            }
        }
        let is_head = queue == HEAD;
        self.put(queue + 24, 0);
        self.put(queue, if is_head { HEAD | 2 } else { 1 });
        self.put(queue + 4, 64 << 16 | u32::from(is_head) << 15 | 2 << 12 | end << 8 | address);
        self.put(queue + 8, 1 << 30);
        self.put(queue + 12, 0);
        self.put(queue + 20, 1);
        self.put(queue + 16, if all.is_empty() { 1 } else { BLOCKS });
    }
    fn request(&mut self, address: u32, bytes: [u8; 8], len: u32) {
        self.memory.write(BUFFER.into(), &bytes).unwrap();
        let mut all = vec![(SETUP, 8, BUFFER)];
        if len != 0 {
            all.push((IN, len, BUFFER + 16));
        }
        all.push((if len == 0 { IN } else { OUT }, 0, 0));
        self.queue(HEAD, address, 0, &all);
        // What it is told of waits for the time that the guest chose.
        self.step(4);
        assert_eq!(self.get(BLOCKS + 64 * (all.len() as u32 - 1) + 8) & (ACTIVE | 0x7f), 0, "the queue is not over");
        assert_eq!(self.read(4) & 0x3f & !sts::TURNED, sts::DONE);
        self.out(4, 0x3f);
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
    assert_eq!((d.get(BUFFER + 16), d.get(BUFFER + 24)), (0x0200_0112, 0x0001_0627));
    d.request(0, [0, 5, 7, 0, 0, 0, 0, 0], 0);
    d.request(7, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.queue(TIMED, 7, 1, &[(IN, 8, BUFFER)]);
    d.step(100);
    assert_ne!(d.get(TIMED + 24) & ACTIVE, 0);
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(4);
    // 6 bytes of the 8 came, and the place where the next one goes says it too.
    assert_eq!((d.get(BLOCKS + 8) >> 16 & 0x7fff, d.get(BLOCKS + 8) & ACTIVE, d.get(TIMED + 28)), (2, 0, BUFFER + 6));
    assert_eq!((d.get(BUFFER), d.read(4) & sts::DONE), (0xff12_3400, sts::DONE));
}

#[test]
fn the_time_of_the_guest_goes_as_it_should() {
    let mut d = Driver::new();
    let before = d.read(0xc);
    d.step(700);
    assert_eq!((d.read(0xc).wrapping_sub(before)) & 0x3fff, 5600);
    // With nothing to look at, nobody is awake.
    d.out(0, 0x8_0000 | cmd::RUN);
    d.step(1);
    assert_eq!(d.machine.next_due(), None);
    let before = d.read(0xc);
    d.step(100);
    assert_eq!((d.read(0xc).wrapping_sub(before)) & 0x3fff, 800);
}

#[test]
fn the_bell_sounds_when_the_device_has_let_go() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    let other = HEAD + 0x40;
    d.queue(other, 0, 1, &[(IN, 8, BUFFER)]);
    d.queue(HEAD, 0, 0, &[]);
    d.put(other, HEAD | 2);
    d.put(HEAD, other | 2);
    d.step(4);
    // The guest takes it out of the list, and rings.
    d.put(HEAD, HEAD | 2);
    d.put(BUFFER, 0x5555_5555);
    d.out(0, 0x8_0000 | cmd::RUN | cmd::LIST | cmd::FRAMES | cmd::BELL);
    d.step(1);
    assert_eq!((d.read(0) & cmd::BELL, d.read(4) & sts::BELL), (0, sts::BELL));
    // It is the memory of the guest again.
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(40);
    assert_eq!(d.get(BUFFER), 0x5555_5555);
}

#[test]
fn a_device_that_leaves_and_lists_that_are_wrong() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.queue(TIMED, 0, 1, &[(IN, 8, BUFFER)]);
    d.step(3);
    let device = d.device.clone();
    d.machine.remove(&device);
    d.put(BUFFER, 0x5555_5555);
    // What the person does with one that is not there goes nowhere.
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(5);
    assert_eq!(d.get(BUFFER), 0x5555_5555);
    assert_eq!(d.get(TIMED + 24) & (ACTIVE | 1 << 6 | 1 << 3), 1 << 6 | 1 << 3);
    assert_eq!(d.port(0), port::POWER | port::CONNECT_CHANGE | port::ENABLE_CHANGE);
    assert_eq!(d.read(4) & (sts::ERROR | sts::PORT), sts::ERROR | sts::PORT);
    // A list of frames that goes round, and queues without a head.
    d.put(TIMED, TIMED | 2);
    d.queue(HEAD, 0, 0, &[]);
    d.put(HEAD + 4, 0);
    d.step(20);
    // More bytes than a block may have: it begins again.
    d.queue(HEAD, 0, 0, &[(IN, 0x7000, BUFFER)]);
    d.step(70);
    assert_eq!((d.read(0), d.read(4)), (0x8_0000, sts::HALTED));
    assert_eq!(d.machine.next_due(), None);
    // Lists that are not in memory.
    d.out(0x14, 0xffff_f000);
    d.out(0, cmd::RUN | cmd::FRAMES);
    d.step(6);
    assert_eq!(d.read(4) & (sts::SYSTEM | sts::HALTED), sts::SYSTEM | sts::HALTED);
}

#[test]
fn a_slow_device_goes_to_the_companion_and_comes_back() {
    let mut d = Driver::alone("1");
    let one = d.machine.add("companion", Made::of::<Pci<crate::uhci::Uhci<0>>>((SEAT_ONE, <crate::uhci::Uhci<0>>::setup(&Options::default()).unwrap())).unwrap()).unwrap();
    wire::accompany(&d.machine, &d.host, 0, &one, 0).unwrap();
    d.begin();
    assert_eq!(d.port(0), port::POWER | port::OWNER);
    assert_eq!(d.port(1), port::POWER);
    // Its first word tells of the companions only when there are.
    d.out(0x40, 1);
    assert_eq!(d.port(0), port::POWER | port::CONNECTED | port::CONNECT_CHANGE);
    // It is not of this speed: the guest gives it to the other one.
    d.out(0x44, port::POWER | port::RESET);
    d.out(0x44, port::POWER);
    assert_eq!(d.port(0) & port::ENABLED, 0);
    d.out(0x44, port::POWER | port::OWNER);
    assert_eq!(d.port(0) & (port::OWNER | port::CONNECTED), port::OWNER);
    // And the other one sees it.
    d.door.write(Bus::ROOT.config(), u64::from(SEAT_ONE.devfn) << 12 | 0x20, &0xc000u32.to_le_bytes());
    d.door.write(Bus::ROOT.config(), u64::from(SEAT_ONE.devfn) << 12 | 4, &1u32.to_le_bytes());
    let mut b = [0; 2];
    d.door.read(Bus::ROOT.ports(), 0xc010, &mut b);
    assert_eq!(b[0] & 3, 3);
}
