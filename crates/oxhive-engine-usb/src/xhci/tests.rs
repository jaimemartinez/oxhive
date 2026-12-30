// Own
//! A small driver of the guest, with a tablet and with a device that takes its time.
use super::*;
use crate::describe::{Config, Description, End, Face, Shown};
use crate::gadget::{Asked, Gadget, Reply, Usb, Wire};
use crate::hid::Hid;
use crate::wire::Request;
use oxhive_engine_base::{Answer, Back, Door, Input, Machine, Made, Memory, Outside, Part, Shape, Tell, Token, trial};
use oxhive_engine_pci::Bus;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

const MEMORY: u64 = 1 << 20;
const SEAT: Seat = Seat { link: Link::Root, ..Seat::new(Bus::ROOT, 3, 0) };
const AT: u64 = 0xfe00_0000;
const R: u64 = AT + 0x40;
/// Where the driver has its things.
const CONTEXTS: u64 = 0x1000;
const COMMANDS: u64 = 0x2000;
const EVENTS: u64 = 0x3000;
const TABLE: u64 = 0x4000;
const INPUT: u64 = 0x5000;
const OUTPUT: u64 = 0x6000;
const CONTROL: u64 = 0x8000;
const RING: u64 = 0x9000;
const BUFFER: u64 = 0xa000;

fn setup(of: &[(&str, &str)]) -> (Seat, Setup) {
    let mut o = Options::default();
    for (k, v) in of {
        o.0.push((k.to_string(), v.to_string()));
    }
    (SEAT, <Xhci>::setup(&o).unwrap())
}

state! {
    struct SlowState: "usb-slow", version 1 {
        /// It writes when it is told, and not when it is asked.
        number: Option<u32>,
        pieces: Vec<wire::Piece>,
        cancelled: bool,
    }
}
/// It has the memory of the guest until the line of its own goes high. Then it writes in it.
struct Slow(SlowState);
impl Gadget for Slow {
    const NAME: &'static str = "usb-slow";
    type Setup = ();
    type State = SlowState;
    fn setup(_: &Options) -> Result<(), Refused> {
        Ok(())
    }
    fn new((): ()) -> Result<Self, Refused> {
        Ok(Slow(SlowState { number: None, pieces: vec![], cancelled: false }))
    }
    fn about(&self) -> Description {
        let shown = Shown {
            usb: 0x200,
            class: [0; 3],
            packet: 64,
            configs: vec![Config {
                value: 1,
                name: 0,
                attributes: 0x80,
                power: 0,
                faces: vec![Face { class: [0xff, 0, 0], ends: vec![End { address: 0x81, attributes: 2, packet: 512, interval: 0, ..End::default() }], ..Face::default() }],
            }],
        };
        Description { vendor: 1, product: 1, release: 0, names: [0; 3], speeds: [None, None, Some(shown), None], strings: vec![], microsoft: None }
    }
    fn state(&mut self) -> &mut SlowState {
        &mut self.0
    }
    fn lines(&self) -> [Vec<oxhive_engine_base::Lines>; 2] {
        [vec![oxhive_engine_base::Lines { name: "now", first: Usb::<Slow>::IN, count: 1 }], vec![]]
    }
    fn resume(&mut self, _: &mut Wire<'_, '_>) {}
    fn reset(&mut self, _: Reset, _: &mut Wire<'_, '_>) {
        self.0 = SlowState { number: None, pieces: vec![], cancelled: false };
    }
    fn port_reset(&mut self, _: &mut Wire<'_, '_>) {
        self.0 = SlowState { number: None, pieces: vec![], cancelled: false };
    }
    fn packet(&mut self, p: Asked<'_>, _: &mut Wire<'_, '_>) -> Reply {
        self.0.number = Some(p.packet.number);
        self.0.pieces = p.pieces.to_vec();
        Reply::Later
    }
    fn cancel(&mut self, _: u32, _: &mut Wire<'_, '_>) -> bool {
        self.0.cancelled = true;
        false
    }
    fn line(&mut self, _: u16, high: bool, cx: &mut Wire<'_, '_>) {
        if high && let Some(number) = self.0.number.take() {
            let done = cx.put(&self.0.pieces, 0, &[0xee; 8]);
            cx.finish(number, done.map_or(Reply::Failed, |n| Reply::Done(n as u32)));
        }
    }
}

