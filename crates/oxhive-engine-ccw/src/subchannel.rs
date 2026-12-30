// Spec: docs/engine-specs/s390x-virtio-ccw.md, docs/engine-specs/s390x-first.md
// Public: z/Architecture Principles of Operation (SA22-7832), chapters 14 to 16; Common I/O-Device Commands (SA22-7204)
//! A device behind a channel, with its subchannel: what the instructions of the guest find, and its programs one word after another.
use crate::css::{self, Id, SPACE, SYSTEM, says};
use crate::program::{Bad, Data, Form, Word};
use crate::words::{ccw, channel, device, orb, pmcw, scsw, sense};
use oxhive_engine_base::state::{Bytes, Reading, Writing};
use oxhive_engine_base::{Answer, Area, Ask, Device, Lines, Memory, Ns, Opt, Options, Order, Place, Refused, Request, Reset, Shape, Size, State, Tell, Value, state};

/// What a device says that it is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Identity {
    pub control: u16,
    pub control_model: u8,
    pub device: u16,
    pub device_model: u8,
}

/// A device behind a channel. It is written as one of the engine ([`Device`]), and its subchannel, its programs and their data are seen to by [`Ccw`].
pub trait Unit: Send + Sized + 'static {
    const NAME: &'static str;
    type Setup: Clone + Send + 'static;
    type State: State;

    /// Besides `devno`, that all have.
    const OPTIONS: &'static [Opt] = &[];
    fn setup(options: &Options) -> Result<Self::Setup, Refused>;
    fn new(setup: Self::Setup) -> Result<Self, Refused>;
    /// It says always the same.
    fn identity(&self) -> Identity;
    /// The lines that enter it.
    fn lines(&self) -> Vec<Lines> {
        Vec::new()
    }
    fn state(&mut self) -> &mut Self::State;
    fn keep(&mut self, kept: &mut Self::State) {
        self.state().keep(kept);
    }
    fn put(&mut self, state: Self::State) {
        *self.state() = state;
    }
    fn check(&self, _state: &Self::State) -> Result<(), Refused> {
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>);
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>);
    /// The guest turned its subchannel off.
    fn off(&mut self, _cx: &mut Cx<'_, '_>) {}

    /// One order of a program that is not of all devices. Nothing may change before all its values are good.
    fn order(&mut self, code: u8, data: &mut Data, cx: &mut Cx<'_, '_>) -> Result<(), Bad>;
    /// A notice of the guest that is no program.
    fn rung(&mut self, _what: u64, _cx: &mut Cx<'_, '_>) {}
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Cx<'_, '_>) {}
    fn due(&mut self, _timer: u16, _cx: &mut Cx<'_, '_>) {}
    fn answered(&mut self, _ask: Ask, _answer: &Answer, _cx: &mut Cx<'_, '_>) {}
}

/// Its place: the subchannel, and the number of the device, that is another thing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seat {
    pub id: Id,
    pub number: u16,
}

/// `fe.0.1234`: the system, the set and the number, in hexadecimal.
pub fn number_of(text: &str) -> Result<(u8, u8, u16), Refused> {
    let bad = || Refused::new(format!("devno={text}: it is written as fe.0.1234"));
    let mut parts = text.split('.');
    let mut part = |most: usize| {
        let p = parts.next().filter(|p| (1..=most).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_hexdigit()));
        p.and_then(|p| u16::from_str_radix(p, 16).ok()).ok_or_else(bad)
    };
    let all = (part(2)? as u8, part(1)? as u8, part(4)?);
    if parts.next().is_some() {
        return Err(bad());
    }
    if all.0 != SYSTEM || all.1 >= css::SETS {
        return Err(Refused::new(format!("Invalid cssid or ssid: cssid {:x}, ssid {:x}", all.0, all.1)));
    }
    Ok(all)
}

const OWN: &[Opt] = &[
    Opt { name: "devno", kind: "text", about: "its number for the guest, as fe.0.1234; the first one that is free if it is not said" },
    Opt { name: "subchannel", kind: "text", about: "where the board put it, written in the same way" },
];

