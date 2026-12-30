// Own
//! The laws that every device keeps, tried with orders that nobody would think of. `trial::laws::<Serial>()` in the tests of a device is all that it takes, and a fuzzer calls `feed` with its bytes.
//!
//! Two of the same device go through the same orders. One is left alone. The other one is taken as bytes and put in another engine, or made to panic, whenever the bytes say. Nobody may tell them apart:
//! what they answer, their lines, their timers, what they have under way, their state, and the memory of the guest.
use crate::device::{Answer, Device, Input, Letters, Request, Reset, Tell};
use crate::keep::Made;
use crate::machine::{Door, Machine, Outside, Setup, Sink, Slot, Token};
use crate::memory::{Memory, Part};
use crate::packet::{Cut, Cutting, Packet, Work};
use crate::state::State;
use crate::words::Ns;
use crate::{Options, lock};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

const MEMORY: usize = 1 << 16;
/// What no state of a slow device should reach.
const MOST: usize = 16 << 20;

/// What the bytes of a fuzzer say, one after another; zeros after the end.
pub struct Orders<'a>(&'a [u8]);

impl Orders<'_> {
    fn number(&mut self, bytes: usize) -> u64 {
        let n = bytes.min(self.0.len());
        let (now, rest) = self.0.split_at(n);
        self.0 = rest;
        now.iter().fold(0, |n, b| n << 8 | u64::from(*b))
    }
    fn byte(&mut self) -> u8 {
        self.number(1) as u8
    }
    fn below(&mut self, most: usize) -> usize {
        if most <= 1 { 0 } else { self.number(if most > 256 { 4 } else { 1 }) as usize % most }
    }
}

/// All that a device did to the outside.
#[derive(Default)]
struct Seen {
    asked: Vec<(Token, Request)>,
    told: Vec<Tell>,
    lines: Vec<(u16, bool)>,
    sent: Vec<(u16, u64, u64)>,
}

struct Watching(Arc<Mutex<Seen>>);

impl Outside for Watching {
    fn ask(&mut self, token: Token, what: Request) -> Option<Answer> {
        lock(&self.0).asked.push((token, what));
        None
    }
    fn forget(&mut self, token: Token) {
        lock(&self.0).asked.retain(|(t, _)| *t != token);
    }
    fn tell(&mut self, what: Tell) {
        lock(&self.0).told.push(what);
    }
}
impl Sink for Watching {
    fn line(&self, line: u16, high: bool) {
        lock(&self.0).lines.push((line, high));
    }
    fn message(&self, line: u16, at: u64, data: u64) -> bool {
        lock(&self.0).sent.push((line, at, data));
        true
    }
}

/// A device in a machine of its own.
struct Side {
    machine: Arc<Machine>,
    slot: Arc<Slot>,
    door: Door,
    back: crate::Back,
    seen: Arc<Mutex<Seen>>,
    /// The one that it was made with. What is seen of it may be less, if the device has windows.
    memory: Memory,
}

impl Side {
    fn new<D: Device>(setup: &D::Setup, memory: Memory, now: Ns) -> Side {
        let machine = Machine::new(Setup { memory: memory.clone(), held: true, nobody_in_ports: 0xff, nobody: 0xff });
        machine.clock.set(now).unwrap();
        // The first of January of 2026, so that a date is the same each time.
        machine.clock.set_date(Some(Ns(1_767_225_600 * Ns::SECOND)));
        let slot = machine.add(D::NAME, Made::of::<D>(setup.clone()).unwrap()).unwrap();
        let seen = Arc::new(Mutex::new(Seen::default()));
        machine.watch_out(&slot, 0, u16::MAX, Arc::new(Watching(seen.clone())));
        let mut back = None;
        machine.set_outside(&slot, |b| {
            back = Some(b);
            Box::new(Watching(seen.clone()))
        });
        Side { door: machine.door(), machine, slot, back: back.unwrap(), seen, memory }
    }
    fn lines(&self) -> Vec<bool> {
        let mut l = self.slot.holds().0;
        // One that was never said is low.
        while l.last() == Some(&false) {
            l.pop();
        }
        l
    }
    fn timers(&self) -> Vec<Option<Ns>> {
        let mut t = self.slot.holds().1;
        while t.last() == Some(&None) {
            t.pop();
        }
        t
    }
    fn state(&self) -> Vec<u8> {
        self.machine.take_one(&self.slot)
    }
    fn asked(&self) -> Vec<(Token, Request)> {
        let mut a = lock(&self.seen).asked.clone();
        a.sort_by_key(|(t, _)| t.ask);
        a
    }
    /// What its state is unsure of was asked for by the other one, and it will be answered here.
    fn goes_on_with(&self, other: &Side) {
        let there = other.asked();
        for token in self.slot.under_way() {
            let mut seen = lock(&self.seen);
            if !seen.asked.iter().any(|(t, _)| *t == token)
                && let Some((_, what)) = there.iter().find(|(t, _)| t.ask == token.ask)
            {
                seen.asked.push((token, what.clone()));
            }
        }
    }
    fn memory(&self) -> Vec<u8> {
        let mut m = vec![0; MEMORY];
        self.memory.read(0, &mut m).unwrap();
        m
    }
}