#[derive(Default)]
struct Person {
    asked: Vec<Token>,
}
struct Eyes(Arc<Mutex<Person>>);
impl Outside for Eyes {
    fn ask(&mut self, token: Token, _: oxhive_engine_base::Request) -> Option<Answer> {
        self.0.lock().unwrap().asked.push(token);
        None
    }
    fn forget(&mut self, token: Token) {
        self.0.lock().unwrap().asked.retain(|t| *t != token);
    }
    fn tell(&mut self, _: Tell) {}
}

struct Driver {
    machine: Arc<Machine>,
    door: Door,
    memory: Memory,
    host: Arc<oxhive_engine_base::Slot>,
    device: Arc<oxhive_engine_base::Slot>,
    person: Arc<Mutex<Person>>,
    back: Back,
    /// Where each ring goes on: of commands, of the control end, of the other one.
    puts: [u64; 3],
    events: u64,
}

type Tablet = crate::tablet::Tablet;

impl Driver {
    fn of<D: oxhive_engine_base::Device>(device: D::Setup, memory: Memory) -> Driver {
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let host = machine.add("host", Made::of::<Pci<Xhci>>(setup(&[])).unwrap()).unwrap();
        let device = machine.add("device", Made::of::<D>(device).unwrap()).unwrap();
        let person = Arc::new(Mutex::new(Person::default()));
        let mut back = None;
        machine.set_outside(&device, |b| {
            back = Some(b);
            Box::new(Eyes(person.clone()))
        });
        wire::plug(&machine, &host, 1, &device).unwrap();
        Driver { door: machine.door(), machine, memory, host, device, person, back: back.unwrap(), puts: [COMMANDS, CONTROL, RING], events: EVENTS }
    }
    fn new<D: oxhive_engine_base::Device>(device: D::Setup) -> Driver {
        let memory = Memory::new(vec![Part { start: 0, len: MEMORY, file: None, read_only: false }]).unwrap();
        let mut d = Driver::of::<D>(device, memory);
        d.machine.reset_all(Reset::On);
        for (at, value) in [(0x10, AT as u32), (0x14, 0), (4, 6)] {
            d.door.write(Bus::ROOT.config(), u64::from(SEAT.devfn) << 12 | at, &u32::to_le_bytes(value));
        }
        d
    }
    fn tablet() -> Driver {
        Driver::new::<Tablet>(Tablet::setup_of(&[]))
    }
    /// The same guest goes on in another engine.
    fn moved<D: oxhive_engine_base::Device>(self, device: D::Setup) -> Driver {
        let state = self.machine.take();
        let new = Driver::of::<D>(device, self.memory.clone());
        new.machine.put(&state).unwrap();
        Driver { puts: self.puts, events: self.events, ..new }
    }

    fn read(&mut self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.door.read(Bus::ROOT.memory(), at, &mut b);
        u32::from_le_bytes(b)
    }
    fn write(&mut self, at: u64, value: u32) {
        self.door.write(Bus::ROOT.memory(), at, &value.to_le_bytes());
    }
    fn write_long(&mut self, at: u64, value: u64) {
        self.write(at, value as u32);
        self.write(at + 4, (value >> 32) as u32);
    }
    fn put(&self, at: u64, words: &[u32]) {
        for (n, w) in words.iter().enumerate() {
            self.memory.write(at + 4 * n as u64, &w.to_le_bytes()).unwrap();
        }
    }
    fn get(&self, at: u64) -> u32 {
        let mut b = [0; 4];
        self.memory.read(at, &mut b).unwrap();
        u32::from_le_bytes(b)
    }

