// Spec: docs/engine-specs/virtio-common.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Basic Facilities of a Virtio Device"
//! What all the devices of VirtIO have, however they are joined to the machine: the agreement with the guest, the queues, the configuration, and what happens when the guest breaks a rule.
use crate::queue::{Chain, Fault, MOST_PLACES, QueueState, Rules, Tag};
use oxhive_engine_base::state::{Bytes, Reading, Writing};
use oxhive_engine_base::{Answer, Ask, Beyond, Memory, Ns, Opt, Options, Refused, Request, Reset, State, Tell, Value, state};

/// How a kind of device is seen in a PCI bus.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    /// Its names: that with the interfaces that its options and its place say, that with both, and that with only the new one.
    pub names: [&'static str; 3],
    /// Its number if it has the old interface. The kinds without it have only the new one.
    pub old: Option<u16>,
    /// Base and sub, and the interface at 0.
    pub class: u32,
}

/// A device of VirtIO. It knows nothing of the way in which it is joined to the machine. As in the base, each call is done whole or not at all, and everything goes through `cx`.
///
/// What ends in a [`Fault`] stops the device until the guest resets it, and nothing else.
pub trait Virtio: Send + Sized + 'static {
    /// That of QEMU for one that is joined by MMIO: `virtio-blk-device`.
    const NAME: &'static str;
    /// The number of its kind in the standard.
    const ID: u32;
    const PCI: Look;
    type Setup: Clone + Send + 'static;
    /// Only its own: the agreement and the queues are not in it.
    type State: State;

    /// Features that are offered or not by what its state says.
    const CHANGES: u64 = 0;
    /// How many lines `message` has.
    const LINES: u16 = 0;
    /// Besides those of [`Common`], that all have.
    const OPTIONS: &'static [Opt] = &[];
    fn setup(options: &Options) -> Result<Self::Setup, Refused>;
    fn new(setup: Self::Setup) -> Result<Self, Refused>;
    /// The most places of each of its queues. It is asked once.
    fn queues(&self) -> Vec<u16>;
    /// How many messages it has by itself: one for each queue, and that of its configuration.
    fn messages(&self) -> u16 {
        self.queues().len() as u16 + 1
    }
    /// The features of its kind. `modern`: with the interface of 1.0 and later.
    fn offers(&self, modern: bool) -> u64;
    /// The features that can be agreed, whatever is offered. Less than all when somebody else serves the queues.
    fn allows(&self) -> u64 {
        u64::MAX
    }
    fn state(&mut self) -> &mut Self::State;
    /// `next`: the number of requests so far, for [`crate::Work::good`].
    fn check(&self, _state: &Self::State, _next: u64) -> Result<(), Refused> {
        Ok(())
    }

    /// As in the base: why it may not be moved now.
    fn stays(&self) -> Option<std::borrow::Cow<'static, str>> {
        None
    }

    /// Whether it can work with what the guest takes of what it offers.
    fn fits(&self, _agreed: Agreed) -> bool {
        true
    }
    /// What the guest reads of its configuration now.
    fn config(&self, _agreed: Agreed) -> Config {
        Config::default()
    }
    /// Only of those bytes that are in it.
    fn write_config(&mut self, _at: usize, _bytes: &[u8], _cx: &mut Cx<'_>) {}

    /// The guest is ready. Each queue is looked at after it, as if it had rung. It comes again if the guest took the bus away and gives it back.
    fn started(&mut self, _cx: &mut Cx<'_>) -> Result<(), Fault> {
        Ok(())
    }
    /// The guest took the bus away, and may give it back. What is under way is of no harm: its memory is not reached meanwhile.
    fn halted(&mut self, _cx: &mut Cx<'_>) {}
    /// There may be something in a queue: takes it with `cx.take` until there is no more.
    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault>;
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault>;
    fn due(&mut self, _timer: u16, _cx: &mut Cx<'_>) -> Result<(), Fault> {
        Ok(())
    }
    /// Somebody of the engine says something: `line` is counted after those of the queues.
    fn message(&mut self, _line: u16, _at: u64, _data: u64, _cx: &mut Cx<'_>) -> Result<(), Fault> {
        Ok(())
    }
    /// The guest takes a queue away, or all of them: `Work::stop`.
    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>);
    /// It begins again, and `stop` was called before. If the guest asked for it, what is still in a [`crate::Work`] stays there; with `whole`, as if it had just been turned on.
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>);
    /// As in the base: timers and requests under way.
    fn resume(&mut self, cx: &mut Cx<'_>);
}

/// What comes with the line `bell` from who looks at the queue by itself: it will look again soon, and the guest does not have to ring meanwhile. It has to say anything else before it stops looking.
/// Its number is one that nobody says by chance.
pub const NEAR: u64 = 0x6c6f_6f6b_5f6e_6561;

