// From: hw/usb/core.c
// From: include/hw/usb.h
// Spec: docs/engine-specs/usb-devices.md
// Public: Universal Serial Bus Specification 2.0, USB-IF, April 2000, chapters 8 and 9
//
// Release 10.0.16 of QEMU. The first one says: "2008 Generic packet handler rewrite by Max Krasnyansky".
//
// Copyright (c) 2005 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What a device of USB is, and what makes a device of the engine of it.
use crate::describe::{Description, Face, MICROSOFT};
use crate::wire::{self, Order, PACKETS, PIECES, Packet, Piece, Request, Said, Speed, Status, Way};
use oxhive_engine_base::state::{Bytes, Reading, Writing};
use oxhive_engine_base::{Answer, Ask, Beyond, Cx, Device, Lines, Memory, Ns, Opt, Options, Place, Refused, Reset, Shape, Size, State, Tell, Value, choice, state};

/// How a device answers a packet, or a request of its end 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reply {
    /// So many bytes went. Of a request that takes something from the device, the number does not count: it is what there is in `data`.
    Done(u32),
    /// Nothing now. Of a request it is a stall.
    Nothing,
    Stall,
    /// It had more than was asked for.
    Babble,
    Failed,
    /// Later, with [`Wire::finish`]. Until then its pieces are in [`Wire::waiting`].
    Later,
}

/// A packet for one of the ends of a device that are not the first one.
#[derive(Clone, Copy, Debug)]
pub struct Asked<'a> {
    pub packet: Packet,
    pub pieces: &'a [Piece],
}

/// The bytes of a packet: pieces of the memory of the guest one after another.
struct Data<'a> {
    pieces: &'a [Piece],
    memory: &'a Memory,
}

impl Data<'_> {
    /// What goes with each piece, from one of the bytes on.
    fn each(&self, mut from: u64, mut count: usize, mut with: impl FnMut(&Piece, u64, std::ops::Range<usize>) -> Result<(), Beyond>) -> Result<usize, Beyond> {
        let mut done = 0;
        for p in self.pieces {
            let len = u64::from(p.len());
            if from >= len {
                from -= len;
                continue;
            }
            let n = usize::try_from(len - from).unwrap_or(usize::MAX).min(count);
            if n == 0 {
                break;
            }
            with(p, from, done..done + n)?;
            (from, done, count) = (0, done + n, count - n);
        }
        Ok(done)
    }
    /// Those that there are from one of them on, up to as many as `out` has.
    fn take(&self, from: u64, out: &mut [u8]) -> Result<usize, Beyond> {
        let count = out.len();
        self.each(from, count, |p, at, to| match p {
            Piece::Memory { at: start, .. } => self.memory.read(start.checked_add(at).ok_or(Beyond)?, &mut out[to]),
            Piece::Bytes { bytes, .. } => {
                let at = at as usize;
                let len = to.len();
                out[to].copy_from_slice(&bytes[at..at + len]);
                Ok(())
            }
            Piece::Back { .. } => Err(Beyond),
        })
    }
    /// How many of them had room, from one on.
    fn put(&self, from: u64, bytes: &[u8]) -> Result<usize, Beyond> {
        self.each(from, bytes.len(), |p, at, from| match p {
            Piece::Memory { at: start, .. } => self.memory.write(start.checked_add(at).ok_or(Beyond)?, &bytes[from]),
            // Those came in the order: there is nowhere to put anything.
            Piece::Bytes { .. } => Err(Beyond),
            // These are kept by who calls.
            Piece::Back { .. } => Ok(()),
        })
    }
}
/// How many bytes they are.
pub fn len(pieces: &[Piece]) -> u64 {
    pieces.iter().map(|p| u64::from(p.len())).sum()
}