fn memory(orders: &mut Orders<'_>) -> [Memory; 2] {
    let mut odd = orders.number(4) | 1;
    let bytes: Vec<u8> = (0..MEMORY)
        .map(|_| {
            odd = odd.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            (odd >> 56) as u8
        })
        .collect();
    [(); 2].map(|()| {
        let m = Memory::new(vec![Part { start: 0, len: MEMORY as u64, file: None, read_only: false }]).unwrap();
        m.write(0, &bytes).unwrap();
        m
    })
}

enum Order {
    /// In which area. It is reached wherever it is.
    Read(u16, u64, usize),
    Write(u16, u64, Vec<u8>),
    Line(u16, bool),
    Message(u16, u64, u64),
    Step(u64),
    /// Which of those under way, and what.
    Answer(usize, Answer),
    Reset(Reset),
}

fn answer(what: &Request, orders: &mut Orders<'_>) -> Answer {
    if orders.byte() >= 0xf0 {
        return [Answer::Failed, Answer::Unknown, Answer::NoRoom][orders.below(3)].clone();
    }
    match what {
        Request::Listen { most } => match orders.byte() {
            0..0x10 => Answer::Break,
            _ => {
                let n = 1 + orders.below(usize::from(*most).min(32));
                Answer::Letters(Letters::of(&(0..n).map(|_| orders.byte()).collect::<Vec<u8>>()))
            }
        },
        Request::Signals { .. } => Answer::Signals(orders.byte()),
        Request::Input { .. } => {
            let n = orders.below(4);
            Answer::Input((0..n).map(|_| input(orders)).collect())
        }
        Request::Read { len, .. } => Answer::Bytes((0..*len).map(|n| n as u8 ^ orders.byte()).collect()),
        Request::Receive { to } => {
            let n = to.len_all() as usize;
            // Now and then more than there was room for.
            Answer::Filled(if orders.byte() < 8 { n as u32 | 1 << 20 } else { orders.below(n.min(1 << 16) + 1) as u32 })
        }
        Request::Medium { .. } if orders.byte() < 0x20 => Answer::OpenPlease { force: orders.byte() & 1 == 1 },
        Request::Medium { .. } => {
            let bytes = [None, Some(orders.number(8)), Some(1_474_560), Some(737_280)][orders.below(4)];
            Answer::Medium { change: orders.number(8), bytes, read_only: orders.byte() & 1 == 1 }
        }
        Request::Hear { most, .. } => Answer::Packets((0..1 + orders.below(usize::from(*most).min(8))).map(|_| packet(orders)).collect()),
        Request::Link { .. } => Answer::Link(orders.byte() & 1 == 1),
        Request::Of { what, .. } => answer(what, orders),
        _ => Answer::Done,
    }
}

/// Also with work that was not wanted, or that makes no sense.
fn packet(orders: &mut Orders<'_>) -> Packet {
    let len = if orders.byte() < 0xf0 { orders.below(2000) } else { orders.below(70_000) };
    let first = orders.number(8);
    // Its beginning is of the orders, where the addresses and the kinds are.
    let bytes = (0..len).map(|n| if n < 64 { orders.byte() } else { (first >> (n % 8 * 8)) as u8 ^ n as u8 }).collect::<Vec<u8>>().into();
    let what = orders.byte();
    let mut two = || (orders.number(2) as u16, orders.number(2) as u16);
    let sum = (what & 1 == 1).then(&mut two);
    let cut = (what & 6 == 6).then(|| {
        let (head, size) = two();
        Cut { kind: [Cutting::Tcp4, Cutting::Tcp6, Cutting::Udp, Cutting::Fragments][usize::from(what >> 6)], ecn: what & 8 != 0, head, size }
    });
    Packet { bytes, work: Work { sum, cut, good: what & 16 != 0 } }
}