/// The bits of what is agreed that are of no kind of device.
pub mod features {
    pub const NOTIFY_ON_EMPTY: u64 = 1 << 24;
    pub const ANY_LAYOUT: u64 = 1 << 27;
    pub const INDIRECT: u64 = 1 << 28;
    pub const EVENT: u64 = 1 << 29;
    pub const VERSION_1: u64 = 1 << 32;
    pub const PACKED: u64 = 1 << 34;
    pub const QUEUE_RESET: u64 = 1 << 40;
}
pub(crate) mod status {
    pub const DRIVER_OK: u8 = 4;
    pub const FEATURES_OK: u8 = 8;
    pub const NEEDS_RESET: u8 = 0x40;
}
/// The bits of the register of interrupts.
pub(crate) const FROM_QUEUE: u8 = 1;
pub(crate) const FROM_CONFIG: u8 = 2;

/// What any of them can be told not to offer.
#[derive(Clone, Copy, Debug)]
pub struct Common {
    pub indirect: bool,
    pub event: bool,
    pub packed: bool,
    pub queue_reset: bool,
    pub notify_on_empty: bool,
    pub any_layout: bool,
}

impl Default for Common {
    fn default() -> Self {
        Common { indirect: true, event: true, packed: false, queue_reset: true, notify_on_empty: true, any_layout: true }
    }
}

impl Common {
    pub const OPTIONS: &'static [Opt] = &[
        Opt { name: "indirect_desc", kind: "yes", about: "a buffer may have its pieces in a table apart" },
        Opt { name: "event_idx", kind: "yes", about: "each side says from which buffer on it wants to be told" },
        Opt { name: "packed", kind: "yes", about: "queues of one ring" },
        Opt { name: "queue_reset", kind: "yes", about: "one queue can begin again by itself" },
        Opt { name: "notify_on_empty", kind: "yes", about: "old interface: it always tells when a queue is empty" },
        Opt { name: "any_layout", kind: "yes", about: "old interface: a request may be cut in pieces anywhere" },
    ];
    pub fn setup(options: &Options) -> Result<Common, Refused> {
        let own = Common::default();
        let yes = |name: &str, or: bool| -> Result<bool, Refused> { Ok(options.yes(name)?.unwrap_or(or)) };
        Ok(Common {
            indirect: yes("indirect_desc", own.indirect)?,
            event: yes("event_idx", own.event)?,
            packed: yes("packed", own.packed)?,
            queue_reset: yes("queue_reset", own.queue_reset)?,
            notify_on_empty: yes("notify_on_empty", own.notify_on_empty)?,
            any_layout: yes("any_layout", own.any_layout)?,
        })
    }
    fn offers(&self, modern: bool) -> u64 {
        let all = [
            (self.indirect, features::INDIRECT),
            (self.event, features::EVENT),
            (modern, features::VERSION_1),
            (modern && self.packed, features::PACKED),
            (modern && self.queue_reset, features::QUEUE_RESET),
            (!modern && self.notify_on_empty, features::NOTIFY_ON_EMPTY),
            (!modern && self.any_layout, features::ANY_LAYOUT),
        ];
        all.iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit)
    }
}

const MOST_OPTIONS: usize = 128;

/// All the options of a device: those of the way in which it is joined, those of [`Common`], and its own. The rest of the places have no name.
pub const fn options(way: &[Opt], own: &[Opt]) -> [Opt; MOST_OPTIONS] {
    let mut all = [Opt { name: "", kind: "", about: "" }; MOST_OPTIONS];
    let lists = [way, Common::OPTIONS, own];
    let (mut n, mut list) = (0, 0);
    while list < lists.len() {
        let mut i = 0;
        while i < lists[list].len() {
            all[n] = lists[list][i];
            n += 1;
            i += 1;
        }
        list += 1;
    }
    all
}

/// The bits that both sides took.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Agreed(pub u64);

impl Agreed {
    #[inline]
    pub fn has(self, bits: u64) -> bool {
        self.0 & bits == bits
    }
    /// The interface of 1.0 and later.
    pub fn modern(self) -> bool {
        self.has(features::VERSION_1)
    }
    #[inline]
    fn rules(self) -> Rules {
        Rules { packed: self.has(features::PACKED), indirect: self.has(features::INDIRECT), event: self.has(features::EVENT), empty: self.has(features::NOTIFY_ON_EMPTY) }
    }
}