    fn start(&mut self) {
        self.put(TABLE, &[EVENTS as u32, 0, 256, 0]);
        self.put(CONTEXTS + 8, &[OUTPUT as u32, 0]);
        self.write(R + 0x38, 64);
        self.write_long(R + 0x30, CONTEXTS);
        self.write_long(R + 0x18, COMMANDS | 1);
        self.write(AT + 0x1028, 1);
        self.write_long(AT + 0x1038, EVENTS);
        self.write_long(AT + 0x1030, TABLE);
        self.write(AT + 0x1020, 2);
        self.write(R, cmd::RUN | cmd::INTERRUPTS);
        assert_eq!(self.read(R + 4) & sts::HALTED, 0);
    }
    /// The next event, if there is one.
    fn event(&mut self) -> Option<[u32; 4]> {
        let e = [0, 4, 8, 12].map(|n| self.get(self.events + n));
        if e[3] & 1 == 0 {
            return None;
        }
        self.events += 16;
        let to = self.events;
        self.write_long(AT + 0x1038, to | 8);
        Some(e)
    }
    fn block(&mut self, ring: usize, value: u64, status: u32, control: u32) -> u64 {
        let at = self.puts[ring];
        self.put(at, &[value as u32, (value >> 32) as u32, status, control | 1]);
        self.puts[ring] += 16;
        at
    }
    /// How a command ended, or nothing if it has not. Events of other kinds before it are lost.
    fn answer(&mut self) -> Option<u8> {
        while let Some(e) = self.event() {
            if e[3] >> 10 & 63 == event::COMMAND {
                return Some((e[2] >> 24) as u8);
            }
        }
        None
    }
    fn tells(&mut self, value: u64, status: u32, control: u32) {
        self.block(0, value, status, control);
        self.write(AT + 0x2000, 0);
    }
    fn command(&mut self, value: u64, control: u32) -> Option<u8> {
        self.tells(value, 0, control);
        self.answer()
    }