/// A device of USB. It is written as one of the engine ([`Device`]), and what is the same in all of them (where it is plugged, its address, the standard requests, its end 0 step by step) is seen to by [`Usb`].
pub trait Gadget: Send + Sized + 'static {
    const NAME: &'static str;
    type Setup: Clone + Send + 'static;
    /// Only what is its own.
    type State: State;
    /// As in [`Device::OUTLIVES_RESET`].
    const OUTLIVES_RESET: bool = false;
    const OPTIONS: &'static [Opt] = &[];
    fn setup(options: &Options) -> Result<Self::Setup, Refused>;
    fn new(setup: Self::Setup) -> Result<Self, Refused>;
    /// It is asked once.
    fn about(&self) -> Description;
    fn state(&mut self) -> &mut Self::State;
    fn check(&self, _state: &Self::State) -> Result<(), Refused> {
        Ok(())
    }
    /// Whether it is plugged. Of nearly all it is; one that goes and comes changes this in [`Gadget::answered`], and all that it had under way is forgotten with [`Gadget::port_reset`].
    fn is_there(&self) -> bool {
        true
    }
    /// For one that is somewhere else, and that describes itself: at which speeds it goes now, a bit for each. Then [`Gadget::about`] says nothing, and all the requests but that of its address are for the device.
    fn speeds(&self) -> Option<u8> {
        None
    }
    /// Of one that describes itself, whether an end goes by the clock.
    fn timed(&self, _way: Way, _end: u8) -> Option<bool> {
        None
    }
    /// Lines of its own: those that enter it are numbered from [`Usb::IN`] on, and those that leave it from [`Usb::OUT`] on.
    fn lines(&self) -> [Vec<Lines>; 2] {
        [vec![], vec![]]
    }
    /// As in [`Device::resume`]. What it has in [`Wire::waiting`] is still to be answered.
    fn resume(&mut self, cx: &mut Wire<'_, '_>);
    fn reset(&mut self, why: Reset, cx: &mut Wire<'_, '_>);
    /// Its port was reset: nobody waits for what it had under way. It forgets that, and is as after a reset for its guest.
    fn port_reset(&mut self, cx: &mut Wire<'_, '_>);

    /// Whether nothing that it had under way before [`Gadget::port_reset`] may still write in the memory of the guest. Until then the guest is not told that its port was reset.
    fn is_quiet(&self) -> bool {
        true
    }

    /// A request that is not one of those that all devices answer alike. What it takes from the device goes in `data`, that comes empty; what it brings is there. `number` is that of [`Wire::finish`].
    fn request(&mut self, _r: Request, _data: &mut Vec<u8>, _number: u32, _cx: &mut Wire<'_, '_>) -> Reply {
        Reply::Stall
    }
    fn packet(&mut self, _p: Asked<'_>, _cx: &mut Wire<'_, '_>) -> Reply {
        Reply::Stall
    }
    /// A packet that was left for later is in [`Wire::waiting`] now, and it may end.
    fn waits(&mut self, _number: u32, _cx: &mut Wire<'_, '_>) {}
    /// That packet is not wanted any more. True if it is over now; if not, it says so later with [`Wire::finish`], as it ended.
    fn cancel(&mut self, _number: u32, _cx: &mut Wire<'_, '_>) -> bool {
        true
    }
    /// The guest chose another configuration (`None`: all of it), or another alternative of an interface.
    fn chosen(&mut self, _face: Option<u8>, _cx: &mut Wire<'_, '_>) {}
    /// Something for a device behind this one. Only a hub has them.
    fn beyond(&mut self, at: u64, data: u64, cx: &mut Wire<'_, '_>) {
        cx.nobody(at, data);
    }
    fn line(&mut self, _line: u16, _high: bool, _cx: &mut Wire<'_, '_>) {}
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Wire<'_, '_>) {}
    fn due(&mut self, _timer: u16, _cx: &mut Wire<'_, '_>) {}
    fn answered(&mut self, _ask: Ask, _answer: &Answer, _cx: &mut Wire<'_, '_>) {}
}

choice! {
    /// Where a request of the end 0 is.
    pub enum Step {
        Idle = 0,
        /// It was asked, and the answer to its setup has not come.
        Asked = 1,
        Data = 2,
        /// Only its end is missing.
        End = 3,
    }
}

state! {
    /// A packet that waits for its device.
    pub struct Waits: "usb-packet", version 1 {
        pub number: u32,
        pub way: Way,
        pub end: u8,
        pub stream: u16,
        whole: bool,
        pub pieces: Vec<Piece>,
    }
}