/// Also of a kind that was not asked for.
fn input(orders: &mut Orders<'_>) -> Input {
    fn far(orders: &mut Orders<'_>) -> i32 {
        if orders.byte() < 0xc0 { i32::from(orders.byte() as i8) } else { orders.number(4) as i32 }
    }
    match orders.below(5) {
        0 => Input::Key { usage: if orders.byte() < 0xc0 { 7 << 16 | u32::from(orders.byte()) } else { orders.number(4) as u32 }, down: orders.byte() & 1 == 1 },
        1 => Input::Move { right: far(orders), down: far(orders) },
        2 => Input::At { x: orders.number(2) as u16, y: orders.number(2) as u16 },
        3 => Input::Button { button: orders.byte() >> 5, down: orders.byte() & 1 == 1 },
        _ => Input::Wheel { away: far(orders), right: far(orders) },
    }
}

impl Order {
    fn next(orders: &mut Orders<'_>, side: &Side) -> Order {
        let shape = side.slot.shape();
        let kind = orders.byte();
        match kind {
            0..160 if !shape.areas.is_empty() => {
                let n = orders.below(shape.areas.len());
                let a = &shape.areas[n];
                // The first registers are the ones where things happen.
                let near = if orders.byte() < 0xe0 { a.size.min(64) } else { a.size };
                let at = orders.below(usize::try_from(near).unwrap_or(usize::MAX)) as u64;
                let len = [a.works.1.bytes(), a.works.0.bytes(), 1, 2, 4, 8, 3, 16][(orders.byte() >> 3) as usize / 4];
                let area = n as u16;
                if kind < 70 { Order::Read(area, at, len) } else { Order::Write(area, at, (0..len).map(|_| orders.byte()).collect()) }
            }
            160..176 if !shape.lines_in.is_empty() => {
                let l = &shape.lines_in[orders.below(shape.lines_in.len())];
                let line = l.first + orders.below(l.count.into()) as u16;
                match orders.byte() {
                    n @ 0..0xc0 => Order::Line(line, n & 1 == 1),
                    n @ 0xc0..0xe0 => Order::Message(line, orders.number(2), (n & 31).into()),
                    _ => Order::Message(line, orders.number(8), orders.number(8)),
                }
            }
            176..208 => Order::Step(match (orders.byte(), side.machine.next_due()) {
                // Exactly until the next thing, or one before.
                (0..100, Some(at)) => at.since(side.machine.clock.now()),
                (100..130, Some(at)) => at.since(side.machine.clock.now()).saturating_sub(1),
                (n, _) => 1 << (n % 34),
            }),
            208..252 => {
                let asked = side.asked();
                if asked.is_empty() {
                    return Order::Step(0);
                }
                let n = orders.below(asked.len());
                Order::Answer(n, answer(&asked[n].1, orders))
            }
            252..254 => Order::Reset([Reset::Machine, Reset::Bus][orders.below(2)]),
            _ => Order::Step(1),
        }
    }
    /// What it answers is all that a guest sees of it at once.
    fn to(&self, side: &mut Side) -> Vec<u8> {
        match self {
            Order::Read(area, at, len) => {
                let mut out = vec![0; *len];
                side.door.reach(&side.slot, *area, *at, Ok(&mut out));
                return out;
            }
            Order::Write(area, at, bytes) => side.door.reach(&side.slot, *area, *at, Err(bytes)),
            Order::Line(line, high) => {
                side.machine.set_line(&side.slot, *line, *high);
                // Said twice, it changes nothing.
                let before = side.state();
                side.machine.set_line(&side.slot, *line, *high);
                assert_eq!(before, side.state(), "a line that did not change was taken for one that did");
            }
            Order::Message(line, at, data) => side.machine.message(&side.slot, *line, *at, *data),
            Order::Step(by) => {
                let now = side.machine.clock.now();
                side.machine.step(now.after((*by).min(1 << 40))).unwrap();
            }
            Order::Answer(n, answer) => {
                let mut asked = side.asked();
                if *n < asked.len() {
                    let (token, _) = asked.remove(*n);
                    lock(&side.seen).asked.retain(|(t, _)| *t != token);
                    side.back.answer(token, answer.clone());
                }
            }
            Order::Reset(why) => side.machine.reset(&side.slot, *why),
        }
        Vec::new()
    }
}