    /// Until the device has its address.
    fn address(&mut self) {
        // The second plug, where a device of high speed is seen: after the 4 of USB 3.
        let port = R + 0x400 + 5 * 16;
        assert_eq!(self.read(port) & 0x3c01, 3 << 10 | 1);
        self.write(port, port::POWER | port::RESET);
        assert_eq!(self.read(port) & 0x20_0003, 0x20_0003);
        assert_eq!(self.command(0, 9 << 10), Some(code::GOOD));
        self.put(INPUT, &[0, 3]);
        self.put(INPUT + 0x20, &[1 << 27 | 3 << 20, 6 << 16, 0, 0]);
        self.put(INPUT + 0x40, &[0, 64 << 16 | 4 << 3 | 3 << 1, CONTROL as u32 | 1, 0]);
        assert_eq!(self.command(INPUT, 1 << 24 | 11 << 10), Some(code::GOOD));
        assert_eq!(self.get(OUTPUT + 12), 2 << 27 | 1);
        assert_eq!(self.get(OUTPUT + 0x20) & 7, 1);
    }
    /// A request without data or that takes some.
    fn request(&mut self, r: Request) -> Option<[u32; 4]> {
        let goes_in = r.is_in();
        let stage = if r.len == 0 { 0 } else { 2 + u32::from(goes_in) };
        self.block(1, u64::from_le_bytes(r.bytes()), 8, 2 << 10 | 1 << 6 | stage << 16);
        if r.len != 0 {
            self.block(1, BUFFER, r.len.into(), 3 << 10 | u32::from(goes_in) << 16);
        }
        self.block(1, 0, 0, 4 << 10 | 1 << 5 | u32::from(!goes_in) << 16);
        self.write(AT + 0x2004, 1);
        self.event()
    }
    /// The first end of the device that goes in: 7 is an interrupt, 6 is bulk.
    fn configure(&mut self, kind: u32) {
        self.request(Request { what: 9, value: 1, index: 0, len: 0 }).unwrap();
        self.put(INPUT, &[0, 1 | 1 << 3]);
        self.put(INPUT + 0x20, &[3 << 27 | 3 << 20, 6 << 16, 0, 0]);
        self.put(INPUT + 0x80, &[3 << 16, 8 << 16 | kind << 3 | 3 << 1, RING as u32 | 1, 0]);
        assert_eq!(self.command(INPUT, 1 << 24 | 12 << 10), Some(code::GOOD));
        assert_eq!(self.get(OUTPUT + 12), 3 << 27 | 1);
    }
    fn asks(&mut self) -> u64 {
        let at = self.block(2, BUFFER, 8, 1 << 10 | 1 << 5 | 1 << 2);
        self.write(AT + 0x2004, 3);
        at
    }
    fn does(&mut self, what: &[Input]) {
        let token = self.person.lock().unwrap().asked.pop().expect("it asked for what the person does");
        self.back.answer(token, Answer::Input(what.into()));
    }
    fn step(&mut self, ns: u64) {
        self.machine.step(self.machine.clock.now().after(ns)).unwrap();
    }
    fn slow_with_a_packet() -> Driver {
        let mut d = Driver::new::<Usb<Slow>>(());
        d.start();
        d.address();
        d.configure(6);
        d.asks();
        assert!(d.event().is_none());
        d
    }
    /// The slow device writes now, if it still has where.
    fn writes(&mut self) {
        self.machine.set_line(&self.device, Usb::<Slow>::IN, true);
        self.machine.set_line(&self.device, Usb::<Slow>::IN, false);
    }
    fn buffer(&self) -> u32 {
        self.get(BUFFER)
    }
}
impl Tablet {
    fn setup_of(of: &[(&str, &str)]) -> crate::hid::Setup {
        let mut o = Options::default();
        for (k, v) in of {
            o.0.push((k.to_string(), v.to_string()));
        }
        <Hid<crate::tablet::Is> as Gadget>::setup(&o).unwrap()
    }
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Pci<Xhci>>(&setup(&[]));
    let few = Options([("p2", "2"), ("p3", "0"), ("intrs", "3"), ("slots", "2")].map(|(k, v)| (k.into(), v.into())).to_vec());
    trial::laws::<Pci<Xhci<true>>>(&(SEAT, <Xhci<true>>::setup(&few).unwrap()));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Pci<Xhci>>(&setup(&[]), &[include_str!("states/1.hex")]);
}

#[test]
fn what_it_does_not_have_is_refused() {
    for wrong in [&[("p2", "0"), ("p3", "0")][..], &[("slots", "9")], &[("intrs", "3")], &[("msi", "perhaps")]] {
        let mut o = Options::default();
        for (k, v) in wrong {
            o.0.push((k.to_string(), v.to_string()));
        }
        assert!(<Xhci>::setup(&o).is_err(), "{wrong:?}");
    }
}

#[test]
fn its_registers() {
    let mut d = Driver::tablet();
    assert_eq!(d.read(AT), 0x0100_0040);
    assert_eq!(d.read(AT + 4), 0x0800_1040);
    assert_eq!((d.read(AT + 0x14), d.read(AT + 0x18)), (0x2000, 0x1000));
    assert_eq!((d.read(R + 4), d.read(R + 8)), (sts::HALTED, 1));
    // Eight bytes at once are the lower half and then the upper one.
    d.door.write(Bus::ROOT.memory(), R + 0x30, &0x1_2345_6780u64.to_le_bytes());
    assert_eq!((d.read(R + 0x30), d.read(R + 0x34)), (0x2345_6780, 1));
}