state! {
    /// What is the same in all the devices.
    pub struct UsbState: "usb-device", version 1 {
        speed: Speed,
        /// Its port has been reset, and it answers.
        ready: bool,
        address: u8,
        /// The guest wants to be awakened by it.
        wakes: bool,
        config: u8,
        alternates: Vec<u8>,
        /// The request of the end 0, and that of the one that comes whole.
        setup: [u8; 8],
        coming: [u8; 8],
        step: Step,
        data: Vec<u8>,
        /// How many of its data went.
        went: u32,
        /// Those of the packet that comes.
        pieces: Vec<Piece>,
        /// Those that go back with the answer.
        back: Vec<u8>,
        waiting: Vec<Waits>,
        /// The port was reset with those under way, and the device is not quiet yet: they are over when it is. And the numbers of those resets.
        over: Vec<u32>,
        resets: Vec<u32>,
    }
}

/// So many bytes has a request at most.
const MOST: usize = 4096;
const FACES: usize = 16;
/// A guest does not wait for more resets than this at once.
const RESETS: usize = 8;

impl UsbState {
    /// How fast it goes since its port was reset, and the address that the guest gave it.
    pub(crate) fn place(&self) -> (Option<Speed>, u8) {
        (self.ready.then_some(self.speed), self.address)
    }
    fn new(speed: Speed, ready: bool) -> UsbState {
        UsbState {
            speed,
            ready,
            address: 0,
            wakes: false,
            config: 0,
            alternates: vec![0; FACES],
            setup: [0; 8],
            coming: [0; 8],
            step: Step::Idle,
            data: vec![],
            went: 0,
            pieces: vec![],
            back: vec![],
            waiting: vec![],
            over: vec![],
            resets: vec![],
        }
    }
}

/// What a device of USB can do outside of itself.
pub struct Wire<'a, 'b> {
    base: &'a mut Cx<'b>,
    u: &'a mut UsbState,
    about: &'a Description,
}

const ORDERS: u16 = 0;
const SPEEDS: u16 = 0;
const IS_THERE: u16 = 4;

