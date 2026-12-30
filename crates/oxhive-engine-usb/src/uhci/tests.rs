// Own
use super::*;
use oxhive_engine_base::{Answer, Back, Door, Input, Machine, Made, Memory, Outside, Part, Sink, Slot, Token, trial};
use oxhive_engine_pci::{Bus, Link};
use std::sync::{Arc, Mutex};

const SEAT: Seat = Seat { link: Link::Pci, ..Seat::new(Bus::ROOT, 3, 0) };
const PORTS: u64 = 0xc000;
const LISTS: u32 = 0x1000;
const QUEUE: u32 = 0x2000;
const BLOCKS: u32 = 0x3000;
const BUFFER: u32 = 0x4000;

fn setup() -> (Seat, Setup) {
    (SEAT, <Uhci<0>>::setup(&Options::default()).unwrap())
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Uhci<0>>>(&setup());
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Uhci<0>>>(&setup(), &[include_str!("states/1.hex")]);
}

#[derive(Clone, Default)]
struct Eyes(Arc<Mutex<Vec<Token>>>);
impl Outside for Eyes {
    fn ask(&mut self, token: Token, _: oxhive_engine_base::Request) -> Option<Answer> {
        self.0.lock().unwrap().push(token);
        None
    }
}
/// Counts the packets that go to the device.
#[derive(Default)]
struct Count(Mutex<u32>);
impl Sink for Count {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        *self.0.lock().unwrap() += u32::from(matches!(Order::read(at, data), Some(Order::Packet(_))));
        true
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
    fn new() -> Driver {
        let memory = Memory::new(vec![Part { start: 0, len: 1 << 16, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let host = machine.add("host", Made::of::<Pci<Uhci<0>>>(setup()).unwrap()).unwrap();
        let device = machine.add("device", crate::tablet::KIND.make(&Options::default()).unwrap()).unwrap();
        let eyes = Eyes::default();
        let mut back = None;
        machine.set_outside(&device, |b| {
            back = Some(b);
            Box::new(eyes.clone())
        });
        wire::plug(&machine, &host, 0, &device).unwrap();
        machine.reset_all(Reset::On);
        let mut d = Driver { door: machine.door(), machine, memory, host, device, eyes, back: back.unwrap() };
        for (at, value) in [(0x20, PORTS as u32), (4, 5)] {
            d.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &u32::to_le_bytes(value));
        }
        for n in 0..1024 {
            d.put(LISTS + 4 * n, QUEUE | 2);
        }
        d.put(QUEUE, 1);
        d.put(QUEUE + 4, 1);
        d.out(0x10, port::RESET);
        d.out(0x10, 0);
        d.out(0x10, port::ENABLED | port::CLEARS);
        assert_eq!(d.port(0x10), port::ONE | port::CONNECTED | port::ENABLED);
        d.out(8, LISTS as u16);
        d.out(4, 0xf);
        d.out(0, cmd::RUN);
        d
    }
    fn port(&mut self, at: u64) -> u16 {
        let mut b = [0; 2];
        self.door.read(Bus::ROOT.ports(), PORTS + at, &mut b);
        u16::from_le_bytes(b)
    }
    fn out(&mut self, at: u64, value: u16) {
        self.door.write(Bus::ROOT.ports(), PORTS + at, &value.to_le_bytes());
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
    /// Blocks one after another in the queue: what each one is, how many bytes, and from where.
    fn lists(&self, address: u32, end: u32, all: &[(u32, u32, u32)]) {
        for (n, (pid, len, buffer)) in all.iter().enumerate() {
            let at = BLOCKS + 32 * n as u32;
            let is_last = n + 1 == all.len();
            self.put(at, if is_last { 1 } else { (at + 32) | 4 });
            self.put(at + 4, block::ACTIVE | if is_last { block::TELLS } else { 0 });
            self.put(at + 8, len.wrapping_sub(1) << 21 | end << 15 | address << 8 | pid);
            self.put(at + 12, *buffer);
        }
        self.put(QUEUE + 4, BLOCKS);
    }
    fn request(&mut self, address: u32, bytes: [u8; 8], len: u32) {
        self.memory.write(BUFFER.into(), &bytes).unwrap();
        if len == 0 {
            self.lists(address, 0, &[(SETUP, 8, BUFFER), (IN, 0, 0)]);
        } else {
            self.lists(address, 0, &[(SETUP, 8, BUFFER), (IN, 8, BUFFER + 16), (IN, len - 8, BUFFER + 24), (OUT, 0, 0)]);
        }
        self.step(2);
        assert_eq!(self.get(QUEUE + 4) & 1, 1, "the queue is not over");
        assert_eq!(self.port(2) & 0x3f, sts::DONE);
        self.out(2, 0x1f);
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
    // Its address, and its configuration.
    d.request(0, [0, 5, 7, 0, 0, 0, 0, 0], 0);
    d.request(7, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    let count = Arc::new(Count::default());
    d.machine.join_sink(&d.host, 0, count.clone(), 0);
    d.lists(7, 1, &[(IN, 8, BUFFER)]);
    d.step(100);
    assert_eq!(d.get(BLOCKS + 4) & (block::ACTIVE | block::NOTHING), block::ACTIVE | block::NOTHING);
    // It is not asked in each frame.
    assert_eq!(*count.0.lock().unwrap(), 1);
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(2);
    assert_eq!(d.get(BLOCKS + 4) & (block::ACTIVE | block::NOTHING | block::LEN), 5);
    assert_eq!((d.get(BUFFER), d.port(2) & 0x3f), (0xff12_3400, sts::DONE));
    // The time of the guest goes as it should, also when it looks less often.
    let before = d.port(6);
    d.step(400);
    let now = d.port(6);
    assert!(((now + 0x800 - before) & 0x7ff).abs_diff(400) <= SLOW as u16, "{before} {now}");
}

#[test]
fn nothing_goes_to_memory_that_the_guest_took_back() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.lists(0, 1, &[(IN, 8, BUFFER)]);
    d.step(2);
    d.put(QUEUE + 4, 1);
    d.put(BUFFER, 0x5555_5555);
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(40);
    assert_eq!(d.get(BUFFER), 0x5555_5555);
    // The device left while it had something for it.
    d.lists(0, 1, &[(IN, 8, BUFFER)]);
    let device = d.device.clone();
    d.machine.remove(&device);
    d.step(5);
    assert_eq!(d.get(BLOCKS + 4) & (block::ACTIVE | block::TIMEOUT), block::TIMEOUT);
    assert_eq!(d.port(0x10), port::ONE | port::CONNECT_CHANGE | port::ENABLE_CHANGE);
    assert_eq!(d.port(2) & sts::ERROR, sts::ERROR);
}

#[test]
fn a_device_that_left_with_a_transfer_under_way_writes_nothing() {
    let mut d = Driver::new();
    d.request(0, [0, 9, 1, 0, 0, 0, 0, 0], 0);
    d.lists(0, 1, &[(IN, 8, BUFFER)]);
    d.step(2);
    assert_eq!(d.get(BLOCKS + 4) & block::ACTIVE, block::ACTIVE);
    let device = d.device.clone();
    d.machine.remove(&device);
    d.put(BUFFER, 0x5555_5555);
    // The person moves it when it is not there any more.
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(40);
    assert_eq!(d.get(BUFFER), 0x5555_5555);
    assert_eq!(d.get(BLOCKS + 4) & (block::ACTIVE | block::TIMEOUT), block::TIMEOUT);
}

#[test]
fn lists_without_end_and_blocks_that_are_wrong() {
    let mut d = Driver::new();
    d.put(QUEUE, QUEUE | 2);
    d.step(20);
    assert_eq!(d.port(2), 0);
    // A block that goes to itself, of nobody.
    d.lists(9, 0, &[(IN, 8, BUFFER)]);
    d.put(BLOCKS, BLOCKS);
    d.step(2);
    assert_eq!(d.get(BLOCKS + 4) & (block::ACTIVE | block::TIMEOUT), block::TIMEOUT);
    // One that is nothing known stops it.
    d.lists(0, 0, &[(0x11, 8, BUFFER)]);
    d.step(6);
    assert_eq!(d.port(2) & (sts::PROCESS | sts::HALTED), sts::PROCESS | sts::HALTED);
    // And lists that are not in memory.
    d.out(2, 0x1f);
    d.out(0xa, 0xff00);
    d.out(0, cmd::RUN);
    d.step(6);
    assert_eq!(d.port(2) & (sts::SYSTEM | sts::HALTED), sts::SYSTEM | sts::HALTED);
    assert_eq!(d.machine.next_due(), None);
}
