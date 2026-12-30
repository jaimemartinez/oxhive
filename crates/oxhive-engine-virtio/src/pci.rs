// Spec: docs/engine-specs/virtio-common.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Virtio Over PCI Bus" and its "Legacy Interfaces"
//! A device of VirtIO in a PCI bus, with the interface of 1.0, the old one, or both.
//!
//! BAR 4 has the new one in four parts, BAR 0 the old one in ports, and BAR 1 the table of messages.
use crate::agree::{Common, Core, CoreState, Virtio, Way, Whole, options};
use oxhive_engine_base::{Answer, Area, Ask, Beyond, Kind, Lines, Memory, Ns, Opt, Options, Place, Refused, Request, Reset, Size, Tell, Value, state};
use oxhive_engine_pci::{About, Bar, Cap, Cx, Function, Link, Messages, Pci, Seat, Wide};

/// No message.
const NONE: u16 = 0xffff;
/// Pages and alignment of the old interface.
const PAGE: u64 = 4096;
/// How long each part of BAR 4 is but the last, one after another.
const PART: u64 = 0x1000;
/// The areas in which there are bells, and where the old one is.
pub(crate) const NOTIFY: &str = "virtio-pci-notify";
pub(crate) const OLD: &str = "virtio-pci";
pub(crate) const OLD_BELL: u64 = 0x10;
/// How far one bell is from the next one in an area of that size: see `VirtioPci::notices`.
pub(crate) fn apart(size: u64) -> u64 {
    if size == PART { 4 } else { PART }
}
const COMMON: u16 = 0;
const INTERRUPT: u16 = 1;
const DEVICE: u16 = 2;
const NOTICES: u16 = 3;
/// By this feature of the old interface a driver says that it takes whatever it reads.
const BAD: u32 = 1 << 30;
const COMMAND: usize = 4;
const MASTER: u8 = 4;
/// The capability with which a firmware that cannot reach the BARs goes through the configuration.
const WINDOW: u8 = 5;

/// The names of a kind of device in a PCI bus, in the order of [`crate::Look::names`].
pub const fn kinds<D: Virtio>() -> [Kind; 3] {
    [Kind::of::<Pci<VirtioPci<D, 0>>>(), Kind::of::<Pci<VirtioPci<D, 1>>>(), Kind::of::<Pci<VirtioPci<D, 2>>>()]
}

/// The name of a kind that has only the new interface.
pub const fn kind<D: Virtio>() -> [Kind; 1] {
    [Kind::of::<Pci<VirtioPci<D, 0>>>()]
}

state! {
    /// What is only of this way.
    pub struct PciWay: "virtio-pci", version 1 {
        offers_which: u32,
        takes_which: u32,
        queue: u16,
        /// The message of the configuration, and that of each queue.
        message: u16,
        messages: Vec<u16>,
        /// Of the old interface: the page of each queue.
        pages: Vec<u32>,
    }
}
fn fresh(queues: u16) -> PciWay {
    PciWay { offers_which: 0, takes_which: 0, queue: 0, message: NONE, messages: vec![NONE; queues.into()], pages: vec![0; queues.into()] }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup<S> {
    pub modern: bool,
    /// The old interface. `None`: if it is not in a port of PCI Express.
    pub old: Option<bool>,
    /// How many messages; `None` for as many as the device wants, and 0 for none.
    pub messages: Option<u16>,
    /// Each queue has a page for its notices.
    pub page_per_queue: bool,
    pub common: Common,
    pub device: S,
}

/// With the name `NAME` of those of [`crate::Look::names`].
pub struct VirtioPci<D: Virtio, const NAME: usize> {
    pub(crate) core: Core<D>,
    s: PciWay,
    modern: bool,
    old: Option<bool>,
    messages: u16,
    /// Between the notices of a queue and those of the next one.
    apart: u32,
    /// Only for `state`.
    whole: Whole<PciWay, D::State>,
}

struct Slot<'a, 'b, 'c> {
    cx: &'a mut Cx<'b, 'c>,
    message: u16,
    messages: &'a [u16],
}