impl Wire<'_, '_> {
    pub fn now(&mut self) -> Ns {
        self.base.now()
    }
    pub fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.base.wake(timer, at);
    }
    pub fn ask(&mut self, ask: Ask, what: oxhive_engine_base::Request) {
        self.base.ask(ask, what);
    }
    pub fn unsure(&mut self, ask: Ask) {
        self.base.unsure(ask);
    }
    pub fn forget(&mut self, ask: Ask) {
        self.base.forget(ask);
    }
    pub fn tell(&mut self, what: Tell) {
        self.base.tell(what);
    }
    pub fn memory(&mut self) -> &Memory {
        self.base.memory()
    }
    /// Only for the lines of its own.
    pub fn set(&mut self, line: u16, high: bool) {
        self.base.set(line, high);
    }
    pub fn send(&mut self, line: u16, at: u64, data: u64) {
        self.base.send(line, at, data);
    }

    pub fn speed(&self) -> Speed {
        self.u.speed
    }
    /// The configuration that the guest chose, or 0.
    pub fn config(&self) -> u8 {
        self.u.config
    }
    pub fn alternate(&self, face: u8) -> u8 {
        self.u.alternates.get(usize::from(face)).copied().unwrap_or(0)
    }
    /// The interfaces that are in use, each one as the guest chose it.
    pub fn faces(&self) -> impl Iterator<Item = &Face> {
        let u = &*self.u;
        let config = self.about.config(u.speed, u.config);
        config.into_iter().flat_map(|c| &c.faces).filter(move |f| u.alternates.get(usize::from(f.number)) == Some(&f.alternate))
    }
    /// Whether the end of a packet goes by the clock. `None` if there is no such end.
    fn is_timed(&self, p: Packet) -> Option<bool> {
        let address = p.end | u8::from(p.way == Way::In) << 7;
        self.faces().flat_map(|f| &f.ends).find(|e| e.address == address).map(|e| e.attributes & 3 == 1)
    }
    pub fn waiting(&self) -> &[Waits] {
        &self.u.waiting
    }

    /// The bytes of a packet, from one of them on: up to as many as `out` has, and it says how many there were.
    pub fn take(&mut self, pieces: &[Piece], from: u64, out: &mut [u8]) -> Result<usize, Beyond> {
        Data { pieces, memory: self.base.memory() }.take(from, out)
    }
    /// Puts bytes in a packet, from one of them on, and says how many had room. All those of a packet are put just before its answer.
    pub fn put(&mut self, pieces: &[Piece], from: u64, bytes: &[u8]) -> Result<usize, Beyond> {
        let mut n = Data { pieces, memory: self.base.memory() }.put(from, bytes)?;
        if pieces.iter().any(|p| matches!(p, Piece::Back { .. })) {
            let from = usize::try_from(from).unwrap_or(MOST).min(MOST);
            n = n.min(MOST - from);
            self.u.back.resize(from, 0);
            self.u.back.extend(&bytes[..n]);
        }
        Ok(n)
    }

    /// To the controller.
    pub(crate) fn say(&mut self, (at, data): (u64, u64)) {
        self.base.send(IS_THERE, at, data);
    }
    /// There is nobody where this was for.
    pub(crate) fn nobody(&mut self, at: u64, data: u64) {
        let number = data as u32;
        match Order::read(at, data) {
            Some(Order::Packet(_) | Order::Reset(..)) => self.say(Said::Done { number, status: Status::Nobody, len: 0 }.pack(wire::route(at))),
            Some(Order::Cancel(_)) => self.say(Said::Over(number).pack(wire::route(at))),
            _ => {}
        }
    }
    /// An end that had [`Reply::Nothing`] has something now. It awakens the port too, if the guest wants it.
    pub fn ready(&mut self, way: Way, end: u8, stream: u16) {
        if self.u.ready {
            let wakes = self.u.wakes;
            self.say(Said::Ready { way, end, stream, wakes }.pack(0));
        }
    }
    fn answer(&mut self, number: u32, reply: Reply) {
        let (status, len) = match reply {
            Reply::Done(n) => (Status::Good, n),
            Reply::Nothing => (Status::Nothing, 0),
            Reply::Stall => (Status::Stall, 0),
            Reply::Babble => (Status::Babble, 0),
            Reply::Failed | Reply::Later => (Status::Failed, 0),
        };
        let back = std::mem::take(&mut self.u.back);
        for b in back[..back.len().min(len as usize)].chunks(8) {
            let mut bytes = [0; 8];
            bytes[..b.len()].copy_from_slice(b);
            self.say(Said::Bytes { number, bytes, len: b.len() as u8 }.pack(0));
        }
        self.say(Said::Done { number, status, len }.pack(0));
    }
    /// The end of a packet or a request that was left for later. One that nobody waits for does nothing.
    pub fn finish(&mut self, number: u32, reply: Reply) {
        self.finish_with(number, reply, &[]);
    }
    /// The same, for a request that takes these bytes from the device.
    pub fn finish_with(&mut self, number: u32, reply: Reply, bytes: &[u8]) {
        let Some(n) = self.u.waiting.iter().position(|w| w.number == number) else { return };
        let w = self.u.waiting.remove(n);
        if w.end != 0 {
            return self.answer(number, reply);
        }
        self.u.data.clear();
        self.u.data.extend(&bytes[..bytes.len().min(MOST)]);
        let reply = if w.whole { self.whole_done(&w.pieces, reply) } else { self.step_done(reply) };
        self.answer(number, reply);
    }

    /// The bytes of a request that was done whole go to the guest.
    fn whole_done(&mut self, pieces: &[Piece], reply: Reply) -> Reply {
        let r = Request::read(self.u.setup);
        self.u.step = Step::Idle;
        match reply {
            Reply::Done(_) if r.is_in() => {
                let mut data = std::mem::take(&mut self.u.data);
                data.truncate(r.len.into());
                self.put(pieces, 0, &data).map_or(Reply::Failed, |n| Reply::Done(n as u32))
            }
            Reply::Done(_) => Reply::Done(len(pieces).min(r.len.into()) as u32),
            Reply::Nothing => Reply::Stall,
            other => other,
        }
    }
    /// The step of a request in which its device was asked is over.
    fn step_done(&mut self, reply: Reply) -> Reply {
        let r = Request::read(self.u.setup);
        match reply {
            Reply::Done(_) if r.is_in() => {
                self.u.data.truncate(r.len.into());
                (self.u.step, self.u.went) = (Step::Data, 0);
                Reply::Done(8)
            }
            Reply::Done(_) => {
                self.u.step = Step::Idle;
                Reply::Done(0)
            }
            other => {
                self.u.step = Step::Idle;
                if other == Reply::Nothing { Reply::Stall } else { other }
            }
        }
    }
}