/// The configuration of a device: `Config::new(60).with(0, &size.to_le_bytes())`.
#[derive(Clone, Debug)]
pub struct Config {
    bytes: [u8; 256],
    len: usize,
}
impl Default for Config {
    fn default() -> Self {
        Config { bytes: [0; 256], len: 0 }
    }
}
impl Config {
    /// Of so many bytes, up to 256.
    pub fn new(len: usize) -> Config {
        Config { len: len.min(256), ..Config::default() }
    }
    /// What does not fit is left out.
    pub fn with(mut self, at: usize, bytes: &[u8]) -> Config {
        for (to, b) in self.bytes[..self.len].iter_mut().skip(at).zip(bytes) {
            *to = *b;
        }
        self
    }
    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

state! {
    /// What all of them keep.
    pub struct CoreState: "virtio", version 1 {
        pub(crate) status: u8,
        /// What the guest is writing that it takes, and what was agreed.
        wanted: u64,
        agreed: u64,
        /// It stopped because of the guest.
        broken: bool,
        /// It is ready but the guest does not let it use the bus. It goes on when it does.
        halted: bool,
        /// It speaks the old interface.
        old: bool,
        /// Why it interrupts: from a queue, or because its configuration changed.
        pub(crate) interrupt: u8,
        pub(crate) generation: u8,
        pub(crate) queues: Vec<QueueState>,
        /// Something was left for a turn of its own, so that the guest does not keep whoever called.
        again: Option<Ns>,
        next: Ask,
    }
}

/// What a way of being joined to the machine does for a device.
pub(crate) trait Way {
    fn memory(&mut self) -> Result<&Memory, Beyond>;
    fn now(&mut self) -> Ns;
    fn wake(&mut self, timer: u16, at: Option<Ns>);
    fn ask(&mut self, ask: Ask, what: Request);
    fn forget(&mut self, ask: Ask);
    fn unsure(&mut self, ask: Ask);
    fn tell(&mut self, what: Tell);
    /// The guest has to know that a queue gave something back, or that the configuration changed (`None`). `s.interrupt` is already so.
    fn raise(&mut self, s: &CoreState, queue: Option<u16>);
    /// `s.interrupt` is less than it was, or it is said again.
    fn lower(&mut self, s: &CoreState);
}

/// What a device of VirtIO can do.
pub struct Cx<'a> {
    way: &'a mut dyn Way,
    s: &'a mut CoreState,
    rules: Rules,
    /// How many times a queue is still looked at in this call.
    left: u32,
    later: &'a mut Later,
}

/// What the guest sees at the end of a call of the base, and not before. So a call that fails half way is done again as if nothing had been, also in a packed queue, where what is given back takes the place of what was taken; and the guest is told once for many.
#[derive(Default)]
struct Later {
    bytes: Vec<u8>,
    writes: Vec<(u64, u32)>,
    given: Vec<(Tag, u32)>,
    /// The queues of those whose guest is told at once.
    loud: Vec<u16>,
}

/// While somebody looks at a queue again and again, how long a guest may be without knowing that what it gave has gone, and which part of the queue: it is told once for many, and not once for each.
const MOST_QUIET: Ns = Ns(200_000);
const PART_QUIET: u16 = 4;

impl Later {
    /// Whether the guest is told later that `more` places of this queue were given back.
    fn waits(&self, n: u16, q: &QueueState, more: u16, now: Ns) -> bool {
        q.near && !self.loud.contains(&n) && q.quiet.saturating_add(more) < q.size / PART_QUIET && (q.quiet == 0 || now.0.saturating_sub(q.since.0) < MOST_QUIET.0)
    }
}