#[test]
fn a_tablet_says_where_the_pointer_is_and_nothing_is_awake_until_then() {
    let mut d = Driver::tablet();
    d.start();
    d.address();
    let e = d.request(Request { what: 0x8006, value: 0x100, index: 0, len: 18 }).unwrap();
    assert_eq!((e[2] >> 24, d.get(BUFFER), d.get(BUFFER + 8)), (1, 0x0200_0112, 0x0001_0627));
    d.configure(7);
    let at = d.asks();
    d.step(1_000_000);
    assert!(d.event().is_none());
    assert_eq!(d.machine.next_due(), None, "someone is awake for nothing");
    // It goes on in another engine as if nothing had happened.
    let mut d = d.moved::<Tablet>(Tablet::setup_of(&[]));
    d.does(&[Input::At { x: 0x1234, y: 0x7fff }]);
    d.step(1_000_000);
    let e = d.event().expect("the report");
    // 6 bytes of the 8.
    assert_eq!(e, [at as u32, 0, u32::from(code::SHORT) << 24 | 2, 1 << 24 | 3 << 16 | 32 << 10 | 1]);
    assert_eq!((d.get(BUFFER), d.get(BUFFER + 4) & 0xffff), (0xff12_3400, 0x007f));
    d.asks();
    d.step(1_000_000);
    assert!(d.event().is_none());
    d.does(&[Input::Button { button: 0, down: true }, Input::Button { button: 0, down: false }]);
    d.step(1_000_000);
    assert!(d.event().is_some());
    assert_eq!(d.get(BUFFER) & 0xff, 1);
    d.asks();
    d.step(1_000_000);
    assert!(d.event().is_some());
    assert_eq!(d.get(BUFFER) & 0xff, 0);
}

#[test]
fn a_stop_ends_when_the_device_has_let_go() {
    let mut d = Driver::slow_with_a_packet();
    assert_eq!(d.command(0, 1 << 24 | 3 << 16 | 15 << 10), None);
    // A bell does not make it begin again meanwhile.
    d.write(AT + 0x2004, 3);
    assert_eq!(d.event(), None);
    d.writes();
    assert_eq!(d.buffer(), 0xeeee_eeee);
    assert_eq!(d.answer(), Some(code::GOOD));
    assert_eq!(d.get(OUTPUT + 0x60) & 7, u32::from(is::STOPPED));
}

#[test]
fn nothing_is_written_after_the_controller_halted_or_began_again() {
    for with in [0, cmd::RESET] {
        let mut d = Driver::slow_with_a_packet();
        d.write(R, with);
        assert!(d.read(R + 4) & sts::HALTED == 0 || d.read(R) & cmd::RESET != 0, "it says that it halted, and its device writes");
        d.writes();
        assert_eq!((d.read(R + 4) & sts::HALTED, d.read(R) & (cmd::RESET | cmd::RUN)), (1, 0));
        d.put(BUFFER, &[0]);
        d.writes();
        assert_eq!(d.buffer(), 0);
    }
}

#[test]
fn a_device_that_leaves_ends_what_it_had() {
    let mut d = Driver::slow_with_a_packet();
    // The guest has seen that it came: only then is it told of another change.
    d.write(R + 0x400 + 5 * 16, port::POWER | port::CONNECT_CHANGE);
    let device = d.device.clone();
    d.machine.remove(&device);
    let was = d.buffer();
    d.writes();
    assert_eq!(d.buffer(), was, "a device that is not there writes");
    let mut ends = vec![];
    while let Some(e) = d.event() {
        ends.push((e[3] >> 10 & 63, e[2] >> 24));
    }
    assert_eq!(ends, [(event::TRANSFER, code::TRANSACTION.into()), (event::PORT, code::GOOD.into())]);
    assert_eq!(d.read(R + 0x400 + 5 * 16) & (port::CONNECTED | port::CONNECT_CHANGE), port::CONNECT_CHANGE);
    // What waits for it does not wait for ever.
    assert_eq!(d.command(0, 1 << 24 | 10 << 10), Some(code::GOOD));

    let mut d = Driver::slow_with_a_packet();
    assert_eq!(d.command(0, 1 << 24 | 10 << 10), None);
    let device = d.device.clone();
    d.machine.remove(&device);
    assert_eq!(d.answer(), Some(code::GOOD));
}