/// A device of USB as one of the engine.
pub struct Usb<G: Gadget> {
    g: G,
    about: Description,
    s: Both<G::State>,
}

/// The state of a device with that of its place in the bus.
#[derive(Clone, PartialEq, Debug)]
pub struct Both<S> {
    pub(crate) usb: UsbState,
    device: S,
}
impl<S: State> Value for Both<S> {
    fn kind(out: &mut String) {
        S::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        let mut to = Writing::new(out, S::NAME, S::VERSION);
        to.field("usb", &self.usb);
        to.field("device", &self.device);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let mut from = Reading::new(from, S::NAME, S::VERSION)?;
        let both = Both { usb: from.field("usb", None)?, device: from.field("device", None)? };
        from.end()?;
        Ok(both)
    }
    fn keep(&mut self, kept: &mut Self) {
        self.usb.keep(&mut kept.usb);
        self.device.keep(&mut kept.device);
    }
}
impl<S: State> State for Both<S> {
    const NAME: &'static str = S::NAME;
    const VERSION: u32 = S::VERSION;
}

impl<G: Gadget> Usb<G> {
    /// The first of the lines of the device itself.
    pub const IN: u16 = 1;
    pub const OUT: u16 = wire::LINES;

    fn with<R>(&mut self, cx: &mut Cx<'_>, call: impl FnOnce(&mut G, &mut Wire<'_, '_>) -> R) -> R {
        call(&mut self.g, &mut Wire { base: cx, u: &mut self.s.usb, about: &self.about })
    }
    fn mask(&self) -> u8 {
        self.g.speeds().unwrap_or_else(|| self.about.mask())
    }
    /// After something that may have plugged it or taken it away.
    fn moved(&mut self, (was, mask): (bool, u8), cx: &mut Cx<'_>) {
        let is = self.g.is_there();
        if was && !is {
            self.s.usb = UsbState::new(Speed::Full, false);
            self.with(cx, |g, cx| g.port_reset(cx));
        }
        if was != is || mask != self.mask() {
            self.lines(cx);
        }
    }
    fn lines(&self, cx: &mut Cx<'_>) {
        let mask = self.mask();
        for n in 0..4 {
            cx.set(SPEEDS + n, mask >> n & 1 != 0);
        }
        cx.set(IS_THERE, self.g.is_there());
    }

    fn order(&mut self, at: u64, data: u64, cx: &mut Cx<'_>) {
        match Order::read(at, data) {
            None => {}
            Some(Order::Piece(p)) => {
                if self.s.usb.pieces.len() < PIECES {
                    self.s.usb.pieces.push(p);
                }
            }
            Some(Order::Setup(b)) => self.s.usb.coming = b,
            Some(Order::Packet(p)) => {
                let pieces = std::mem::take(&mut self.s.usb.pieces);
                if !self.s.usb.ready {
                    return self.with(cx, |_, cx| cx.nobody(at, data));
                }
                let waiting = &self.s.usb.waiting;
                let reply = if waiting.len() >= PACKETS || waiting.iter().any(|w| w.number == p.number) {
                    Reply::Failed
                } else if p.end != 0 {
                    self.with(cx, |g, cx| match g.timed(p.way, p.end).or_else(|| cx.is_timed(p)) {
                        _ if p.way == Way::Setup => Reply::Stall,
                        Some(is) if is != p.timed => if is { Reply::Nothing } else { Reply::Stall },
                        _ => g.packet(Asked { packet: p, pieces: &pieces }, cx),
                    })
                } else if p.whole {
                    self.whole(p.number, &pieces, cx)
                } else {
                    self.step(p, &pieces, cx)
                };
                if reply == Reply::Later {
                    self.s.usb.waiting.push(Waits { number: p.number, way: p.way, end: p.end, stream: p.stream, whole: p.whole, pieces });
                    self.with(cx, |g, cx| g.waits(p.number, cx));
                } else {
                    self.with(cx, |_, cx| cx.answer(p.number, reply));
                }
            }
            // It is said when the device is quiet.
            Some(Order::Cancel(number)) if self.s.usb.over.contains(&number) => {}
            Some(Order::Cancel(number)) => {
                let waits = self.s.usb.waiting.iter().any(|w| w.number == number);
                if waits && !self.with(cx, |g, cx| g.cancel(number, cx)) {
                    return;
                }
                if let Some(n) = self.s.usb.waiting.iter().position(|w| w.number == number) {
                    let w = self.s.usb.waiting.remove(n);
                    if w.end == 0 {
                        self.s.usb.step = Step::Idle;
                    }
                }
                self.with(cx, |_, cx| cx.say(Said::Over(number).pack(0)));
            }
            Some(Order::Reset(speed, number)) => {
                // It does not go at that speed.
                if self.mask() & speed.bit() == 0 {
                    return self.with(cx, |_, cx| cx.nobody(at, data));
                }
                if self.s.usb.resets.len() >= RESETS {
                    return self.with(cx, |_, cx| cx.answer(number, Reply::Failed));
                }
                let mut had = std::mem::replace(&mut self.s.usb, UsbState::new(speed, false));
                had.over.extend(had.waiting.iter().map(|w| w.number));
                had.resets.push(number);
                (self.s.usb.over, self.s.usb.resets) = (had.over, had.resets);
                self.with(cx, |g, cx| g.port_reset(cx));
                self.settle(cx);
            }
        }
    }