impl Cx<'_> {
    pub fn agreed(&self) -> Agreed {
        Agreed(self.s.agreed)
    }
    pub fn now(&mut self) -> Ns {
        self.way.now()
    }
    /// `None` puts it off.
    pub fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.way.wake(timer + 1, at);
    }
    /// The memory of the guest, if the bus lets it be seen. An address that did not come from a [`Chain`] has not been looked at.
    pub fn memory(&mut self) -> Result<&Memory, Fault> {
        self.way.memory().map_err(|_| Fault::Bus)
    }
    pub fn ask(&mut self, ask: Ask, what: Request) {
        self.way.ask(ask, what);
    }
    pub fn forget(&mut self, ask: Ask) {
        self.way.forget(ask);
    }
    /// As in the base: only in `resume`.
    pub fn unsure(&mut self, ask: Ask) {
        self.way.unsure(ask);
    }
    pub fn tell(&mut self, what: Tell) {
        self.way.tell(what);
    }
    /// One that no other request of this device had.
    pub(crate) fn number(&mut self) -> u64 {
        self.s.next.take().0
    }
    /// The number of a request that is not in a [`crate::Work`].
    pub fn alone(&mut self) -> Ask {
        Ask(self.number() | 1 << 63)
    }

    /// Whether the guest gave that queue and nothing is left in it from before.
    pub fn is_open(&self, queue: u16) -> bool {
        // The old interface let a driver use a queue before it said that it was ready, and some did.
        (self.s.status & status::DRIVER_OK != 0 || self.s.old) && !self.s.halted && !self.s.broken && self.s.queues.get(usize::from(queue)).is_some_and(|q| q.ready && q.leaving == 0)
    }
    /// The next buffer of a queue. When there are no more the guest is asked to ring for the next one, before saying so.
    #[inline]
    pub fn take(&mut self, queue: u16, chain: &mut Chain) -> Result<bool, Fault> {
        self.next(queue, chain, false)
    }
    /// As `take`, for a queue that the device looks at again each time that a buffer of it has its answer: while there is one without it the guest is not asked to ring, because nobody has to be woken up.
    #[inline]
    pub fn take_on(&mut self, queue: u16, chain: &mut Chain) -> Result<bool, Fault> {
        self.next(queue, chain, true)
    }
    /// How many places of a queue have buffers that the guest will not have back at the end of this call.
    fn under_way(&self, queue: u16) -> u32 {
        let given: u32 = self.later.given.iter().filter(|(tag, _)| tag.queue == queue).map(|(tag, _)| if self.rules.packed { tag.count.into() } else { 1 }).sum();
        self.s.queues.get(usize::from(queue)).map_or(0, |q| u32::from(q.inside()).saturating_sub(given))
    }
    #[inline]
    fn next(&mut self, queue: u16, chain: &mut Chain, on: bool) -> Result<bool, Fault> {
        if !self.is_open(queue) {
            return Ok(false);
        }
        while self.left > 0 {
            self.left -= 1;
            let Some(q) = self.s.queues.get_mut(usize::from(queue)) else { return Ok(false) };
            let m = self.way.memory().map_err(|_| Fault::Bus)?;
            if q.take(m, self.rules, chain)? {
                chain.tag.queue = queue;
                return Ok(true);
            }
            if q.near {
                q.hush(m, self.rules)?;
                return Ok(false);
            }
            if on && self.under_way(queue) > 0 {
                return Ok(false);
            }
            // Again, because `under_way` looks at all.
            let (Some(q), Ok(m)) = (self.s.queues.get_mut(usize::from(queue)), self.way.memory()) else { return Err(Fault::Bus) };
            if !q.listen(m, self.rules)? {
                return Ok(false);
            }
        }
        self.again();
        Ok(false)
    }
    /// Gives a buffer back, with how many bytes were written from its beginning. The guest sees it at the end of the call.
    #[inline]
    pub fn give(&mut self, tag: Tag, written: u32) {
        if !self.later.loud.contains(&tag.queue) {
            self.later.loud.push(tag.queue);
        }
        self.later.given.push((tag, written));
    }
    /// The same, for one that the guest does not wait for: it sees it there, but if somebody looks at the queue by itself it is told of many at once.
    #[inline]
    pub fn give_quietly(&mut self, tag: Tag, written: u32) {
        self.later.given.push((tag, written));
    }
    /// Writes in those pieces, at the end of the call, as many of `bytes` as there is room for, and says how many. It is for a few of them: they are copied.
    pub fn write(&mut self, pieces: &[(u64, u32)], mut bytes: &[u8]) -> u32 {
        let mut done = 0;
        for (at, len) in pieces {
            let (now, rest) = bytes.split_at(bytes.len().min(*len as usize));
            if now.is_empty() {
                break;
            }
            self.later.bytes.extend(now);
            self.later.writes.push((*at, now.len() as u32));
            bytes = rest;
            done += now.len() as u32;
        }
        done
    }
    /// The guest sees what was given back, and is told.
    fn end(&mut self) -> Result<(), Fault> {
        // One that the guest took away meanwhile is not there any more.
        self.later.given.retain(|(tag, _)| self.s.queues.get(usize::from(tag.queue)).is_some_and(|q| q.ready));
        let later: &Later = self.later;
        let Later { bytes, writes, given, .. } = later;
        let now = if given.iter().any(|(tag, _)| self.s.queues[usize::from(tag.queue)].near) { self.way.now() } else { Ns(0) };
        // How many places those are.
        let places = |q: &QueueState, after: &QueueState, all: &[(Tag, u32)]| if self.rules.packed { q.inside().saturating_sub(after.inside()) } else { all.len() as u16 };
        let together = |a: &(Tag, u32), b: &(Tag, u32)| a.0.queue == b.0.queue;
        // Nothing that may fail comes after the first byte is written, so it is said before; what the guest wants may change meanwhile, and then it is said after.
        let mut said = 0u64;
        for (i, all) in given.chunk_by(together).enumerate() {
            let n = usize::from(all[0].0.queue);
            let q = self.s.queues[n];
            let after = q.after(self.rules, all);
            let more = places(&q, &after, all);
            if later.waits(n as u16, &q, more, now) {
                continue;
            }
            if after.wants(self.way.memory().map_err(|_| Fault::Bus)?, self.rules, q.quiet.saturating_add(more))? {
                self.s.interrupt |= FROM_QUEUE;
                self.way.raise(self.s, Some(n as u16));
                said |= 1 << i.min(63);
            }
        }
        let m = self.way.memory().map_err(|_| Fault::Bus)?;
        let mut from = 0;
        for (at, len) in writes.iter() {
            let to = from + *len as usize;
            m.write(*at, &bytes[from..to]).map_err(|_| Fault::Buffer)?;
            from = to;
        }
        let mut late = Vec::new();
        for (i, all) in given.chunk_by(together).enumerate() {
            let n = all[0].0.queue;
            let q = &mut self.s.queues[usize::from(n)];
            let before = *q;
            q.give(m, self.rules, all)?;
            let more = places(&before, q, all);
            if later.waits(n, &before, more, now) {
                if before.quiet == 0 {
                    q.since = now;
                }
                q.quiet = before.quiet + more;
                continue;
            }
            q.quiet = 0;
            if said >> i.min(63) & 1 == 0 && q.wants(m, self.rules, before.quiet.saturating_add(more))? {
                late.push(n);
            }
        }
        for n in late {
            self.s.interrupt |= FROM_QUEUE;
            self.way.raise(self.s, Some(n));
        }
        Ok(())
    }
    /// How a queue is, for `rewind`: what is taken from here on goes back to it.
    pub fn mark(&self, queue: u16) -> QueueState {
        self.s.queues.get(usize::from(queue)).copied().unwrap_or_default()
    }
    pub fn rewind(&mut self, queue: u16, to: QueueState) {
        if let Some(q) = self.s.queues.get_mut(usize::from(queue)) {
            *q = to;
        }
    }
    /// All the queues are looked at once more, in a turn of its own.
    pub fn again(&mut self) {
        if self.s.again.is_none() {
            let now = self.way.now();
            self.s.again = Some(now);
            self.way.wake(0, Some(now));
        }
    }
    /// What `config` gives is not what it was.
    pub fn config_changed(&mut self) {
        self.s.generation = self.s.generation.wrapping_add(1);
        if self.s.status & status::DRIVER_OK != 0 {
            self.s.interrupt |= FROM_CONFIG;
            self.way.raise(self.s, None);
        }
    }

    pub(crate) fn leaves(&mut self, queue: u16) {
        if let Some(q) = self.s.queues.get_mut(usize::from(queue)) {
            q.leaving = q.leaving.saturating_add(1);
        }
    }
    pub(crate) fn left(&mut self, queue: u16) {
        let Some(q) = self.s.queues.get_mut(usize::from(queue)) else { return };
        q.leaving = q.leaving.saturating_sub(1);
        if q.leaving == 0 {
            self.again();
        }
    }
}