impl Seat {
    pub fn of(options: &Options) -> Result<Seat, Refused> {
        let (_, set, number) = number_of(options.text("devno").unwrap_or("fe.0.0000"))?;
        let at = options.text("subchannel").map(number_of).transpose()?.map_or((set, number), |(_, set, n)| (set, n));
        let id = Id::new(at.0, at.1).filter(|_| at.0 == set).ok_or_else(|| Refused::new("its subchannel is of another set"))?;
        Ok(Seat { id, number })
    }
}

/// What the operand is put in, and where it is read.
const PAGE: usize = 96;
const PAGE_END: u64 = PAGE as u64;
const LEN: u64 = 0x70;
pub mod reg {
    pub const ORDER: u64 = 0x60;
    pub const BELL: u64 = 0x68;
}
pub mod order {
    pub const START: u32 = 1;
    pub const STORE: u32 = 2;
    pub const MODIFY: u32 = 3;
    pub const TEST: u32 = 4;
    pub const HALT: u32 = 5;
    pub const CLEAR: u32 = 6;
    pub const RESUME: u32 = 7;
    pub const CANCEL: u32 = 8;
    pub const COUNT: u32 = 9;
    pub const RESET: u32 = 10;
}
/// The orders that every device has.
mod code {
    pub const NOTHING: u8 = 0x03;
    pub const SENSE: u8 = 0x04;
    pub const IDENTITY: u8 = 0xe4;
}
/// The only path.
const PATH: u8 = 0x80;
/// How many jumps, and how many orders without data, a program can have.
const MOST: u16 = 255;
/// How many words are done before the others have their turn.
const TURN: u32 = 64;
/// And how long that is, in nanoseconds: one without an end would never let a clock that is held move on.
const PAUSE: u64 = 1000;
/// Its own timer, and the first one of its device.
const GOES_ON: u16 = 0;
const FIRST_TIMER: u16 = 1;

state! {
    /// What is of the subchannel. The names are those of the book.
    pub struct SubchannelState: "ccw", version 1 {
        pub pmcw: [u32; 7],
        /// Where its counters are, if they are its own.
        pub block: u64,
        pub control: u32,
        /// The address after the last word that was done, or of the next one while it runs.
        pub cpa: u32,
        pub device: u8,
        pub channel: u8,
        pub count: u16,
        pub sense: [u8; 32],
        /// The order that started the last program.
        pub orb: [u32; 3],
        pub jumps: u16,
        pub empty: u16,
        /// The word that is next was already suspended once.
        pub resumed: bool,
        pub page: Vec<u8>,
        pub condition: u8,
    }
}

impl SubchannelState {
    fn new(seat: Seat) -> SubchannelState {
        let mut pmcw = [0; 7];
        pmcw[1] = pmcw::VALID | u32::from(seat.number);
        pmcw[2] = u32::from_be_bytes([PATH, 0, 0, PATH]);
        pmcw[3] = u32::from_be_bytes([0, 0, 0xff, PATH]);
        SubchannelState {
            pmcw,
            block: 0,
            control: 0,
            cpa: 0,
            device: 0,
            channel: 0,
            count: 0,
            sense: [0; 32],
            orb: [0; 3],
            jumps: 0,
            empty: 0,
            resumed: false,
            page: vec![0; PAGE],
            condition: 0,
        }
    }
    fn on(&self) -> bool {
        self.pmcw[1] & pmcw::ENABLED != 0
    }
    fn has(&self, bits: u32) -> bool {
        self.control & bits != 0
    }
    /// Its program runs, and is not suspended.
    fn runs(&self) -> bool {
        self.has(scsw::ACTIVE)
    }
    fn scsw(&self) -> [u8; 12] {
        let last = u32::from_be_bytes([self.device, self.channel, (self.count >> 8) as u8, self.count as u8]);
        words([self.control, self.cpa, last])
    }
    fn show(&mut self, from: usize, bytes: &[u8]) {
        if let Some(to) = self.page.get_mut(from..from + bytes.len()) {
            to.copy_from_slice(bytes);
        }
    }
    fn word(&self, n: usize) -> u32 {
        self.page.as_chunks::<4>().0.get(n).map_or(0, |b| u32::from_be_bytes(*b))
    }
}

