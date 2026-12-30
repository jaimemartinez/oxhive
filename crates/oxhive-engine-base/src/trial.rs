// Own
//! The laws that every device keeps, tried with orders that nobody would think of. `trial::laws::<Serial>()` in the tests of a device is all that it takes, and a fuzzer calls `feed` with its bytes.
//!
//! Two of the same device go through the same orders. One is left alone. The other one is taken as bytes and put in another engine, or made to panic, whenever the bytes say. Nobody may tell them apart:
//! what they answer, their lines, their timers, what they have under way, their state, and the memory of the guest.
use crate::clock::Dates;
use crate::device::{Answer, Area, Cx, Device, Input, Letters, Request, Reset, Shape, Tell, Tpm};
use crate::keep::Made;
use crate::machine::{Door, Machine, Outside, Setup, Sink, Slot, Token};
use crate::memory::{Memory, PAGE, Part, written_in};
use crate::packet::{Arrived, Cut, Cutting, FIRST, Packet, Work};
use crate::secret::Secret;
use crate::state::State;
use crate::words::{Ns, Place, Refused, Size, Space};
use crate::{Options, lock};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// The last one that was forgotten.
    gone: Option<Token>,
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
        let mut seen = lock(&self.0);
        seen.asked.retain(|(t, _)| *t != token);
        seen.gone = Some(token);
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
        machine.clock.set_dates(Dates::Machine(Ns(1_767_225_600 * Ns::SECOND)));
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
    /// What there is in the memory that the device brings, a piece at a time.
    fn own(&self) -> impl Iterator<Item = (u64, Vec<u8>)> {
        let memory = self.slot.memory();
        let pieces = memory.into_iter().flat_map(|m| m.pieces().flat_map(|(at, lent, _)| (0..lent.len()).step_by(MEMORY).map(move |n| (at + n as u64, (lent.len() - n).min(MEMORY)))));
        pieces.map(move |(at, len)| {
            let mut b = vec![0; len];
            memory.unwrap().read(at, &mut b).unwrap();
            (at, b)
        })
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
        // In two parts that touch, so that something goes from one to the other.
        let half = MEMORY as u64 / 2;
        let m = Memory::new([0, half].map(|start| Part { start, len: half, file: None, read_only: false }).into()).unwrap();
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
        Request::Receive { to } | Request::Serve { to, .. } => {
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
        // Now and then none, or with more buffers than there were, each one or only all together, or longer than they are.
        Request::Into { pieces, counts, .. } => {
            let (mut pieces, mut left, mut all) = (pieces.iter(), counts.iter(), Vec::new());
            for _ in 0..orders.below(5) {
                let n = 1 + orders.below(4);
                let room: u64 = left.by_ref().take(n).map(|c| pieces.by_ref().take((*c).into()).map(|p| u64::from(p.1)).sum::<u64>()).sum();
                let p = packet(orders);
                let mut first = [0; FIRST];
                first.iter_mut().zip(&p.bytes[..]).for_each(|(to, b)| *to = *b);
                let (len, buffers) = match orders.byte() {
                    0..0x10 => (orders.number(4) as u32, n as u16),
                    0x10..0x20 => (p.bytes.len() as u32, orders.number(2) as u16),
                    _ => ((p.bytes.len() as u64).min(room) as u32, n as u16),
                };
                all.push(Arrived { first, len, buffers, work: p.work });
            }
            Answer::Went(all.into())
        }
        // Now and then more or less than there are, and places that cannot be.
        Request::Lend { queues, .. } if !queues.is_empty() => {
            let n = if orders.byte() < 0x20 { orders.below(4) } else { queues.len() };
            let near = orders.byte() < 0x80;
            Answer::Places((0..n).map(|n| if near && n < queues.len() { queues[n].next } else { orders.number(4) as u32 }).collect())
        }
        Request::Tpm(Tpm::Begin { .. }) => Answer::Began { measured: orders.byte() & 1 == 1 },
        Request::Tpm(Tpm::Order { most, .. }) => {
            // Also with less than a header, and with more than there is room for.
            let most = if orders.byte() < 0xf0 { 64 } else { 2 * *most as usize + 1 };
            let first = orders.number(8);
            Answer::Secret(Secret::of(&(0..orders.below(most)).map(|n| (first >> (n % 8 * 8)) as u8 ^ n as u8).collect::<Vec<u8>>()))
        }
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
            Order::Message(line, at, data) => _ = side.machine.message(&side.slot, *line, *at, *data),
            Order::Step(by) => {
                let now = side.machine.clock.now();
                side.machine.step(now.after((*by).min(1 << 40))).unwrap();
            }
            Order::Answer(n, answer) => {
                // One that was forgotten may still have been on its way, and nobody is to see it.
                let gone = lock(&side.seen).gone.take();
                if let Some(token) = gone {
                    side.back.answer(token, answer.clone());
                }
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
    let (x, y) = (a.slot.closed(), b.slot.closed());
    assert!(alike(&x, &y), "the memory that they close, {when}: {x:?}, and {y:?}");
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
    let (mine, mut its) = (D::apart(setup), D::apart(setup));
    let mut a = Side::new::<D>(&mine, one, Ns(0));
    let mut b = Side::new::<D>(&its, other, Ns(0));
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
            its = D::apart(&its);
            let mut c = Side::new::<D>(&its, b.memory.clone(), b.machine.clock.now());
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
    assert!(a.own().eq(b.own()), "the memory that the device brings is not the same");
    // Here nobody knows whether what it was unsure of was done. And a state that somebody changed is refused, or the device goes on with it without a panic.
    let mut state = a.state();
    let mut odd = Orders(bytes);
    for n in 0..5 {
        if n > 0 {
            let at = odd.number(2) as usize % state.len();
            state[at] = odd.byte();
        }
        let mut c = Side::new::<D>(&D::apart(&mine), a.memory.clone(), a.machine.clock.now());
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
    let mine = D::apart(setup);
    let mut a = Side::new::<D>(&mine, one, Ns(0));
    a.machine.reset(&a.slot, Reset::On);
    while !orders.0.is_empty() {
        Order::next(&mut orders, &a).to(&mut a);
    }
    a.machine.reset(&a.slot, Reset::Machine);
    let mut b = Side::new::<D>(&D::apart(&mine), other, a.machine.clock.now());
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
    assert!(a.own().eq(b.own()), "the memory that the device brings is not the same some time after a reset");
}

crate::state! {
    struct TrapState: "trap", version 1 {
        nothing: bool,
    }
}
/// Registers in the middle of the memory of the guest. Only a processor reaches them: whoever else does has gone around.
struct Trap(TrapState, Arc<AtomicU64>);
impl Trap {
    const SIZE: u64 = 0x1000;
}
impl Device for Trap {
    const NAME: &'static str = "trap";
    type Setup = Arc<AtomicU64>;
    type State = TrapState;
    fn setup(_: &Options) -> Result<Self::Setup, Refused> {
        Ok(Arc::default())
    }
    fn new(reached: Self::Setup) -> Result<Self, Refused> {
        Ok(Trap(TrapState { nothing: false }, reached))
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("all", Trap::SIZE)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut TrapState {
        &mut self.0
    }
    fn resume(&mut self, _: &mut Cx) {}
    fn reset(&mut self, _: Reset, _: &mut Cx) {}
    fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
        self.1.fetch_add(1, Ordering::Relaxed);
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx) {
        self.1.fetch_add(1, Ordering::Relaxed);
    }
}

/// Whatever makes a device work (a processor, a timer, an answer, a line), it only reaches the memory of the guest as it is seen at that moment: not the registers that somebody has put over it, nor what is under them.
pub fn away<D: Device>(setup: &D::Setup, bytes: &[u8]) {
    let mut orders = Orders(bytes);
    let [memory, _] = memory(&mut orders);
    let mut a = Side::new::<D>(&D::apart(setup), memory, Ns(0));
    a.machine.reset(&a.slot, Reset::On);
    let reached = Arc::new(AtomicU64::new(0));
    let trap = a.machine.add("the trap", Made::of::<Trap>(reached.clone()).unwrap()).unwrap();
    // Over whatever window it has of its own.
    a.machine.rank(&trap, 0, i32::MAX);
    let under = |a: &Side, at: u64| {
        let mut b = vec![0; Trap::SIZE as usize];
        a.memory.read(at, &mut b).unwrap();
        b
    };
    let mut over: Option<(u64, Vec<u8>)> = None;
    let mut n = 0;
    while !orders.0.is_empty() {
        n += 1;
        if orders.byte() < 64 {
            let at = orders.below(MEMORY / Trap::SIZE as usize) as u64 * Trap::SIZE;
            a.machine.place(&trap, 0, Some((Space::MEMORY, at)));
            over = Some((at, under(&a, at)));
        }
        Order::next(&mut orders, &a).to(&mut a);
        assert_eq!(reached.load(Ordering::Relaxed), 0, "it reached the registers of another one, in order {n}");
        if let Some((at, before)) = &over {
            assert!(under(&a, *at) == *before, "it wrote in memory that is under registers, in order {n}");
        }
    }
}

/// Takes to a copy the pages that are marked, and nothing else.
fn carry(from: &Memory, to: &Memory) {
    const PIECE: usize = 64;
    for (start, bits) in from.changed() {
        for page in (0..bits.len() as u64 * 64).filter(|n| bits[(n / 64) as usize] >> (n % 64) & 1 == 1) {
            let at = start + page * PAGE;
            let mut all = [0; PAGE as usize];
            if from.read(at, &mut all).is_ok() {
                to.write(at, &all).unwrap();
                continue;
            }
            // The memory begins or ends in the middle of this page.
            for at in (at..at + PAGE).step_by(PIECE) {
                if from.read(at, &mut all[..PIECE]).is_ok() {
                    to.write(at, &all[..PIECE]).unwrap();
                }
            }
        }
    }
}

/// Every memory where a device writes goes with the machine: that of the guest, the one that it brings, and the one that whoever makes the machine puts in a space. One that it keeps and nobody knows of would stay behind.
pub fn declared<D: Device>(setup: &D::Setup, bytes: &[u8]) {
    let mut orders = Orders(bytes);
    let [memory, _] = memory(&mut orders);
    let setup = D::apart(setup);
    let elsewhere = D::elsewhere(&setup);
    let mut a = Side::new::<D>(&setup, memory, Ns(0));
    let mut written = written_in(|| a.machine.reset(&a.slot, Reset::On));
    while !orders.0.is_empty() {
        let next = Order::next(&mut orders, &a);
        written.append(&mut written_in(|| drop(next.to(&mut a))));
    }
    let all = a.machine.memories();
    all.iter().map(|(_, m)| m).chain(&elsewhere).chain([&a.memory]).flat_map(Memory::begins).for_each(|at| _ = written.remove(&at));
    assert!(written.is_empty(), "it writes in a memory that does not go with the machine: neither `memory` nor `elsewhere` says it");
}

/// While a machine moves, only the pages that are marked are taken again to the other side: nothing that a device writes, in the memory of the guest or in the one that it brings, goes round the marks.
pub fn marked<D: Device>(setup: &D::Setup, bytes: &[u8]) {
    let mut orders = Orders(bytes);
    let [memory, _] = memory(&mut orders);
    let mut a = Side::new::<D>(&D::apart(setup), memory, Ns(0));
    a.machine.reset(&a.slot, Reset::On);
    // The second half is put in the machine when the marks have already begun.
    let whole = a.memory.clone();
    a.memory = Memory::of(whole.stretches()[..1].iter().cloned());
    a.machine.set_memory(a.memory.clone());
    let mut all = vec![("the memory of the guest", a.memory.clone())];
    all.extend(a.slot.memory().map(|m| ("the memory that the device brings", m.clone())));
    let mut all: Vec<_> = all
        .into_iter()
        .map(|(name, m)| {
            m.log(true).unwrap();
            let copy = m.copied().unwrap();
            (name, m, copy)
        })
        .collect();
    let mut later = false;
    let half = orders.0.len() / 2;
    while !orders.0.is_empty() {
        if orders.0.len() <= half && !std::mem::replace(&mut later, true) {
            a.memory = whole.clone();
            a.machine.set_memory(whole.clone());
            all[0].1 = whole.clone();
            for s in &whole.stretches()[1..] {
                all[0].2.add(Part { start: s.start, len: s.len as u64, file: None, read_only: false }).unwrap();
            }
        }
        Order::next(&mut orders, &a).to(&mut a);
        all.iter().for_each(|(_, m, copy)| carry(m, copy));
    }
    for (name, m, copy) in &all {
        for (start, lent, _) in m.pieces() {
            for n in (0..lent.len()).step_by(MEMORY) {
                let (mut x, mut y) = (vec![0; (lent.len() - n).min(MEMORY)], vec![0; (lent.len() - n).min(MEMORY)]);
                m.read(start + n as u64, &mut x).unwrap();
                copy.read(start + n as u64, &mut y).unwrap();
                assert!(x == y, "something was written in {name} without a mark, from {:#x} on", start + n as u64);
            }
        }
        m.log(false).unwrap();
    }
}

/// A guest that asks for the same without rest, and nobody answers: what is kept for it comes to an end.
pub fn full<D: Device>(setup: &D::Setup) {
    let [memory, _] = memory(&mut Orders(&[]));
    let mut a = Side::new::<D>(&D::apart(setup), memory, Ns(0));
    let shape = a.slot.shape().areas.clone();
    for (n, area) in shape.iter().enumerate() {
        let len = area.works.1.bytes();
        for (at, value) in (0..area.size.min(64)).step_by(len).flat_map(|at| [(at, 0xff), (at, 1)]) {
            a.machine.reset(&a.slot, Reset::On);
            let mut size = 0;
            // One that is longer than the first ones has its end further on.
            for (round, times) in [4000, 1000, 100_000, 1000].into_iter().enumerate() {
                for _ in 0..times {
                    a.door.reach(&a.slot, n as u16, at, Err(&[value; 16][..len]));
                }
                let now = a.state().len() + a.slot.under_way().len() * 16;
                // A number that grows can have some letters more.
                if round % 2 == 1 && now < size + 500 {
                    break;
                }
                assert!(round < 3, "written without rest at {at:#x} of {}, what it keeps does not end: {now} bytes", area.name);
                size = now;
            }
        }
    }
}

/// The orders of a round.
fn any(round: usize, odd: &mut u64) -> Vec<u8> {
    (0..16 + (round % 40) * 40)
        .map(|_| {
            *odd ^= *odd << 13;
            *odd ^= *odd >> 7;
            *odd ^= *odd << 17;
            (*odd >> 32) as u8
        })
        .collect()
}

/// Some thousands of ways, the same ones each time. With LAWS=N, as many as that.
pub fn laws<D: Device>(setup: &D::Setup) {
    full::<D>(setup);
    let rounds = std::env::var("LAWS").ok().and_then(|n| n.parse().ok()).unwrap_or(1500);
    let mut odd = 0x2545_f491_4f6c_dd1du64;
    for n in 0..rounds {
        let bytes = any(n, &mut odd);
        let bad = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            trial::<D>(setup, &bytes);
            away::<D>(setup, &bytes);
            marked::<D>(setup, &bytes);
            declared::<D>(setup, &bytes);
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
    away::<D>(&setup, bytes);
    marked::<D>(&setup, bytes);
    declared::<D>(&setup, bytes);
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

#[cfg(test)]
mod tests {
    use super::*;

    crate::state! {
        struct WritesState: "writes", version 1 {
            to: u64,
        }
    }
    /// It writes where it is told, now or by its timer. One that keeps the memory of the first time does not see what is put over it later.
    struct Writes<const KEEPS: bool>(WritesState, Option<Memory>);
    impl<const KEEPS: bool> Writes<KEEPS> {
        fn write_there(&mut self, cx: &mut Cx) {
            let now = cx.memory().clone();
            let to = if KEEPS { self.1.get_or_insert(now) } else { &now };
            let _ = to.write(self.0.to % MEMORY as u64, &[0x5a; 3]);
        }
    }
    impl<const KEEPS: bool> Device for Writes<KEEPS> {
        const NAME: &'static str = "writes";
        type Setup = ();
        type State = WritesState;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(Writes(WritesState { to: 0 }, None))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 16)], lines_in: vec![], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut WritesState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {
            self.0.to = 0;
        }
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
            self.0.to = value;
            if place.at < 8 {
                self.write_there(cx);
            } else {
                let at = cx.now().after(1000);
                cx.wake(0, Some(at));
            }
        }
        fn due(&mut self, _: u16, cx: &mut Cx) {
            self.write_there(cx);
        }
    }

    crate::state! {
        struct KeepsState: "keeps", version 1 {
            row: Vec<u8>,
        }
    }
    struct Keeps<const MOST: usize>(KeepsState);
    impl<const MOST: usize> Device for Keeps<MOST> {
        const NAME: &'static str = "keeps";
        type Setup = ();
        type State = KeepsState;
        fn setup(_: &Options) -> Result<(), Refused> {
            Ok(())
        }
        fn new((): ()) -> Result<Self, Refused> {
            Ok(Keeps(KeepsState { row: vec![] }))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 1)], lines_in: vec![], lines_out: vec![] }
        }
        fn state(&mut self) -> &mut KeepsState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {
            self.0.row.clear();
        }
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, _: Place, _: Size, value: u64, _: &mut Cx) {
            if self.0.row.len() < MOST {
                self.0.row.push(value as u8);
            }
        }
    }

    #[test]
    fn a_row_without_an_end_is_found() {
        full::<Keeps<16>>(&());
        full::<Keeps<10_000>>(&());
        assert!(std::panic::catch_unwind(|| full::<Keeps<{ usize::MAX }>>(&())).is_err());
    }

    crate::state! {
        struct TurnsState: "turns", version 1 {
            writes: u8,
        }
    }
    /// It turns bits of a memory that it brings: done twice in the same one, it is seen.
    struct Turns(TurnsState, Memory);
    impl Device for Turns {
        const NAME: &'static str = "turns";
        type Setup = Memory;
        type State = TurnsState;
        fn setup(_: &Options) -> Result<Memory, Refused> {
            Memory::new(vec![Part { start: 0, len: 4096, file: None, read_only: false }])
        }
        fn new(memory: Memory) -> Result<Self, Refused> {
            Ok(Turns(TurnsState { writes: 0 }, memory))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 4).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
        }
        fn memory(&self) -> Option<Memory> {
            Some(self.1.clone())
        }
        fn apart(memory: &Memory) -> Memory {
            memory.copied().unwrap()
        }
        fn state(&mut self) -> &mut TurnsState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {
            self.0.writes = 0;
        }
        fn read(&mut self, place: Place, _: Size, _: &mut Cx) -> u64 {
            self.1.load_u8(place.at).unwrap().into()
        }
        fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
            self.0.writes = self.0.writes.wrapping_add(1);
            self.1.store_u8(place.at, self.1.load_u8(place.at).unwrap() ^ value as u8).unwrap();
        }
    }

    #[test]
    fn each_one_has_its_memory() {
        let memory = Turns::setup(&Options::default()).unwrap();
        laws::<Turns>(&memory);
        assert!((0..4).all(|at| memory.load_u8(at) == Ok(0)), "the laws leave that of the setup as it was");
    }

    crate::state! {
        struct TwiceState: "twice", version 1 {
            nothing: bool,
        }
    }
    /// The memory that it brings is seen in two ways, and only one of them is told to whoever moves the machine. `ROUND`: it writes by the other one.
    struct Twice<const ROUND: bool>(TwiceState, [Memory; 2]);
    impl<const ROUND: bool> Device for Twice<ROUND> {
        const NAME: &'static str = "twice";
        type Setup = [Memory; 2];
        type State = TwiceState;
        fn setup(_: &Options) -> Result<[Memory; 2], Refused> {
            static MADE: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!("twice-{}-{}", std::process::id(), MADE.fetch_add(1, Ordering::Relaxed)));
            let file = std::fs::File::options().read(true).write(true).create_new(true).open(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            file.set_len(8192).unwrap();
            let one = || Memory::new(vec![Part { start: 0, len: 8192, file: Some((file.try_clone().unwrap().into(), 0)), read_only: false }]);
            Ok([one()?, one()?])
        }
        fn new(memory: [Memory; 2]) -> Result<Self, Refused> {
            Ok(Twice(TwiceState { nothing: false }, memory))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 8192).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
        }
        fn memory(&self) -> Option<Memory> {
            Some(self.1[0].clone())
        }
        fn state(&mut self) -> &mut TwiceState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
            self.1[usize::from(ROUND)].store_u8(place.at, value as u8).unwrap();
        }
    }

    #[test]
    fn whoever_goes_round_the_marks_is_found() {
        fn found<const ROUND: bool>() -> bool {
            let mut odd = 0x2545_f491_4f6c_dd1du64;
            (0..100).any(|n| {
                let bytes = any(n, &mut odd);
                std::panic::catch_unwind(|| marked::<Twice<ROUND>>(&Twice::<ROUND>::setup(&Options::default()).unwrap(), &bytes)).is_err()
            })
        }
        assert!(!found::<false>(), "each write is marked");
        assert!(found::<true>(), "a write that nobody marks is not on the other side");
    }

    /// It keeps a memory. `SAYS`: whoever moves the machine knows of it.
    struct Hides<const SAYS: bool>(TwiceState, Memory);
    impl<const SAYS: bool> Device for Hides<SAYS> {
        const NAME: &'static str = "hides";
        type Setup = Memory;
        type State = TwiceState;
        fn setup(_: &Options) -> Result<Memory, Refused> {
            Memory::new(vec![Part { start: 0, len: 4096, file: None, read_only: false }])
        }
        fn new(memory: Memory) -> Result<Self, Refused> {
            Ok(Hides(TwiceState { nothing: false }, memory))
        }
        fn shape(&self) -> Shape {
            Shape { areas: vec![Area::new("all", 4096).works(Size::One, Size::One)], lines_in: vec![], lines_out: vec![] }
        }
        fn elsewhere(memory: &Memory) -> Vec<Memory> {
            if SAYS { vec![memory.clone()] } else { vec![] }
        }
        fn state(&mut self) -> &mut TwiceState {
            &mut self.0
        }
        fn resume(&mut self, _: &mut Cx) {}
        fn reset(&mut self, _: Reset, _: &mut Cx) {}
        fn read(&mut self, _: Place, _: Size, _: &mut Cx) -> u64 {
            0
        }
        fn write(&mut self, place: Place, _: Size, value: u64, _: &mut Cx) {
            self.1.store_u8(place.at, value as u8).unwrap();
        }
    }

    #[test]
    fn a_memory_that_nobody_knows_of_is_found() {
        fn found<const SAYS: bool>() -> bool {
            let mut odd = 0x2545_f491_4f6c_dd1du64;
            (0..100).any(|n| {
                let bytes = any(n, &mut odd);
                std::panic::catch_unwind(|| declared::<Hides<SAYS>>(&Hides::<SAYS>::setup(&Options::default()).unwrap(), &bytes)).is_err()
            })
        }
        assert!(!found::<true>(), "it goes with the machine");
        assert!(found::<false>(), "it would stay behind");
    }

    #[test]
    fn whoever_goes_around_is_found() {
        fn found<const KEEPS: bool>() -> bool {
            let mut odd = 0x2545_f491_4f6c_dd1du64;
            (0..200).any(|n| {
                let bytes = any(n, &mut odd);
                std::panic::catch_unwind(|| away::<Writes<KEEPS>>(&(), &bytes)).is_err()
            })
        }
        assert!(!found::<false>(), "one that looks at the memory each time does nothing wrong");
        assert!(found::<true>(), "one that keeps the memory from before writes under the registers");
    }
}

/// What was read more than once of the memory of the guest in one call: what was looked at the first time may be another thing the second. Each one is an address and how many times. Only what this thread reads is seen, and not what goes by `lend`.
pub fn read_twice(call: impl FnOnce()) -> Vec<(u64, usize)> {
    let mut times = std::collections::BTreeMap::new();
    for (at, len) in crate::memory::notes::reads(call) {
        for n in 0..len {
            *times.entry(at.wrapping_add(n)).or_insert(0) += 1;
        }
    }
    times.into_iter().filter(|(_, n)| *n > 1).collect()
}

#[test]
fn what_is_read_twice_is_seen() {
    use crate::memory::{Memory, Part};
    let m = Memory::new(vec![Part { start: 0, len: 4096, file: None, read_only: false }]).unwrap();
    let mut b = [0; 8];
    assert_eq!(read_twice(|| m.read(0, &mut b).unwrap()), []);
    let twice = read_twice(|| {
        m.read(16, &mut b).unwrap();
        m.load_u16(22).unwrap();
        m.load_u32(24).unwrap();
    });
    assert_eq!(twice, [(22, 2), (23, 2)]);
}