/// One that was never said is as it is at the beginning.
fn alike<T: PartialEq + Clone + Default>(a: &[T], b: &[T]) -> bool {
    let of = |l: &[T], n: usize| l.get(n).cloned().unwrap_or_default();
    (0..a.len().max(b.len())).all(|n| of(a, n) == of(b, n))
}

/// Whether nobody can tell one from the other. `numbers`: also by the numbers of their requests and by their state.
fn same(a: &Side, b: &Side, numbers: bool, when: &str) {
    assert_eq!(a.lines(), b.lines(), "their lines, {when}");
    assert_eq!(a.timers(), b.timers(), "their timers, {when}");
    let ((x, ranks), (y, others)) = (a.slot.places(), b.slot.places());
    assert!(alike(&x, &y) && alike(&ranks, &others), "where their areas are, {when}: {x:?} {ranks:?}, and {y:?} {others:?}");
    let (x, y) = (a.slot.windows(), b.slot.windows());
    assert!(alike(&x, &y), "their windows, {when}: {x:?}, and {y:?}");
    let asked = |s: &Side| s.asked().into_iter().map(|(t, r)| (if numbers { t.ask.0 } else { 0 }, r)).collect::<Vec<_>>();
    assert_eq!(asked(a), asked(b), "what they have under way, {when}");
    assert_eq!(a.slot.under_way().len(), a.asked().len(), "one that nobody knows is under way, {when}");
    if numbers {
        let state = a.state();
        assert!(state.len() < MOST, "its state grew to {} bytes, {when}", state.len());
        assert_eq!(state, b.state(), "their states, {when}");
    }
}

/// Goes through some orders, and ends in a panic if a law is broken.
pub fn trial<D: Device>(setup: &D::Setup, bytes: &[u8]) {
    let mut orders = Orders(bytes);
    let [one, other] = memory(&mut orders);
    let mut a = Side::new::<D>(setup, one, Ns(0));
    let mut b = Side::new::<D>(setup, other, Ns(0));
    a.machine.reset(&a.slot, Reset::On);
    b.machine.reset(&b.slot, Reset::On);
    same(&a, &b, true, "when they begin");
    let mut panics = 0;
    let mut n = 0;
    while !orders.0.is_empty() {
        n += 1;
        let how = orders.byte();
        let order = Order::next(&mut orders, &a);
        let when = format!("after order {n}");
        if how < 48 {
            // Another engine goes on with it.
            let state = b.state();
            let mut c = Side::new::<D>(setup, b.memory.clone(), b.machine.clock.now());
            c.machine.keeps.store(true, Ordering::Relaxed);
            c.machine.put(&[(D::NAME.into(), state)]).unwrap();
            c.goes_on_with(&b);
            assert_eq!(c.slot.spent().failures, 0, "it failed with its own state, {when}");
            assert_eq!(b.slot.spent().failures, panics, "it panicked by itself, {when}");
            panics = 0;
            same(&b, &c, true, &format!("before and after going from one engine to another, {when}"));
            std::mem::swap(&mut b, &mut c);
        } else if how < 96 {
            b.slot.trip(Some(u32::from(how) % 12));
        }
        for s in [&a, &b] {
            let mut seen = lock(&s.seen);
            seen.told.clear();
            seen.lines.clear();
            seen.sent.clear();
        }
        let (x, y) = (order.to(&mut a), order.to(&mut b));
        panics += u32::from((48..96).contains(&how) && b.slot.trip(None));
        assert_eq!(x, y, "what they answer, {when}");
        same(&a, &b, true, &when);
        // What was sent and has gone, in the same order. A panic says again what is the same if it is said twice.
        assert_eq!(lock(&a.seen).lines, lock(&b.seen).lines, "how their lines moved, {when}");
        assert_eq!(lock(&a.seen).sent, lock(&b.seen).sent, "what they sent, {when}");
        let said = lock(&b.seen).told.clone();
        let mut said = said.iter();
        assert!(lock(&a.seen).told.iter().all(|t| said.any(|s| s == t)), "what they said, {when}");
        assert_eq!((a.slot.spent().failures, b.slot.spent().failures), (0, panics), "it panicked by itself, {when}");
        assert_eq!(b.slot.spent().left_out, 0, "{when}");
    }
    assert!(a.memory() == b.memory(), "the memory of the guest is not the same");
    // Here nobody knows whether what it was unsure of was done. And a state that somebody changed is refused, or the device goes on with it without a panic.
    let mut state = a.state();
    let mut odd = Orders(bytes);
    for n in 0..5 {
        if n > 0 {
            let at = odd.number(2) as usize % state.len();
            state[at] = odd.byte();
        }
        let mut c = Side::new::<D>(setup, a.memory.clone(), a.machine.clock.now());
        if c.machine.put(&[(D::NAME.into(), state.clone())]).is_ok() {
            let mut more = Orders(&bytes[..bytes.len().min(400)]);
            while !more.0.is_empty() {
                let order = Order::next(&mut more, &c);
                order.to(&mut c);
            }
        }
        assert_eq!(c.slot.spent().failures, 0, "it panicked with a state that was accepted, {}", if n > 0 { "and is wrong" } else { "without what was under way" });
    }
}