    /// The end of a reset of its port, as soon as nothing of before is left.
    fn settle(&mut self, cx: &mut Cx<'_>) {
        if self.s.usb.resets.is_empty() || !self.g.is_quiet() {
            return;
        }
        let (over, resets) = (std::mem::take(&mut self.s.usb.over), std::mem::take(&mut self.s.usb.resets));
        self.s.usb.ready = true;
        self.with(cx, |_, cx| {
            for number in over {
                cx.say(Said::Over(number).pack(0));
            }
            // It has no address any more.
            cx.say(Said::Address(0).pack(0));
            for number in resets {
                cx.answer(number, Reply::Done(0));
            }
        });
    }

    /// A request that comes whole, with its data.
    fn whole(&mut self, number: u32, pieces: &[Piece], cx: &mut Cx<'_>) -> Reply {
        if self.s.usb.waiting.iter().any(|w| w.end == 0) {
            return Reply::Failed;
        }
        self.s.usb.setup = self.s.usb.coming;
        let r = Request::read(self.s.usb.setup);
        if usize::from(r.len) > MOST || u64::from(r.len) > len(pieces) {
            return Reply::Stall;
        }
        self.s.usb.data.clear();
        if !r.is_in() {
            let mut bytes = vec![0; r.len.into()];
            if (Data { pieces, memory: cx.memory() }).take(0, &mut bytes).is_err() {
                return Reply::Failed;
            }
            self.s.usb.data = bytes;
        }
        match self.request(r, number, cx) {
            Reply::Later => {
                self.s.usb.step = Step::Asked;
                Reply::Later
            }
            reply => self.with(cx, |_, cx| cx.whole_done(pieces, reply)),
        }
    }