fn words<const N: usize, const B: usize>(words: [u32; N]) -> [u8; B] {
    let mut out = [0; B];
    for (to, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(words) {
        *to = w.to_be_bytes();
    }
    out
}

/// The state of a device with that of its subchannel.
#[derive(Clone, PartialEq, Debug)]
pub struct Whole<S> {
    pub ccw: SubchannelState,
    pub device: S,
}
impl<S: State> Value for Whole<S> {
    fn kind(out: &mut String) {
        S::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        let mut w = Writing::new(out, S::NAME, S::VERSION);
        w.field("ccw", &self.ccw);
        w.field("device", &self.device);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let mut r = Reading::new(from, S::NAME, S::VERSION)?;
        let whole = Whole { ccw: r.field("ccw", None)?, device: r.field("device", None)? };
        r.end()?;
        Ok(whole)
    }
}
impl<S: State> State for Whole<S> {
    const NAME: &'static str = S::NAME;
    const VERSION: u32 = S::VERSION;
}

/// What a device can do during a call.
pub struct Cx<'a, 'b> {
    base: &'a mut oxhive_engine_base::Cx<'b>,
    s: &'a mut SubchannelState,
    id: Id,
}

impl Cx<'_, '_> {
    pub fn now(&mut self) -> Ns {
        self.base.now()
    }
    pub fn memory(&mut self) -> &Memory {
        self.base.memory()
    }
    pub fn wake(&mut self, timer: u16, at: Option<Ns>) {
        if let Some(timer) = timer.checked_add(FIRST_TIMER) {
            self.base.wake(timer, at);
        }
    }
    pub fn ask(&mut self, ask: Ask, what: Request) {
        self.base.ask(ask, what);
    }
    pub fn forget(&mut self, ask: Ask) {
        self.base.forget(ask);
    }
    pub fn unsure(&mut self, ask: Ask) {
        self.base.unsure(ask);
    }
    pub fn tell(&mut self, what: Tell) {
        self.base.tell(what);
    }
    /// The subchannel has something that the guest did not ask for, with what the device says of it. If it has already something, that one is enough.
    pub fn attention(&mut self, device: u8) {
        if self.s.on() && !self.s.has(scsw::PENDING) {
            self.s.control = self.s.control & !scsw::STATUS | scsw::ALERT | scsw::PENDING;
            self.s.device = device;
            self.waits();
        }
    }
    /// An interrupt of an adapter, of that class.
    pub fn adapter(&mut self, class: u8) {
        self.base.send(0, css::message(says::ADAPTER, self.id), class.into());
    }
    fn waits(&mut self) {
        let class = (self.s.pmcw[1] & pmcw::CLASS) >> pmcw::CLASS_AT;
        self.base.send(0, css::message(says::WAITS, self.id), u64::from(class) << 32 | u64::from(self.s.pmcw[0]));
    }

    /// The program ended, with what the device and the channel say.
    fn end(&mut self, device: u8, channel: u8) {
        let alert = if device & device::CHECK != 0 || channel & !channel::TOLD != 0 { scsw::ALERT } else { 0 };
        let s = &mut *self.s;
        s.control = s.control & !(scsw::ACTIVITY | scsw::STATUS) | scsw::PRIMARY | scsw::SECONDARY | scsw::PENDING | alert;
        s.device = device;
        s.channel |= channel;
        self.base.wake(GOES_ON, None);
        self.waits();
    }
}

pub struct Ccw<U: Unit> {
    u: U,
    seat: Seat,
    s: Whole<U::State>,
}

/// What comes of one word.
enum Then {
    Next,
    Ends,
    Suspends,
}

impl<U: Unit> Ccw<U> {
    const ALL: &'static [Opt] = &{
        let mut all = [OWN[0]; 40];
        let mut n = 0;
        while n < OWN.len() + U::OPTIONS.len() {
            all[n] = if n < OWN.len() { OWN[n] } else { U::OPTIONS[n - OWN.len()] };
            n += 1;
        }
        all
    };

    fn with<R>(&mut self, cx: &mut oxhive_engine_base::Cx<'_>, call: impl FnOnce(&mut U, &mut Cx<'_, '_>) -> R) -> R {
        call(&mut self.u, &mut Cx { base: cx, s: &mut self.s.ccw, id: self.seat.id })
    }

    fn started(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) -> u8 {
        let s = &mut self.s.ccw;
        let orb = [s.word(0), s.word(1), s.word(2)];
        if !s.on() || s.pmcw[2] >> 24 & orb[1] >> orb::PATHS_AT & u32::from(PATH) == 0 {
            return 3;
        }
        if s.has(scsw::PENDING) {
            return 1;
        }
        if s.has(scsw::FUNCTIONS) {
            return 2;
        }
        s.orb = orb;
        s.pmcw[0] = orb[0];
        s.pmcw[2] = s.pmcw[2] & !0xff00 | u32::from(PATH) << 8;
        s.control = orb[1] & orb::SAME | scsw::START | scsw::ACTIVE | scsw::DEVICE_ACTIVE;
        s.cpa = orb[2];
        (s.device, s.channel, s.count, s.jumps, s.empty, s.resumed) = (0, 0, 0, 0, 0, false);
        s.sense = [0; 32];
        self.run(cx);
        0
    }

    /// Some words more of its program.
    fn run(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |u, cx| {
            for _ in 0..TURN {
                if !cx.s.runs() {
                    return;
                }
                match one(u, cx) {
                    Ok(Then::Next) => {}
                    Ok(Then::Ends) => return cx.end(device::CHANNEL_END | device::END, 0),
                    Ok(Then::Suspends) => {
                        let quiet = cx.s.has(scsw::QUIET);
                        cx.s.control = cx.s.control & !(scsw::ACTIVE | scsw::DEVICE_ACTIVE) | scsw::SUSPENDED;
                        if !quiet {
                            cx.s.control |= scsw::INTERMEDIATE | scsw::PENDING;
                            cx.waits();
                        }
                        return;
                    }
                    Err(Bad::Program) => return cx.end(0, channel::PROGRAM),
                    Err(Bad::Refused(first)) => {
                        cx.s.sense = [0; 32];
                        cx.s.sense[0] = first;
                        return cx.end(device::CHECK, 0);
                    }
                }
            }
            // It goes on by itself.
            let now = cx.now();
            cx.base.wake(GOES_ON, Some(Ns(now.0.saturating_add(PAUSE))));
        });
    }

    fn test(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) -> u8 {
        let s = &mut self.s.ccw;
        if !s.on() {
            return 3;
        }
        let pending = s.has(scsw::PENDING);
        let sense = pending && s.device & device::CHECK != 0 && s.pmcw[6] & pmcw::SENSE != 0;
        if sense {
            s.control |= scsw::EXTENDED;
        }
        let mut irb = [0; PAGE];
        irb[..12].copy_from_slice(&s.scsw());
        // The path that was used, and how much sense comes with it.
        irb[13] = PATH;
        if sense {
            irb[16] = 1;
            irb[17] = s.sense.len() as u8;
            irb[32..64].copy_from_slice(&s.sense);
            s.sense = [0; 32];
        }
        s.show(0, &irb);
        if !pending {
            return 1;
        }
        // While it is only suspended its functions go on.
        if s.control & scsw::STATUS != scsw::INTERMEDIATE | scsw::PENDING {
            s.control &= !(scsw::FUNCTIONS | scsw::ACTIVITY);
        } else {
            s.control &= !scsw::RESUMES;
        }
        s.control &= !(scsw::STATUS | scsw::EXTENDED | scsw::CONDITION);
        (s.device, s.channel) = (0, 0);
        cx.send(0, css::message(says::SEEN, self.seat.id), 0);
        0
    }

    fn modified(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) -> u8 {
        let s = &mut self.s.ccw;
        if s.has(scsw::PENDING) {
            return 1;
        }
        if s.has(scsw::FUNCTIONS) {
            return 2;
        }
        const FLAGS: u32 = pmcw::CLASS | pmcw::ENABLED | pmcw::LIMIT | pmcw::MEASURED | pmcw::MULTIPATH;
        let before = s.on();
        s.pmcw[0] = s.word(0);
        for (n, mask) in [(1, FLAGS), (2, 0xff00_0000), (3, 0xffff_ff00), (6, 7)] {
            s.pmcw[n] = s.pmcw[n] & !mask | s.word(n) & mask;
        }
        s.block = u64::from(s.word(10)) << 32 | u64::from(s.word(11));
        if before && !s.on() {
            self.with(cx, |u, cx| u.off(cx));
        }
        0
    }

    /// Its program is over, whatever it was at.
    fn stopped(&mut self, clear: bool, cx: &mut oxhive_engine_base::Cx<'_>) -> u8 {
        let s = &mut self.s.ccw;
        if !s.on() {
            return 3;
        }
        if clear {
            s.control = scsw::CLEAR | scsw::PENDING;
            (s.device, s.channel, s.count) = (0, 0, 0);
        } else {
            if s.has(scsw::PENDING) {
                return 1;
            }
            if s.has(scsw::HALT | scsw::CLEAR) {
                return 2;
            }
            let ended = if s.has(scsw::START) { scsw::PRIMARY | scsw::SECONDARY } else { 0 };
            s.control = s.control & !scsw::ACTIVITY | scsw::HALT | scsw::PENDING | ended;
            s.device = device::CHANNEL_END | device::END;
        }
        cx.wake(GOES_ON, None);
        self.with(cx, |_, cx| cx.waits());
        0
    }

    /// One more start, in the block where they are counted. What is wrong there is not said: the start was done.
    fn counted(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) {
        let s = &self.s.ccw;
        if s.pmcw[1] & pmcw::COUNTED == 0 {
            return;
        }
        let m = cx.memory();
        if s.pmcw[6] & pmcw::OWN_COUNTERS != 0 {
            if s.block.is_multiple_of(64)
                && let Ok(n) = m.load_u32(s.block)
            {
                let _ = m.store_u32(s.block, n.swap_bytes().wrapping_add(1).swap_bytes());
            }
        } else {
            let origin = u64::from(s.word(0)) << 32 | u64::from(s.word(1));
            if let Some(at) = origin.checked_add(u64::from(s.pmcw[3] >> 16) * 32)
                && let Ok(n) = m.load_u16(at)
            {
                let _ = m.store_u16(at, n.swap_bytes().wrapping_add(1).swap_bytes());
            }
        }
    }

    fn ordered(&mut self, what: u32, cx: &mut oxhive_engine_base::Cx<'_>) -> u8 {
        match what {
            order::START => self.started(cx),
            order::STORE => {
                let s = &mut self.s.ccw;
                let (path, status) = (words::<7, 28>(s.pmcw), s.scsw());
                s.show(0, &path);
                s.show(28, &status);
                s.show(40, &s.block.to_be_bytes());
                s.show(48, &[0; 4]);
                0
            }
            order::MODIFY => self.modified(cx),
            order::TEST => self.test(cx),
            order::HALT => self.stopped(false, cx),
            order::CLEAR => self.stopped(true, cx),
            order::RESUME => {
                let s = &mut self.s.ccw;
                if !s.on() {
                    return 3;
                }
                if s.has(scsw::PENDING) {
                    return 1;
                }
                if !s.has(scsw::SUSPENDED) {
                    return 2;
                }
                s.control = s.control & !scsw::SUSPENDED | scsw::ACTIVE | scsw::DEVICE_ACTIVE;
                s.resumed = true;
                self.run(cx);
                0
            }
            // A program has always begun when the guest can ask.
            order::CANCEL => match &self.s.ccw {
                s if !s.on() => 3,
                s if s.has(scsw::PENDING) => 1,
                _ => 2,
            },
            order::COUNT => {
                self.counted(cx);
                0
            }
            order::RESET => {
                self.again(Reset::Bus, cx);
                0
            }
            _ => 3,
        }
    }

    fn again(&mut self, why: Reset, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.s.ccw = SubchannelState::new(self.seat);
        cx.wake(GOES_ON, None);
        cx.send(0, css::message(says::SEEN, self.seat.id), 0);
        self.with(cx, |u, cx| u.reset(why, cx));
    }
    fn place(&self, cx: &mut oxhive_engine_base::Cx<'_>) {
        cx.place(0, Some((SPACE, css::at(self.seat.id))));
    }
}