/// The state of a device with that of what all have, and of its way.
#[derive(Clone, PartialEq, Debug)]
pub struct Whole<W, S> {
    pub(crate) way: W,
    pub(crate) core: CoreState,
    pub(crate) device: S,
}

impl<W: State, S: State> Value for Whole<W, S> {
    fn kind(out: &mut String) {
        S::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        let mut to = Writing::new(out, S::NAME, S::VERSION);
        to.field("way", &self.way);
        to.field("core", &self.core);
        to.field("device", &self.device);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let mut from = Reading::new(from, S::NAME, S::VERSION)?;
        let whole = Whole { way: from.field("way", None)?, core: from.field("core", None)?, device: from.field("device", None)? };
        from.end()?;
        Ok(whole)
    }
}
impl<W: State, S: State> State for Whole<W, S> {
    const NAME: &'static str = S::NAME;
    const VERSION: u32 = S::VERSION;
}

/// A device with all that is not of its way.
pub(crate) struct Core<D: Virtio> {
    pub d: D,
    pub s: CoreState,
    pub common: Common,
    most: Vec<u16>,
    chain: Chain,
    later: Later,
}

impl<D: Virtio> Core<D> {
    pub fn new(common: Common, setup: D::Setup) -> Result<Core<D>, Refused> {
        let d = D::new(setup)?;
        let most: Vec<u16> = d.queues().into_iter().map(|n| n.clamp(1, MOST_PLACES)).collect();
        if most.len() > usize::from(MOST_PLACES) {
            return Err(Refused::new(format!("{}: there are at most {MOST_PLACES} queues", D::NAME)));
        }
        let s = fresh(&most, Ask(1));
        Ok(Core { d, s, common, most, chain: Chain::default(), later: Later::default() })
    }
    pub fn queues(&self) -> u16 {
        self.most.len() as u16
    }