    /// A packet of the end 0, for those controllers whose guest gives each one apart.
    fn step(&mut self, p: Packet, pieces: &[Piece], cx: &mut Cx<'_>) -> Reply {
        let u = &mut self.s.usb;
        if u.waiting.iter().any(|w| w.end == 0) {
            return Reply::Failed;
        }
        let r = Request::read(u.setup);
        match (p.way, u.step) {
            (Way::Setup, _) => {
                let mut setup = [0; 8];
                let data = Data { pieces, memory: cx.memory() };
                if len(pieces) != 8 {
                    return Reply::Stall;
                }
                if data.take(0, &mut setup).is_err() {
                    return Reply::Failed;
                }
                let r = Request::read(setup);
                (u.setup, u.went, u.step) = (setup, 0, Step::Idle);
                u.data.clear();
                if usize::from(r.len) > MOST {
                    return Reply::Stall;
                }
                if r.is_in() {
                    return match self.request(r, p.number, cx) {
                        Reply::Later => {
                            self.s.usb.step = Step::Asked;
                            Reply::Later
                        }
                        reply => self.with(cx, |_, cx| cx.step_done(reply)),
                    };
                }
                u.step = if r.len == 0 { Step::End } else { Step::Data };
                Reply::Done(8)
            }
            (Way::In, Step::End) if !r.is_in() => match self.request(r, p.number, cx) {
                Reply::Later => Reply::Later,
                reply => self.with(cx, |_, cx| cx.step_done(reply)),
            },
            (Way::In, Step::End) => Reply::Done(0),
            (Way::In, Step::Data) if r.is_in() => {
                let from = (u.went as usize).min(u.data.len());
                let data = u.data[from..].to_vec();
                let Ok(n) = self.with(cx, |_, cx| cx.put(pieces, 0, &data)) else { return Reply::Failed };
                let u = &mut self.s.usb;
                u.went += n as u32;
                if u.went as usize >= u.data.len() {
                    u.step = Step::End;
                }
                Reply::Done(n as u32)
            }
            (Way::Out, Step::End) => {
                if r.is_in() {
                    u.step = Step::Idle;
                }
                Reply::Done(0)
            }
            (Way::Out, Step::Data) if !r.is_in() => {
                let mut bytes = vec![0; usize::from(r.len).saturating_sub(u.data.len())];
                let data = Data { pieces, memory: cx.memory() };
                let Ok(n) = data.take(0, &mut bytes) else { return Reply::Failed };
                u.data.extend(&bytes[..n]);
                if u.data.len() >= r.len.into() {
                    u.step = Step::End;
                }
                Reply::Done(n as u32)
            }
            _ => {
                u.step = Step::Idle;
                Reply::Stall
            }
        }
    }

    /// Those that all answer alike, and the rest to the device.
    fn request(&mut self, r: Request, number: u32, cx: &mut Cx<'_>) -> Reply {
        let mut data = std::mem::take(&mut self.s.usb.data);
        let reply = match self.standard(r, cx) {
            Some(Some(b)) => {
                data = b;
                Reply::Done(0)
            }
            Some(None) => Reply::Stall,
            None => self.with(cx, |g, cx| g.request(r, &mut data, number, cx)),
        };
        data.truncate(MOST);
        self.s.usb.data = data;
        reply
    }

    /// What it answers to one of those that all answer alike, `Some(None)` if it cannot; `None` if it is not one of them.
    fn standard(&mut self, r: Request, cx: &mut Cx<'_>) -> Option<Option<Vec<u8>>> {
        const OF_DEVICE: u16 = 0xc000 | MICROSOFT as u16;
        const OF_FACE: u16 = 0xc100 | MICROSOFT as u16;
        let u = &mut self.s.usb;
        let done = Some(Some(vec![]));
        if self.g.speeds().is_some() && r.what != 5 {
            return None;
        }
        match r.what {
            0x8006 => Some(self.about.descriptor(u.speed, (r.value >> 8) as u8, r.value as u8, true)),
            0x0005 => {
                u.address = r.value as u8 & 0x7f;
                let address = u.address;
                self.with(cx, |_, cx| cx.say(Said::Address(address).pack(0)));
                done
            }
            0x8008 => Some(Some(vec![u.config])),
            0x0009 => {
                let value = r.value as u8;
                if value != 0 && self.about.config(u.speed, value).is_none() {
                    return Some(None);
                }
                u.config = value;
                u.alternates.fill(0);
                self.with(cx, |g, cx| g.chosen(None, cx));
                done
            }
            0x8000 => {
                let config = self.about.config(u.speed, u.config).or_else(|| self.about.at(u.speed)?.configs.first());
                let own = config.map_or(0, |c| c.attributes >> 6 & 1);
                Some(Some(vec![own | u8::from(u.wakes) << 1, 0]))
            }
            // Only that it may awaken its port.
            0x0001 | 0x0003 => {
                if r.value != 1 {
                    return Some(None);
                }
                u.wakes = r.what == 3;
                done
            }
            0x810a => Some(u.alternates.get(usize::from(r.index)).filter(|_| u.config != 0).map(|a| vec![*a])),
            0x010b => {
                let (face, alternate) = (r.index as u8, r.value as u8);
                let is_there = self.about.config(u.speed, u.config).and_then(|c| c.face(face, alternate)).is_some();
                match u.alternates.get_mut(usize::from(r.index)).filter(|_| is_there) {
                    Some(a) => *a = alternate,
                    None => return Some(None),
                }
                self.with(cx, |g, cx| g.chosen(Some(face), cx));
                done
            }
            0x0030 | 0x0031 => Some((u.speed == Speed::Super).then(Vec::new)),
            OF_DEVICE | OF_FACE if self.about.microsoft.is_some() => Some(self.about.microsoft(r.index)),
            _ => None,
        }
    }
}