/// The next word: only a jump, or an order with all its data.
fn one<U: Unit>(u: &mut U, cx: &mut Cx<'_, '_>) -> Result<Then, Bad> {
    let form = Form(cx.s.orb[1]);
    if cx.s.orb[1] & (orb::TRANSPORT | orb::PIECES) != 0 {
        return Err(Bad::Program);
    }
    let from = cx.s.cpa;
    let mut word = Word::read(cx.memory(), form, from)?;
    // The address of an error is that of the one after it.
    cx.s.cpa = from.wrapping_add(8);
    if word.jumps() {
        return jump(cx, word).map(|()| Then::Next);
    }
    if word.has(ccw::SUSPEND) && !std::mem::take(&mut cx.s.resumed) {
        if !form.may_suspend() {
            return Err(Bad::Program);
        }
        cx.s.cpa = from;
        return Ok(Then::Suspends);
    }
    cx.s.resumed = false;
    let (code, chained) = (word.code, word.has(ccw::CHAIN_DATA));
    let mut data = Data::default();
    loop {
        if word.has(ccw::TELLS) {
            cx.s.channel |= channel::TOLD;
        }
        data.add(cx.memory(), form, word)?;
        if !word.has(ccw::CHAIN_DATA) {
            break;
        }
        word = next(cx, form)?;
        if word.jumps() {
            jump(cx, word)?;
            word = next(cx, form)?;
            if word.jumps() {
                return Err(Bad::Program);
            }
        }
        if word.count == 0 {
            return Err(Bad::Program);
        }
        cx.s.cpa = cx.s.cpa.wrapping_add(8);
    }
    let before = data.left();
    match code {
        code::NOTHING => {}
        code::SENSE => {
            let n = data.up_to(cx.s.sense.len() as u32)?;
            let sense = std::mem::take(&mut cx.s.sense);
            data.give(cx.memory(), &sense[..n as usize])?;
        }
        // It is given in one piece, wherever it goes.
        code::IDENTITY if chained => return Err(Bad::Program),
        code::IDENTITY => {
            let n = data.up_to(256)?;
            let i = u.identity();
            let ([c0, c1], [d0, d1]) = (i.control.to_be_bytes(), i.device.to_be_bytes());
            let mut all = [0; 256];
            all[..7].copy_from_slice(&[0xff, c0, c1, i.control_model, d0, d1, i.device_model]);
            data.give(cx.memory(), &all[..n as usize])?;
        }
        _ => u.order(code, &mut data, cx)?,
    }
    cx.s.count = data.left() as u16;
    if data.left() == before {
        cx.s.empty += 1;
        if cx.s.empty > MOST {
            return Err(Bad::Program);
        }
    }
    Ok(if word.has(ccw::CHAIN) { Then::Next } else { Then::Ends })
}