/// After a reset nobody can tell a device from a new one.
pub fn reset<D: Device>(setup: &D::Setup, bytes: &[u8]) {
    let (first, then) = bytes.split_at(bytes.len() / 2);
    let mut orders = Orders(first);
    let [one, other] = memory(&mut orders);
    let mut a = Side::new::<D>(setup, one, Ns(0));
    a.machine.reset(&a.slot, Reset::On);
    while !orders.0.is_empty() {
        Order::next(&mut orders, &a).to(&mut a);
    }
    a.machine.reset(&a.slot, Reset::Machine);
    let mut b = Side::new::<D>(setup, other, a.machine.clock.now());
    b.memory.write(0, &a.memory()).unwrap();
    b.machine.reset(&b.slot, Reset::On);
    same(&a, &b, false, "after a reset");
    let mut orders = Orders(then);
    let mut n = 0;
    while !orders.0.is_empty() {
        n += 1;
        let order = Order::next(&mut orders, &a);
        assert_eq!(order.to(&mut a), order.to(&mut b), "what they answer, {n} after a reset");
        same(&a, &b, false, &format!("{n} after a reset"));
    }
}

/// Some thousands of ways, the same ones each time. With LAWS=N, as many as that.
pub fn laws<D: Device>(setup: &D::Setup) {
    let rounds = std::env::var("LAWS").ok().and_then(|n| n.parse().ok()).unwrap_or(1500);
    let mut odd = 0x2545_f491_4f6c_dd1du64;
    for n in 0..rounds {
        let len = 16 + (n % 40) * 40;
        let bytes: Vec<u8> = (0..len)
            .map(|_| {
                odd ^= odd << 13;
                odd ^= odd >> 7;
                odd ^= odd << 17;
                (odd >> 32) as u8
            })
            .collect();
        let bad = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial::<D>(setup, &bytes);
            if !D::OUTLIVES_RESET {
                reset::<D>(setup, &bytes);
            }
        }));
        assert!(bad.is_ok(), "{} broke a law in round {n}: it is said above", D::NAME);
    }
}

/// The same, for a fuzzer, with the options that a device has by itself.
pub fn feed<D: Device>(bytes: &[u8]) {
    let setup = D::setup(&Options::default()).unwrap();
    trial::<D>(&setup, bytes);
    if !D::OUTLIVES_RESET {
        reset::<D>(&setup, bytes);
    }
}

/// The states that earlier versions wrote are still read. They stay in the repository, in sixteen, one file for each version: `states/1.hex`. The last one has to be that of now.
pub fn old_states<D: Device>(setup: &D::Setup, files: &[&str]) {
    let side = Side::new::<D>(setup, Memory::default(), Ns(0));
    side.machine.reset(&side.slot, Reset::On);
    let now = side.state();
    let mut newest = 0;
    for file in files {
        let digits: Vec<u8> = file.bytes().filter(u8::is_ascii_hexdigit).collect();
        let bytes: Vec<u8> = digits.chunks(2).map(|d| u8::from_str_radix(std::str::from_utf8(d).unwrap(), 16).unwrap()).collect();
        if bytes.is_empty() {
            continue;
        }
        side.machine.put(&[(D::NAME.into(), bytes.clone())]).unwrap();
        // The version goes after the name.
        let at = 2 + D::State::NAME.len();
        newest = newest.max(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
    }
    let hex: String = now.iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(newest, D::State::VERSION, "states/{}.hex is missing. One, of a device that has just been turned on: {hex}", D::State::VERSION);
}