impl Way for Slot<'_, '_, '_> {
    #[inline]
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        self.cx.memory()
    }
    fn now(&mut self) -> Ns {
        self.cx.now()
    }
    fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.cx.wake(timer, at);
    }
    fn ask(&mut self, ask: Ask, what: Request) {
        self.cx.ask(ask, what);
    }
    fn forget(&mut self, ask: Ask) {
        self.cx.forget(ask);
    }
    fn unsure(&mut self, ask: Ask) {
        self.cx.unsure(ask);
    }
    fn tell(&mut self, what: Tell) {
        self.cx.tell(what);
    }
    fn raise(&mut self, s: &CoreState, queue: Option<u16>) {
        let n = queue.map_or(self.message, |q| self.messages.get(usize::from(q)).copied().unwrap_or(NONE));
        if n != NONE && matches!(self.cx.messages(), Messages::Msix(_)) {
            self.cx.message(n.into());
        }
        self.lower(s);
    }
    fn lower(&mut self, s: &CoreState) {
        // `Pci` shows it only if the guest has no messages.
        self.cx.pin(s.interrupt != 0);
    }
}

const OWN: &[Opt] = &[
    Opt { name: "disable-legacy", kind: "text", about: "on, off or auto: without the old interface; by itself, only in a port of PCI Express" },
    Opt { name: "disable-modern", kind: "yes", about: "without the interface of 1.0" },
    Opt { name: "vectors", kind: "number", about: "how many messages it has; 0 for only its pin" },
    Opt { name: "page-per-vq", kind: "yes", about: "each queue has a page for its notices" },
];

/// A capability that says where a part is.
fn part(kind: u8, at: u8, bar: u8, offset: u64, len: u64, more: &[u8]) -> Cap {
    let mut bytes = vec![16 + more.len() as u8, kind, bar, 0, 0, 0];
    bytes.extend((offset as u32).to_le_bytes());
    bytes.extend((len as u32).to_le_bytes());
    bytes.extend(more);
    // In the window the guest writes which BAR, from where and how long, and the four bytes that go through it.
    let mask = (0..bytes.len()).map(|n| if kind == WINDOW && (n == 2 || n >= 6) { 0xff } else { 0 }).collect();
    Cap::Plain { id: 9, at: Some(at), clears: vec![0; bytes.len()], bytes, mask }
}

/// Where the capabilities are. Saved machines and those who look at a machine from outside see it.
struct Places {
    common: u8,
    interrupt: u8,
    device: u8,
    notices: u8,
    window: u8,
    messages: u8,
}
const ROOT: Places = Places { common: 0x40, interrupt: 0x50, device: 0x60, notices: 0x70, window: 0x84, messages: 0x98 };
const PORT: Places = Places { common: 0x84, interrupt: 0x94, device: 0xa4, notices: 0xb4, window: 0xc8, messages: 0xdc };

impl<D: Virtio, const NAME: usize> VirtioPci<D, NAME> {
    const ALL: &'static [Opt] = &options(OWN, D::OPTIONS);

