// Own
use super::*;
use crate::wire::{Packet, Piece, Status};
use oxhive_engine_base::{Machine, Made, Memory, Part, Sink, Slot, trial};
use std::sync::{Arc, Mutex};

fn setup(of: &[(&str, &str)]) -> Setup {
    Hub::setup(&Options(of.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect())).unwrap()
}

#[test]
fn it_keeps_the_laws() {
    trial::laws::<Usb<Hub>>(&setup(&[]));
    trial::laws::<Usb<Hub>>(&setup(&[("ports", "3"), ("port-power", "on")]));
}

#[test]
fn states_of_before_are_read() {
    trial::old_states::<Usb<Hub>>(&setup(&[]), &[include_str!("states/1.hex")]);
}

struct Ears(Mutex<Vec<(u32, Said)>>);
impl Sink for Ears {
    fn line(&self, _: u16, _: bool) {}
    fn message(&self, _: u16, at: u64, data: u64) -> bool {
        self.0.lock().unwrap().extend(Said::read(at, data).map(|s| (wire::route(at), s)));
        true
    }
}
struct Bus {
    machine: Arc<Machine>,
    memory: Memory,
    hub: Arc<Slot>,
    child: Arc<Slot>,
    ears: Arc<Ears>,
    number: u32,
}
impl Bus {
    /// A hub with a mouse in its port 3.
    fn new(of: &[(&str, &str)]) -> Bus {
        let memory = Memory::new(vec![Part { start: 0, len: 4096, file: None, read_only: false }]).unwrap();
        let machine = Machine::new(oxhive_engine_base::Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        let hub = machine.add("hub", Made::of::<Usb<Hub>>(setup(of)).unwrap()).unwrap();
        let child = machine.add("mouse", crate::mouse::KIND.make(&Options::default()).unwrap()).unwrap();
        wire::plug(&machine, &hub, 2, &child).unwrap();
        let ears = Arc::new(Ears(Mutex::default()));
        machine.join_sink(&hub, 4, ears.clone(), 0);
        machine.reset_all(Reset::On);
        let mut b = Bus { machine, memory, hub, child, ears, number: 0 };
        b.order(0, Order::Reset(Speed::Full, 9999));
        b.ask(0, Request { what: 9, value: 1, index: 0, len: 0 }).unwrap();
        b
    }
    fn order(&mut self, route: u32, o: Order) {
        let (at, data) = o.pack(route);
        self.machine.message(&self.hub, 0, at, data);
    }
    fn said(&mut self) -> Vec<(u32, Said)> {
        std::mem::take(&mut self.ears.0.lock().unwrap())
    }
    fn send(&mut self, route: u32, way: Way, end: u8, whole: bool, len: u32) -> Result<Vec<u8>, Status> {
        self.number += 1;
        let number = self.number;
        self.order(route, Order::Piece(Piece::Memory { at: 0, len }));
        self.order(route, Order::Packet(Packet { way, end, stream: 0, whole, timed: false, number }));
        let (status, len) = self
            .said()
            .into_iter()
            .find_map(|s| match s {
                (r, Said::Done { number: n, status, len }) if n == number => {
                    assert_eq!(r, route);
                    Some((status, len))
                }
                _ => None,
            })
            .expect("an answer");
        let mut b = vec![0; len as usize];
        self.memory.read(0, &mut b).unwrap();
        if status == Status::Good { Ok(b) } else { Err(status) }
    }
    fn ask(&mut self, route: u32, r: Request) -> Result<Vec<u8>, Status> {
        self.order(route, Order::Setup(r.bytes()));
        self.send(route, if r.is_in() { Way::In } else { Way::Out }, 0, true, r.len.into())
    }
    fn changed(&mut self) -> Result<Vec<u8>, Status> {
        self.send(0, Way::In, 1, false, 2)
    }
    fn port(&mut self) -> Vec<u8> {
        self.ask(0, Request { what: 0xa300, value: 0, index: 3, len: 4 }).unwrap()
    }
    fn set(&mut self, what: u16, value: u16) {
        self.ask(0, Request { what, value, index: 3, len: 0 }).unwrap();
    }
}

#[test]
fn a_device_behind_it() {
    let mut b = Bus::new(&[]);
    assert_eq!(b.ask(0, Request { what: 0xa006, value: 0x2900, index: 0, len: 64 }).unwrap(), [10, 0x29, 8, 10, 0, 1, 0, 0, 0, 0xff]);
    assert_eq!(b.changed().unwrap(), [8, 0]);
    assert_eq!(b.port(), [1, 1, 1, 0]);
    b.set(0x2301, 16);
    assert_eq!(b.changed(), Err(Status::Nothing));
    let what = Request { what: 0x8006, value: 0x100, index: 0, len: 8 };
    // Until its port is opened nobody is there.
    assert_eq!(b.ask(3, what), Err(Status::Nobody));
    b.set(0x2303, 4);
    assert_eq!(b.port(), [3, 1, 0x12, 0]);
    assert_eq!(b.ask(3, what).unwrap()[..2], [18, 1]);
    assert_eq!(b.ask(4, what), Err(Status::Nobody));
    assert_eq!(b.ask(0x13, what), Err(Status::Nobody));
    assert_eq!(b.ask(9, what), Err(Status::Nobody));
    let child = b.child.clone();
    b.machine.remove(&child);
    assert!(b.said().contains(&(3, Said::Gone)));
    assert_eq!(b.ask(3, what), Err(Status::Nobody));
    assert_eq!(b.port()[..2], [0, 1]);
}

#[test]
fn one_whose_ports_have_power() {
    let mut b = Bus::new(&[("port-power", "on")]);
    b.set(0x2301, 8);
    assert_eq!(b.port(), [0, 0, 0, 0]);
    b.set(0x2303, 8);
    assert_eq!(b.port(), [0, 1, 0, 0]);
    let then = b.machine.clock.now().after(RISES);
    b.machine.step(then).unwrap();
    assert_eq!(b.port(), [1, 1, 1, 0]);
    assert_eq!(b.machine.next_due(), None);
}