/// The word at the place where the program is.
fn next(cx: &mut Cx<'_, '_>, form: Form) -> Result<Word, Bad> {
    let at = cx.s.cpa;
    Word::read(cx.memory(), form, at)
}

fn jump(cx: &mut Cx<'_, '_>, word: Word) -> Result<(), Bad> {
    // Two together, or too many of them, are a program without an end.
    cx.s.jumps += 1;
    if cx.s.jumps > MOST {
        return Err(Bad::Program);
    }
    let form = Form(cx.s.orb[1]);
    if Word::read(cx.memory(), form, word.at)?.jumps() {
        return Err(Bad::Program);
    }
    cx.s.cpa = word.at;
    Ok(())
}

/// The refusal of an order that the device does not have.
pub const UNKNOWN: Bad = Bad::Refused(sense::REJECT);

impl<U: Unit> Device for Ccw<U> {
    const NAME: &'static str = U::NAME;
    type Setup = (Seat, U::Setup);
    type State = Whole<U::State>;

    const OPTIONS: &'static [Opt] = Self::ALL.split_at(OWN.len() + U::OPTIONS.len()).0;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        Ok((Seat::of(options)?, U::setup(options)?))
    }
    fn new((seat, setup): Self::Setup) -> Result<Self, Refused> {
        let mut u = U::new(setup)?;
        let s = Whole { ccw: SubchannelState::new(seat), device: u.state().clone() };
        Ok(Ccw { u, seat, s })
    }
    fn shape(&self) -> Shape {
        Shape {
            areas: vec![Area::new("subchannel", LEN).accepts(Size::One, Size::Eight).works(Size::One, Size::Eight).order(Order::Big)],
            lines_in: self.u.lines(),
            lines_out: vec![Lines { name: "css", first: 0, count: 1 }],
        }
    }
    fn state(&mut self) -> &mut Self::State {
        self.s.device = self.u.state().clone();
        &mut self.s
    }
    fn keep(&mut self, kept: &mut Self::State) {
        self.s.ccw.keep(&mut kept.ccw);
        self.u.keep(&mut kept.device);
    }
    fn put(&mut self, state: Self::State) {
        self.s.ccw = state.ccw;
        self.u.put(state.device);
    }
    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        let c = &s.ccw;
        if c.pmcw[1] & (pmcw::VALID | 0xffff) != pmcw::VALID | u32::from(self.seat.number) {
            return Err(Refused::new("it is of a device with another number"));
        }
        let new = SubchannelState::new(self.seat);
        let same = [(2, 0xff), (3, 0xff), (4, u32::MAX), (5, u32::MAX)].iter().all(|(n, mask)| (c.pmcw[*n] ^ new.pmcw[*n]) & mask == 0);
        let busy = c.runs() && (c.has(scsw::PENDING | scsw::SUSPENDED) || !c.has(scsw::START));
        if !same || busy || c.page.len() != PAGE || c.condition > 3 || c.jumps > MOST || c.empty > MOST {
            return Err(Refused::new("its subchannel cannot be as it says"));
        }
        self.u.check(&s.device)
    }
    fn resume(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.place(cx);
        let now = self.s.ccw.runs().then(|| cx.now());
        cx.wake(GOES_ON, now);
        self.with(cx, |u, cx| u.resume(cx));
    }
    fn reset(&mut self, why: Reset, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.place(cx);
        self.again(why, cx);
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut oxhive_engine_base::Cx<'_>) -> u64 {
        let s = &self.s.ccw;
        match place.at {
            at if at < PAGE_END => {
                let at = at as usize;
                s.page.get(at..at + size.bytes()).map_or(0, |b| b.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
            }
            reg::ORDER if size == Size::Four => 0x100 | u64::from(s.condition),
            _ => 0,
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        match place.at {
            at if at < PAGE_END => self.s.ccw.show(at as usize, &value.to_be_bytes()[8 - size.bytes()..]),
            reg::ORDER if size == Size::Four => self.s.ccw.condition = self.ordered(value as u32, cx),
            reg::BELL if size == Size::Eight => self.with(cx, |u, cx| u.rung(value, cx)),
            _ => {}
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |u, cx| u.message(line, at, data, cx));
    }
    fn due(&mut self, timer: u16, cx: &mut oxhive_engine_base::Cx<'_>) {
        match timer.checked_sub(FIRST_TIMER) {
            None => self.run(cx),
            Some(timer) => self.with(cx, |u, cx| u.due(timer, cx)),
        }
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.with(cx, |u, cx| u.answered(ask, answer, cx));
    }
}

#[cfg(test)]
mod tests;