#[test]
fn a_reset_of_the_port_forgets_what_the_device_had() {
    let mut d = Driver::slow_with_a_packet();
    d.write(R + 0x400 + 5 * 16, port::POWER | port::RESET);
    let e = d.event().unwrap();
    assert_eq!((e[3] >> 10 & 63, e[2] >> 24), (event::TRANSFER, code::TRANSACTION.into()));
    d.writes();
    assert_eq!(d.buffer(), 0);
}

#[test]
fn contexts_that_are_not_there_write_nothing() {
    let mut d = Driver::tablet();
    d.start();
    let port = R + 0x400 + 5 * 16;
    d.write(port, port::POWER | port::RESET);
    assert_eq!(d.command(0, 9 << 10), Some(code::GOOD));
    d.put(0, &[0x5555_5555; 16]);
    d.write_long(R + 0x30, MEMORY * 4);
    d.put(INPUT, &[0, 3]);
    d.put(INPUT + 0x20, &[1 << 27, 6 << 16, 0, 0]);
    d.put(INPUT + 0x40, &[0, 64 << 16 | 4 << 3, CONTROL as u32 | 1, 0]);
    assert_eq!(d.command(INPUT, 1 << 24 | 11 << 10), Some(code::BLOCK));
    assert_ne!(d.read(R + 4) & sts::FAILED, 0);
    assert_eq!(d.get(0), 0x5555_5555);
    // The slot can still be used.
    d.write_long(R + 0x30, CONTEXTS);
    assert_eq!(d.command(INPUT, 1 << 24 | 11 << 10), Some(code::GOOD));
}

#[test]
fn an_end_that_goes_the_other_way_than_its_number_is_refused() {
    let mut d = Driver::tablet();
    d.start();
    d.address();
    for (id, kind) in [(3u64, 3u32), (3, 0), (2, 7), (2, 4)] {
        d.put(INPUT, &[0, 1 | 1 << id]);
        d.put(INPUT + 0x20, &[3 << 27, 6 << 16, 0, 0]);
        d.put(INPUT + 0x20 * (id + 1), &[0, 8 << 16 | kind << 3, RING as u32 | 1, 0]);
        assert_eq!(d.command(INPUT, 1 << 24 | 12 << 10), Some(code::BLOCK), "{id} {kind}");
    }
    // The device has no end that goes out: it answers with a stall, and the end is halted.
    d.put(INPUT, &[0, 1 | 1 << 2]);
    d.put(INPUT + 0x60, &[0, 8 << 16 | 2 << 3, RING as u32 | 1, 0]);
    assert_eq!(d.command(INPUT, 1 << 24 | 12 << 10), Some(code::GOOD));
    d.block(2, BUFFER, 8, 1 << 10 | 1 << 5);
    d.write(AT + 0x2004, 2);
    assert_eq!(d.event().unwrap()[2] >> 24, code::STALL.into());
    assert_eq!(d.get(OUTPUT + 0x40) & 7, u32::from(is::HALTED));
    assert_eq!(d.command(0, 1 << 24 | 2 << 16 | 15 << 10), Some(code::STATE));
    assert_eq!(d.command(0, 1 << 24 | 2 << 16 | 14 << 10), Some(code::GOOD));
    assert_eq!(d.command(RING | 1, 1 << 24 | 2 << 16 | 16 << 10), Some(code::GOOD));
}