    pub fn offers(&self, modern: bool) -> u64 {
        (self.d.offers(modern) | self.common.offers(modern)) & self.d.allows()
    }
    pub fn config(&self) -> Config {
        self.d.config(Agreed(self.s.agreed))
    }

    /// Calls the device. If the guest broke a rule, it stops.
    fn with(&mut self, way: &mut dyn Way, call: impl FnOnce(&mut D, &mut Chain, &mut Cx<'_>) -> Result<(), Fault>) {
        let mut chain = std::mem::take(&mut self.chain);
        let mut cx = Cx { rules: Agreed(self.s.agreed).rules(), way: &mut *way, s: &mut self.s, left: 2 * u32::from(MOST_PLACES), later: &mut self.later };
        let done = call(&mut self.d, &mut chain, &mut cx);
        self.chain = chain;
        if let Err(fault) = done
            && fault != Fault::Bus
        {
            self.broke(fault, way);
        }
    }
    /// The last thing of each call of the base, whatever it did with the device: what was right before a fault is given back all the same.
    #[inline]
    pub fn finish(&mut self, way: &mut dyn Way) {
        if self.later.given.is_empty() && self.later.writes.is_empty() {
            return;
        }
        let mut cx = Cx { rules: Agreed(self.s.agreed).rules(), way: &mut *way, s: &mut self.s, left: 0, later: &mut self.later };
        let done = cx.end();
        self.forget();
        if let Err(fault) = done
            && fault != Fault::Bus
        {
            self.broke(fault, way);
        }
    }
    /// Its state is another one, maybe because a call failed: what that call had to say is not said.
    pub fn forget(&mut self) {
        self.later.bytes.clear();
        self.later.writes.clear();
        self.later.given.clear();
        self.later.loud.clear();
    }
    /// The guest is told of what it was not told yet, if nobody looks at this queue any more or if it is long since. What is given back in this call is seen at its end.
    fn speak(&mut self, queue: u16, way: &mut dyn Way) {
        let rules = Agreed(self.s.agreed).rules();
        let Some(q) = self.s.queues.get_mut(usize::from(queue)).filter(|q| q.quiet > 0 && q.ready) else { return };
        if q.near && way.now().0.saturating_sub(q.since.0) < MOST_QUIET.0 {
            return;
        }
        // Without the bus it is told once it is back.
        let Ok(m) = way.memory() else { return };
        let wants = q.wants(m, rules, q.quiet);
        q.quiet = 0;
        match wants {
            Ok(true) => {
                self.s.interrupt |= FROM_QUEUE;
                way.raise(&self.s, Some(queue));
            }
            Ok(false) => {}
            Err(fault) => self.broke(fault, way),
        }
    }
    fn broke(&mut self, _fault: Fault, way: &mut dyn Way) {
        if std::mem::replace(&mut self.s.broken, true) {
            return;
        }
        // The old interface has no way to say it.
        if Agreed(self.s.agreed).modern() {
            self.s.status |= status::NEEDS_RESET;
            if self.s.status & status::DRIVER_OK != 0 {
                self.s.interrupt |= FROM_CONFIG;
                way.raise(&self.s, None);
            }
        }
    }

    /// What the guest takes, 32 bits at a time.
    pub fn want(&mut self, high: bool, value: u32, modern: bool) {
        if self.s.status & (status::FEATURES_OK | status::DRIVER_OK) != 0 {
            return;
        }
        let shift = if high { 32 } else { 0 };
        self.s.wanted = self.s.wanted & !(0xffff_ffff << shift) | u64::from(value) << shift;
        if !modern {
            self.s.agreed = self.s.wanted & self.offers(false);
        }
    }
    pub fn wanted(&self, high: bool) -> u32 {
        (self.s.wanted >> if high { 32 } else { 0 }) as u32
    }
    /// What it offers, 32 bits at a time.
    pub fn offered(&self, which: u32, modern: bool) -> u32 {
        match which {
            0 => self.offers(modern) as u32,
            1 if modern => (self.offers(true) >> 32) as u32,
            _ => 0,
        }
    }

    pub fn status(&self) -> u8 {
        // Until nothing of before can touch its memory, it is not told that it has begun again.
        if self.s.status == 0 && self.s.queues.iter().any(|q| q.leaving > 0) { status::NEEDS_RESET } else { self.s.status }
    }
    pub fn write_status(&mut self, value: u8, modern: bool, way: &mut dyn Way) {
        if value == 0 {
            return self.begin(true, way);
        }
        self.s.old = !modern;
        let mut value = value & !status::NEEDS_RESET | self.s.status & status::NEEDS_RESET;
        let comes = value & !self.s.status;
        if modern && comes & status::FEATURES_OK != 0 {
            if self.s.wanted & !self.offers(true) == 0 && self.s.wanted & features::VERSION_1 != 0 && self.d.fits(Agreed(self.s.wanted)) {
                self.s.agreed = self.s.wanted;
            } else {
                value &= !status::FEATURES_OK;
            }
        }
        // Without having agreed there is nothing to begin with.
        if modern && value & status::FEATURES_OK == 0 {
            value &= !status::DRIVER_OK;
        }
        self.s.status = value;
        if comes & value & status::DRIVER_OK != 0 {
            self.start(way);
        }
    }
    fn start(&mut self, way: &mut dyn Way) {
        self.s.halted = way.memory().is_err();
        if self.s.halted {
            self.s.status &= !status::DRIVER_OK;
        } else {
            self.with(way, |d, _, cx| {
                for q in cx.s.queues.iter().filter(|q| q.ready) {
                    q.there(cx.way.memory().map_err(|_| Fault::Bus)?, cx.rules)?;
                }
                d.started(cx)
            });
            self.look(way);
        }
    }

    /// The guest lets it use the bus, or does not any more.
    pub fn bus(&mut self, on: bool, way: &mut dyn Way) {
        if !on && self.s.status & status::DRIVER_OK != 0 {
            self.s.status &= !status::DRIVER_OK;
            self.s.halted = true;
            self.with(way, |d, _, cx| {
                d.halted(cx);
                Ok(())
            });
        } else if on && self.s.halted {
            self.s.status |= status::DRIVER_OK;
            self.start(way);
        }
    }

    /// Something may be in this queue.
    pub fn rung(&mut self, queue: u16, way: &mut dyn Way) {
        self.with(way, |d, chain, cx| if cx.is_open(queue) { d.rung(queue, chain, cx) } else { Ok(()) });
    }
    /// Looks at all of them.
    fn look(&mut self, way: &mut dyn Way) {
        for queue in 0..self.queues() {
            self.rung(queue, way);
            self.speak(queue, way);
        }
    }

    /// Changes where a queue is, while the guest has not given it yet.
    pub fn arrange(&mut self, queue: u16, change: impl FnOnce(&mut QueueState)) {
        if let Some(q) = self.s.queues.get_mut(usize::from(queue)).filter(|q| !q.ready) {
            change(q);
        }
    }
    pub fn queue(&self, queue: u16) -> Option<&QueueState> {
        self.s.queues.get(usize::from(queue))
    }
    pub fn most(&self, queue: u16) -> u16 {
        self.most.get(usize::from(queue)).copied().unwrap_or(0)
    }
    fn packed(&self) -> bool {
        Agreed(self.s.agreed).has(features::PACKED)
    }
    /// A size that may not be is not taken, and the one before stays.
    pub fn size(&mut self, queue: u16, size: u32) {
        let (most, packed) = (self.most(queue), self.packed());
        if let Some(size) = u16::try_from(size).ok().filter(|n| QueueState::may_be(*n, most, packed)) {
            self.arrange(queue, |q| q.size = size);
        }
    }
    /// The guest gives a queue.
    pub fn open(&mut self, queue: u16, way: &mut dyn Way) {
        let (most, packed) = (self.most(queue), self.packed());
        let running = self.s.status & status::DRIVER_OK != 0;
        let Some(q) = self.s.queues.get_mut(usize::from(queue)).filter(|q| !q.ready) else { return };
        if !QueueState::may_be(q.size, most, packed) {
            return self.broke(Fault::Table, way);
        }
        q.ready = true;
        let q = *q;
        if running {
            self.with(way, |_, _, cx| q.there(cx.way.memory().map_err(|_| Fault::Bus)?, cx.rules));
            self.rung(queue, way);
        }
    }
    /// Where the old interface puts a queue: its three parts from there on, the last one from a multiple of `align` on.
    pub fn old_queue(&mut self, queue: u16, at: u64, align: u64, way: &mut dyn Way) {
        let size = self.queue(queue).map_or(0, |q| q.size.into());
        self.close(queue, way);
        self.size(queue, size);
        self.arrange(queue, |q| {
            q.table = at;
            q.driver = at + 16 * u64::from(q.size);
            q.device = (q.driver + 2 * (3 + u64::from(q.size))).next_multiple_of(align);
        });
        self.open(queue, way);
    }
    /// Changes one half of an address of a queue: 0 its table, 1 what the driver writes, 2 what the device does.
    pub fn half(&mut self, queue: u16, which: u64, high: bool, value: u32) {
        self.arrange(queue, |q| {
            let to = match which {
                0 => &mut q.table,
                1 => &mut q.driver,
                _ => &mut q.device,
            };
            *to = if high { *to & 0xffff_ffff | u64::from(value) << 32 } else { *to & !0xffff_ffff | u64::from(value) };
        });
    }
    /// The guest wrote what may not be written.
    pub fn wrong(&mut self, what: &'static str, way: &mut dyn Way) {
        self.broke(Fault::Device(what), way);
    }
    /// The guest takes it away.
    pub fn close(&mut self, queue: u16, way: &mut dyn Way) {
        if usize::from(queue) >= self.most.len() {
            return;
        }
        self.with(way, |d, _, cx| {
            d.stop(Some(queue), true, cx);
            Ok(())
        });
        let most = self.most(queue);
        if let Some(q) = self.s.queues.get_mut(usize::from(queue)) {
            let leaving = q.leaving;
            *q = QueueState::new(most);
            q.leaving = leaving;
        }
    }

    /// What is beyond it reads as ones.
    pub fn read_config(&self, at: u64) -> u64 {
        let mut b = [0xff; 8];
        for (to, from) in b.iter_mut().zip(self.config().as_slice().get(at as usize..).unwrap_or_default()) {
            *to = *from;
        }
        u64::from_le_bytes(b)
    }
    pub fn write_config(&mut self, at: usize, bytes: &[u8], way: &mut dyn Way) {
        if at.checked_add(bytes.len()).is_some_and(|end| end <= self.config().len) {
            self.with(way, |d, _, cx| {
                d.write_config(at, bytes, cx);
                Ok(())
            });
        }
    }
    /// The guest saw why it was interrupted.
    pub fn seen(&mut self, bits: u8, way: &mut dyn Way) {
        self.s.interrupt &= !bits;
        way.lower(&self.s);
    }

    /// It begins again. If only the device does, what is under way is waited for; if the machine does, whoever resets it has seen to it.
    fn begin(&mut self, wait: bool, way: &mut dyn Way) {
        self.with(way, |d, _, cx| {
            d.stop(None, wait, cx);
            Ok(())
        });
        let mut s = fresh(&self.most, self.s.next);
        if wait {
            for (new, old) in s.queues.iter_mut().zip(&self.s.queues) {
                new.leaving = old.leaving;
            }
        }
        self.s = s;
        way.wake(0, None);
        way.lower(&self.s);
        self.with(way, |d, _, cx| {
            d.reset(!wait, cx);
            Ok(())
        });
    }
    pub fn reset(&mut self, _why: Reset, way: &mut dyn Way) {
        self.begin(false, way);
    }
    pub fn resume(&mut self, way: &mut dyn Way) {
        // Whoever looked at a queue may not be here: it is seen what there is, and the guest rings again.
        for q in self.s.queues.iter_mut().filter(|q| q.near) {
            q.near = false;
            self.s.again = Some(way.now());
        }
        way.wake(0, self.s.again);
        way.lower(&self.s);
        self.with(way, |d, _, cx| {
            d.resume(cx);
            Ok(())
        });
    }
    pub fn due(&mut self, timer: u16, way: &mut dyn Way) {
        match timer.checked_sub(1) {
            None => {
                self.s.again = None;
                self.look(way);
            }
            Some(timer) => self.with(way, |d, _, cx| d.due(timer, cx)),
        }
    }
    pub fn answered(&mut self, ask: Ask, answer: &Answer, way: &mut dyn Way) {
        self.with(way, |d, _, cx| d.answered(ask, answer, cx));
    }
    /// By a line of a queue it is as if the guest had rung.
    pub fn message(&mut self, line: u16, at: u64, data: u64, way: &mut dyn Way) {
        match line.checked_sub(self.queues()) {
            None => {
                if let Some(q) = self.s.queues.get_mut(usize::from(line)) {
                    q.near = at == NEAR;
                }
                self.rung(line, way);
                self.speak(line, way);
            }
            Some(line) => self.with(way, |d, _, cx| d.message(line, at, data, cx)),
        }
    }

    /// `modern`: whether its way offers the new interface, the old one, or both (`None`).
    pub fn check(&self, s: &CoreState, device: &D::State, modern: Option<bool>) -> Result<(), Refused> {
        let agreed = Agreed(s.agreed);
        let offered = self.offers(modern.unwrap_or(agreed.modern())) | D::CHANGES;
        let good = s.queues.len() == self.most.len()
            && s.agreed & !offered == 0
            && s.interrupt <= 3
            && s.next.0 < 1 << 40
            && s.queues.iter().zip(&self.most).all(|(q, most)| q.good(*most, agreed.has(features::PACKED)));
        if !good {
            return Err(Refused::new("what it agreed with its guest cannot be"));
        }
        self.d.check(device, s.next.0)
    }
}

fn fresh(most: &[u16], next: Ask) -> CoreState {
    CoreState { status: 0, wanted: 0, agreed: 0, broken: false, halted: false, old: false, interrupt: 0, generation: 0, queues: most.iter().map(|n| QueueState::new(*n)).collect(), again: None, next }
}