impl<G: Gadget> Device for Usb<G> {
    const NAME: &'static str = G::NAME;
    type Setup = G::Setup;
    type State = Both<G::State>;
    const OUTLIVES_RESET: bool = G::OUTLIVES_RESET;
    const OPTIONS: &'static [Opt] = G::OPTIONS;
    fn setup(options: &Options) -> Result<G::Setup, Refused> {
        G::setup(options)
    }
    fn new(setup: G::Setup) -> Result<Self, Refused> {
        let mut g = G::new(setup)?;
        let about = g.about();
        if about.mask() == 0 && g.speeds().is_none() {
            return Err(Refused::new("it goes at no speed"));
        }
        if about.strings.iter().any(|s| s.1.encode_utf16().count() > 126) {
            return Err(Refused::new("one of its names has more than 126 letters"));
        }
        let device = g.state().clone();
        Ok(Usb { g, about, s: Both { usb: UsbState::new(Speed::Full, false), device } })
    }
    fn shape(&self) -> Shape {
        let [mut lines_in, mut lines_out] = self.g.lines();
        lines_in.insert(0, Lines { name: "usb", first: ORDERS, count: 1 });
        lines_out.insert(0, Lines { name: "usb-speeds", first: SPEEDS, count: 4 });
        lines_out.insert(1, Lines { name: "usb-there", first: IS_THERE, count: 1 });
        Shape { areas: vec![], lines_in, lines_out }
    }
    fn state(&mut self) -> &mut Self::State {
        &mut self.s
    }
    fn keep(&mut self, kept: &mut Self::State) {
        self.s.usb.keep(&mut kept.usb);
        self.g.state().keep(&mut kept.device);
    }
    fn put(&mut self, state: Self::State) {
        self.s.usb = state.usb;
        *self.g.state() = state.device;
    }
    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        let u = &s.usb;
        let many = |w: &Waits| w.pieces.len() > PIECES || w.end > 15;
        if u.data.len() > MOST || u.back.len() > MOST || u.pieces.len() > PIECES || u.waiting.len() > PACKETS || u.over.len() > PACKETS || u.resets.len() > RESETS || u.ready && !u.resets.is_empty() || u.waiting.iter().any(many) || u.alternates.len() != FACES {
            return Err(Refused::new("a device of USB has more under way than it can"));
        }
        if self.about.at(u.speed).is_none() && u.ready && self.g.speeds().is_none() || u.config != 0 && self.about.config(u.speed, u.config).is_none() || u.went as usize > MOST {
            return Err(Refused::new("a device of USB is as it cannot be"));
        }
        self.g.check(&s.device)
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.lines(cx);
        self.with(cx, |g, cx| g.resume(cx));
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_>) {
        self.s.usb = UsbState::new(Speed::Full, false);
        self.lines(cx);
        self.with(cx, |g, cx| g.reset(why, cx));
    }
    fn read(&mut self, _: Place, _: Size, _: &mut Cx<'_>) -> u64 {
        0
    }
    fn write(&mut self, _: Place, _: Size, _: u64, _: &mut Cx<'_>) {}
    fn line(&mut self, line: u16, high: bool, cx: &mut Cx<'_>) {
        if line >= Self::IN {
            self.with(cx, |g, cx| g.line(line, high, cx));
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_>) {
        if line != ORDERS {
            self.with(cx, |g, cx| g.message(line, at, data, cx));
        } else if wire::route(at) != 0 {
            self.with(cx, |g, cx| g.beyond(at, data, cx));
        } else {
            self.order(at, data, cx);
        }
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_>) {
        let was = (self.g.is_there(), self.mask());
        self.with(cx, |g, cx| g.due(timer, cx));
        self.moved(was, cx);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) {
        let was = (self.g.is_there(), self.mask());
        self.with(cx, |g, cx| g.answered(ask, answer, cx));
        self.settle(cx);
        self.moved(was, cx);
    }
}