    fn split<'a, 'b, 'c>(&'a mut self, cx: &'a mut Cx<'b, 'c>) -> (&'a mut Core<D>, Slot<'a, 'b, 'c>) {
        (&mut self.core, Slot { cx, message: self.s.message, messages: &self.s.messages })
    }
    fn again(&mut self) {
        self.s = fresh(self.core.queues());
    }
    fn write_status(&mut self, value: u8, modern: bool, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.write_status(value, modern, &mut way);
        if value == 0 {
            self.again();
        }
    }
    /// The number of a message that the guest wants for something. One that there is not reads back as none.
    fn which(&self, value: u32) -> u16 {
        u16::try_from(value & 0xffff).ok().filter(|n| *n < self.messages).unwrap_or(NONE)
    }
    fn queue_message(&self) -> u16 {
        self.s.messages.get(usize::from(self.s.queue)).copied().unwrap_or(NONE)
    }
    fn set_queue_message(&mut self, value: u32) {
        let n = self.which(value);
        if let Some(to) = self.s.messages.get_mut(usize::from(self.s.queue)) {
            *to = n;
        }
    }
    /// Why it interrupts, which is seen only once.
    fn interrupt(&mut self, cx: &mut Cx<'_, '_>) -> u32 {
        let now = self.core.s.interrupt;
        let (core, mut way) = self.split(cx);
        core.seen(0xff, &mut way);
        now.into()
    }

    fn common(&self, at: u64) -> u32 {
        let (s, core) = (&self.s, &self.core);
        let q = core.queue(s.queue);
        let half = |n: u64| (n >> (8 * (at & 4))) as u32;
        match at {
            0x00 => s.offers_which,
            0x04 => core.offered(s.offers_which, true),
            0x08 => s.takes_which,
            0x0c if s.takes_which < 2 => core.wanted(s.takes_which == 1),
            0x10 => s.message.into(),
            0x12 => core.queues().into(),
            0x14 => core.status().into(),
            0x15 => core.s.generation.into(),
            0x16 => s.queue.into(),
            0x18 => q.map_or(0, |q| q.size.into()),
            0x1a => self.queue_message().into(),
            0x1c => q.is_some_and(|q| q.ready).into(),
            0x1e => s.queue.into(),
            0x20 | 0x24 => q.map_or(0, |q| half(q.table)),
            0x28 | 0x2c => q.map_or(0, |q| half(q.driver)),
            0x30 | 0x34 => q.map_or(0, |q| half(q.device)),
            // It is 1 until what was in it has ended.
            0x3a => q.is_some_and(|q| q.leaving > 0).into(),
            _ => 0,
        }
    }
    fn write_common(&mut self, at: u64, value: u32, cx: &mut Cx<'_, '_>) {
        let queue = self.s.queue;
        match at {
            0x00 => self.s.offers_which = value,
            0x08 => self.s.takes_which = value,
            0x0c if self.s.takes_which < 2 => self.core.want(self.s.takes_which == 1, value, true),
            0x10 => self.s.message = self.which(value),
            0x14 => self.write_status(value as u8, true, cx),
            0x16 => self.s.queue = value as u16,
            0x18 => self.core.size(queue, value & 0xffff),
            0x1a => self.set_queue_message(value),
            0x1c => {
                let (core, mut way) = self.split(cx);
                if value & 0xffff == 1 { core.open(queue, &mut way) } else { core.wrong("wrong value for queue_enable", &mut way) }
            }
            0x20..0x38 if at & 3 == 0 => self.core.half(queue, (at - 0x20) >> 3, at & 4 != 0, value),
            0x3a if value & 0xffff == 1 => {
                let (core, mut way) = self.split(cx);
                core.close(queue, &mut way);
            }
            _ => {}
        }
    }

    /// Where the configuration begins in the old interface: after the messages, if they are on.
    fn old_config(cx: &Cx<'_, '_>) -> u64 {
        if matches!(cx.messages(), Messages::Msix(_)) { 24 } else { 20 }
    }
    fn read_old(&mut self, at: u64, cx: &mut Cx<'_, '_>) -> u64 {
        let config = Self::old_config(cx);
        if at >= config {
            return self.core.read_config(at - config);
        }
        let n = self.s.queue;
        let value: u32 = match at {
            0x00 => self.core.offered(0, false) | BAD,
            0x04 => self.core.wanted(false),
            0x08 => self.s.pages.get(usize::from(n)).copied().unwrap_or(0),
            0x0c => self.core.most(n).into(),
            0x0e => n.into(),
            0x12 => self.core.status().into(),
            0x13 => self.interrupt(cx),
            0x14 => self.s.message.into(),
            0x16 => self.queue_message().into(),
            _ => 0,
        };
        value.into()
    }
    fn write_old(&mut self, at: u64, size: Size, value: u32, cx: &mut Cx<'_, '_>) {
        let config = Self::old_config(cx);
        if at >= config {
            let (core, mut way) = self.split(cx);
            return core.write_config((at - config) as usize, &value.to_le_bytes()[..size.bytes().min(4)], &mut way);
        }
        let n = self.s.queue;
        match at {
            // One that takes what it does not know gets what it cannot do without, which is nothing.
            0x04 => self.core.want(false, if value & BAD != 0 { 0 } else { value }, false),
            0x08 if value == 0 => self.write_status(0, false, cx),
            0x08 => {
                let Some(page) = self.s.pages.get_mut(usize::from(n)) else { return };
                *page = value;
                let (core, mut way) = self.split(cx);
                core.old_queue(n, u64::from(value) * PAGE, PAGE, &mut way);
            }
            0x0e => self.s.queue = value as u16,
            OLD_BELL => self.ring(value as u16, cx),
            0x12 => {
                if value as u8 == 3 {
                    // Linux before 2.6.34 forgets to let it use the bus.
                    let now = cx.config()[COMMAND];
                    cx.set_config(COMMAND, &[now | MASTER]);
                    self.bus(cx);
                }
                self.write_status(value as u8, false, cx);
            }
            0x14 => self.s.message = self.which(value),
            0x16 => self.set_queue_message(value),
            _ => {}
        }
    }

    fn ring(&mut self, queue: u16, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.rung(queue, &mut way);
    }
    /// The guest may have let it use the bus, or not any more.
    fn bus(&mut self, cx: &mut Cx<'_, '_>) {
        let on = cx.memory().is_ok();
        let (core, mut way) = self.split(cx);
        core.bus(on, &mut way);
    }

    fn notices(&self) -> u64 {
        if self.apart == 4 { PART } else { u64::from(self.apart) * 1024 }
    }
    /// What the guest wants through the window, and where its four bytes are in the configuration. `None` if there is no such thing, or if none of them is among these.
    fn window(&self, at: usize, len: usize, cx: &Cx<'_, '_>) -> Option<(usize, Place, Size)> {
        let cap = usize::from(if cx.seat().link == Link::Port { PORT.window } else { ROOT.window });
        let data = cap + 16;
        if !self.modern || at >= data + 4 || at + len <= data {
            return None;
        }
        let c = cx.config().get(cap..data)?;
        let long = |n: usize| u32::from_le_bytes([c[n], c[n + 1], c[n + 2], c[n + 3]]);
        let size = [Size::One, Size::Two, Size::Four].into_iter().find(|s| s.bytes() as u32 == long(12))?;
        let from = u64::from(long(8)) & !(size.bytes() as u64 - 1);
        let area = (from / PART).min(NOTICES.into());
        let end = PART * u64::from(NOTICES) + self.notices();
        (c[4] == 4 && from < end).then_some((data, Place { area: area as u16, at: from - area * PART }, size))
    }
}