#[test]
fn a_ring_without_end_does_not_hold_the_machine() {
    let mut d = Driver::tablet();
    d.start();
    d.address();
    d.configure(7);
    // A link to itself.
    d.put(RING, &[RING as u32, 0, 0, 6 << 10 | 1]);
    d.write(AT + 0x2004, 3);
    assert_eq!(d.event().unwrap()[2] >> 24, code::BLOCK.into());
    // Blocks of nothing in a circle.
    assert_eq!(d.command(0, 1 << 24 | 3 << 16 | 14 << 10), Some(code::GOOD));
    d.put(RING, &[0, 0, 0, 8 << 10 | 1]);
    d.put(RING + 16, &[RING as u32, 0, 0, 6 << 10 | 1]);
    d.write(AT + 0x2004, 3);
    d.write(AT + 0x2004, 3);
    assert_eq!(d.command(0, 23 << 10), Some(code::GOOD));
    // And of commands.
    let at = d.puts[0];
    d.put(at, &[at as u32, 0, 0, 6 << 10 | 1]);
    d.write(AT + 0x2000, 0);
    assert_eq!(d.read(R) & cmd::RUN, 1);
    // One more long than any.
    let mut d = Driver::tablet();
    d.start();
    d.address();
    d.configure(6);
    let long = 0x40000;
    for n in 0..2000u64 {
        d.put(long + 16 * n, &[BUFFER as u32, 0, 1, 1 << 10 | 1 << 4 | 1]);
    }
    d.put(RING, &[long as u32, 0, 0, 6 << 10 | 1]);
    d.write(AT + 0x2004, 3);
    assert_eq!(d.event().unwrap()[2] >> 24, code::BLOCK.into());
}

#[test]
fn a_full_ring_of_events_says_it_once() {
    let mut d = Driver::tablet();
    d.start();
    d.put(TABLE, &[EVENTS as u32, 0, 16, 0]);
    d.put(EVENTS, &[0; 64]);
    d.write_long(AT + 0x1038, EVENTS);
    d.write_long(AT + 0x1030, TABLE);
    for _ in 0..40 {
        d.tells(0, 0, 23 << 10);
    }
    let kinds: Vec<u32> = (0..16).map(|n| d.get(EVENTS + 16 * n + 12) >> 10 & 63).collect();
    assert_eq!(kinds[..14], [event::COMMAND; 14]);
    assert_eq!(kinds[14..], [event::CONTROLLER, 0]);
    assert_eq!(d.get(EVENTS + 14 * 16 + 8) >> 24, code::RING_FULL.into());
}

#[test]
fn it_interrupts_by_its_pin_until_it_is_attended() {
    let mut d = Driver::tablet();
    d.start();
    assert_eq!(d.command(0, 23 << 10), Some(code::GOOD));
    assert_ne!(d.read(R + 4) & sts::INTERRUPT, 0);
    assert_eq!(d.read(AT + 0x1020), 3);
    let pin = d.host.shape().lines_out.iter().find(|l| l.name != "usb-port").map(|l| l.first).unwrap();
    assert!(d.host.holds().0[usize::from(pin)]);
    d.write(AT + 0x1020, 3);
    assert_eq!(d.read(AT + 0x1020), 2);
    assert!(!d.host.holds().0[usize::from(pin)]);
}

state! { struct Nothing: "witness", version 1 { none: u8 } }
/// Registers that count who reaches them.
struct Witness(Arc<AtomicU64>, Nothing);
impl oxhive_engine_base::Device for Witness {
    const NAME: &'static str = "witness";
    type Setup = Arc<AtomicU64>;
    type State = Nothing;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(count: Self::Setup) -> Result<Self, Refused> {
        Ok(Witness(count, Nothing { none: 0 }))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("registers", 0x1_0000)], ..Shape::default() }
    }
    fn state(&mut self) -> &mut Nothing {
        &mut self.1
    }
    fn resume(&mut self, _: &mut oxhive_engine_base::Cx<'_>) {}
    fn reset(&mut self, _: Reset, _: &mut oxhive_engine_base::Cx<'_>) {}
    fn read(&mut self, _: Place, _: Size, _: &mut oxhive_engine_base::Cx<'_>) -> u64 {
        self.0.fetch_add(1, Relaxed);
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut oxhive_engine_base::Cx<'_>) {
        self.0.fetch_add(1, Relaxed);
    }
}

/// Rules 1 and 2 of docs/engine-specs/must-not.md: each address that the guest gives is one of registers. The buffer is written by a line that comes later, and not by the access of the guest.
#[test]
fn rule_1_and_2_no_register_is_reached() {
    const THERE: u64 = 0xfd00_0000;
    type Try = fn(&mut Driver, u64);
    let ways: [(&str, Try); 6] = [
        ("a buffer", |d, at| {
            d.address();
            d.configure(6);
            d.block(2, at, 8, 1 << 10 | 1 << 5);
            d.write(AT + 0x2004, 3);
            d.writes();
        }),
        ("a ring", |d, at| {
            d.address();
            d.put(INPUT, &[0, 1 | 1 << 3]);
            d.put(INPUT + 0x20, &[3 << 27 | 3 << 20, 6 << 16, 0, 0]);
            d.put(INPUT + 0x80, &[3 << 16, 8 << 16 | 6 << 3 | 3 << 1, at as u32 | 1, 0]);
            d.command(INPUT, 1 << 24 | 12 << 10);
            d.write(AT + 0x2004, 3);
        }),
        ("the context of a slot", |d, at| {
            d.put(CONTEXTS + 8, &[at as u32, 0]);
            d.write(R + 0x400 + 5 * 16, port::POWER | port::RESET);
            d.command(0, 9 << 10);
            d.put(INPUT, &[0, 3]);
            d.put(INPUT + 0x20, &[1 << 27 | 3 << 20, 6 << 16, 0, 0]);
            d.put(INPUT + 0x40, &[0, 64 << 16 | 4 << 3 | 3 << 1, CONTROL as u32 | 1, 0]);
            d.command(INPUT, 1 << 24 | 11 << 10);
            d.command(at, 1 << 24 | 12 << 10);
        }),
        ("the list of contexts", |d, at| {
            d.write_long(R + 0x30, at);
            d.command(0, 9 << 10);
            d.command(INPUT, 1 << 24 | 11 << 10);
        }),
        ("the events", |d, at| {
            d.put(TABLE, &[at as u32, 0, 256, 0]);
            d.write_long(AT + 0x1038, at);
            d.write_long(AT + 0x1030, TABLE);
            d.command(0, 23 << 10);
            d.write_long(AT + 0x1030, at);
            d.command(0, 23 << 10);
        }),
        ("the commands", |d, at| {
            d.write(R, 0);
            d.write_long(R + 0x18, at | 1);
            d.write(R, cmd::RUN | cmd::INTERRUPTS);
            d.write(AT + 0x2000, 0);
        }),
    ];
    for (name, way) in ways {
        for at in [THERE, THERE + 0xffc0, AT, AT + 0x1000, AT + 0x2000] {
            let mut d = Driver::new::<Usb<Slow>>(());
            let touched = Arc::new(AtomicU64::new(0));
            let witness = d.machine.add("witness", Made::of::<Witness>(touched.clone()).unwrap()).unwrap();
            d.machine.place(&witness, 0, Some((Bus::ROOT.memory(), THERE)));
            d.read(THERE);
            assert_eq!(touched.swap(0, Relaxed), 1, "the trial itself: it is there");
            d.start();
            way(&mut d, at);
            assert_eq!(touched.load(Relaxed), 0, "{name} at {at:#x}");
            assert_eq!(d.read(R + 0x38), 64, "{name} at {at:#x}: its own registers");
            assert_eq!((d.host.spent().failures, d.device.spent().failures), (0, 0), "{name} at {at:#x}");
        }
    }
}