impl<D: Virtio, const NAME: usize> VirtioPci<D, NAME> {
    fn finish(&mut self, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.finish(&mut way);
    }
}

impl<D: Virtio, const NAME: usize> Function for VirtioPci<D, NAME> {
    const NAME: &'static str = D::PCI.names[NAME];
    type Setup = Setup<D::Setup>;
    type State = Whole<PciWay, D::State>;

    const OPTIONS: &'static [Opt] = Self::ALL.split_at(OWN.len() + Common::OPTIONS.len() + D::OPTIONS.len()).0;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        let old = match options.text("disable-legacy") {
            None | Some("auto") => None,
            Some(_) => options.yes("disable-legacy")?.map(|off| !off),
        };
        let modern = !options.yes("disable-modern")?.unwrap_or(false);
        let (modern, old) = match NAME {
            1 => (true, Some(true)),
            2 => (true, Some(false)),
            _ => (modern, old),
        };
        // Those that another process serves refuse it. The rest have only the new one, and take the option without a word.
        let modern = modern || D::PCI.old.is_none() && !D::PCI.names[0].starts_with("vhost-user");
        if D::PCI.old.is_none() && !modern {
            return Err(Refused::new("device is modern-only, use disable-legacy=on"));
        }
        if !modern && old == Some(false) {
            return Err(Refused::new("device cannot work as neither modern nor legacy mode is enabled"));
        }
        let messages: Option<u16> = options.fitting("vectors")?;
        if messages.is_some_and(|n| n > 2048) {
            return Err(Refused::new("vectors: there are no more than 2048"));
        }
        Ok(Setup { modern, old, messages, page_per_queue: options.yes("page-per-vq")?.unwrap_or(false), common: Common::setup(options)?, device: D::setup(options)? })
    }
    fn new(setup: Self::Setup) -> Result<Self, Refused> {
        let mut core = Core::<D>::new(setup.common, setup.device)?;
        let s = fresh(core.queues());
        let whole = Whole { way: s.clone(), core: core.s.clone(), device: core.d.state().clone() };
        let messages = setup.messages.unwrap_or_else(|| core.d.messages()).min(2048);
        let old = if D::PCI.old.is_none() { Some(false) } else { setup.old };
        Ok(VirtioPci { core, s, modern: setup.modern, old, messages, apart: if setup.page_per_queue { 4096 } else { 4 }, whole })
    }

    fn about(&self, seat: &Seat) -> About {
        let port = seat.link == Link::Port;
        let old = self.old.unwrap_or(!port || !self.modern);
        let at = if port { PORT } else { ROOT };
        let (mut bars, mut caps) = (Vec::new(), Vec::new());
        if port {
            caps.push(Cap::Express { at: Some(0x40), version: 2, resets: true, link: 0 });
            caps.push(Cap::Power { at: Some(0x7c) });
        }
        if self.modern {
            let notices = self.notices();
            caps.extend([
                part(1, at.common, 4, 0, PART, &[]),
                part(3, at.interrupt, 4, PART, PART, &[]),
                part(4, at.device, 4, 2 * PART, PART, &[]),
                part(2, at.notices, 4, 3 * PART, notices, &self.apart.to_le_bytes()),
                part(WINDOW, at.window, 0, 0, 0, &[0; 4]),
            ]);
            // In the order of `COMMON` and the rest: they are the first areas, whatever else there is.
            let names = [("virtio-pci-common", PART), ("virtio-pci-isr", PART), ("virtio-pci-device", PART), (NOTIFY, notices)];
            let parts = (0..).zip(names).map(|(n, (name, len))| (n * PART, Area::new(name, len))).collect();
            bars.push(Bar { number: 4, wide: Wide::Prefetch64, size: (3 * PART + notices).next_power_of_two(), parts });
        }
        if old {
            let len = (24 + self.core.config().as_slice().len() as u64).next_power_of_two();
            bars.push(Bar::new(0, Wide::Ports, Area::new(OLD, len)));
        }
        if self.messages > 0 {
            let (cap, bar) = Cap::msix_alone(1, self.messages);
            bars.push(bar);
            caps.push(match cap {
                Cap::Msix { count, table, pending, .. } => Cap::Msix { at: Some(at.messages), count, table, pending },
                cap => cap,
            });
        }
        let queues = self.core.queues();
        let mut lines_in = vec![Lines { name: "bell", first: 0, count: queues }];
        if D::LINES > 0 {
            lines_in.push(Lines { name: "device", first: queues, count: D::LINES });
        }
        let id = D::ID as u16;
        About {
            vendor: 0x1af4,
            device: D::PCI.old.filter(|_| old).unwrap_or(0x1040 + id),
            revision: u8::from(!old),
            class: D::PCI.class,
            subsystem: old.then_some((0x1af4, id)),
            pin: Some(0),
            express: port,
            bars,
            caps,
            lines_in,
            ..About::default()
        }
    }

    fn state(&mut self) -> &mut Self::State {
        // Asked for when it is made. After each call it is `keep`.
        self.whole = Whole { way: self.s.clone(), core: self.core.s.clone(), device: self.core.d.state().clone() };
        &mut self.whole
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self::State) {
        self.s.keep(&mut kept.way);
        self.core.s.keep(&mut kept.core);
        self.core.d.state().keep(&mut kept.device);
    }
    fn put(&mut self, state: Self::State) {
        self.s = state.way;
        self.core.s = state.core;
        self.core.forget();
        *self.core.d.state() = state.device;
    }
    fn stays(&self) -> Option<std::borrow::Cow<'static, str>> {
        self.core.d.stays()
    }
    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        let queues = usize::from(self.core.queues());
        let known = |n: &u16| *n == NONE || *n < self.messages;
        if s.way.messages.len() != queues || s.way.pages.len() != queues || !known(&s.way.message) || !s.way.messages.iter().all(known) {
            return Err(Refused::new("the messages of its queues cannot be"));
        }
        self.core.check(&s.core, &s.device, None)
    }

    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.resume(&mut way);
        core.finish(&mut way);
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.reset(why, &mut way);
        core.finish(&mut way);
        self.again();
    }

    fn read(&mut self, place: Place, size: Size, cx: &mut Cx<'_, '_>) -> u64 {
        let area = if self.modern { place.area } else { place.area + NOTICES + 1 };
        let value = match area {
            COMMON => self.common(place.at).into(),
            INTERRUPT if place.at == 0 => self.interrupt(cx).into(),
            DEVICE => self.core.read_config(place.at),
            INTERRUPT | NOTICES => 0,
            _ => self.read_old(place.at, cx),
        };
        value & size.mask()
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx<'_, '_>) {
        let area = if self.modern { place.area } else { place.area + NOTICES + 1 };
        match area {
            COMMON => self.write_common(place.at, value as u32, cx),
            INTERRUPT => {}
            DEVICE => {
                let (core, mut way) = self.split(cx);
                core.write_config(place.at as usize, &value.to_le_bytes()[..size.bytes()], &mut way);
            }
            NOTICES => {
                if let Ok(queue) = u16::try_from(place.at / u64::from(self.apart)) {
                    self.ring(queue, cx);
                }
            }
            _ => self.write_old(place.at, size, value as u32, cx),
        }
        self.finish(cx);
    }
    fn looked_at(&mut self, at: usize, len: usize, cx: &mut Cx<'_, '_>) {
        if let Some((data, place, size)) = self.window(at, len, cx) {
            let value = self.read(place, size, cx);
            cx.set_config(data, &value.to_le_bytes()[..size.bytes()]);
        }
    }
    fn configured(&mut self, at: usize, len: usize, cx: &mut Cx<'_, '_>) {
        if at < COMMAND + 2 && at + len > COMMAND {
            self.bus(cx);
        }
        if let Some((data, place, size)) = self.window(at, len, cx) {
            let mut value = [0; 8];
            if let Some(from) = cx.config().get(data..data + size.bytes()) {
                value[..from.len()].copy_from_slice(from);
            }
            self.write(place, size, u64::from_le_bytes(value), cx);
        }
        self.finish(cx);
    }

    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.message(line, at, data, &mut way);
        core.finish(&mut way);
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.due(timer, &mut way);
        core.finish(&mut way);
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        let (core, mut way) = self.split(cx);
        core.answered(ask, answer, &mut way);
        core.finish(&mut way);
    }
}
