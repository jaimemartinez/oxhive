// Spec: docs/engine-specs/vhost-user-front.md
//! Devices whose queues are served by another process, or by the kernel, that shares the memory of the guest. Here is only what the guest sees of them, and who has the queues now.
//!
//! - The queues that the guest gave are lent all at once (`Request::Lend`), and come back all at once with how far each one got (`Answer::Places`). When something changes they are asked for, and lent again as they are then.
//! - The guest takes its queues away, or begins again: until the other one has ended what it had, the device says that it has not finished yet, as with a request to a drive.
//! - The state has them always as they were when they last came back. Whoever stops the machine makes them come back before taking it.
//! - What the other one says is not believed: a place that cannot be, or none at all, stops the device until the guest resets it.
//! - What the device offers, and its configuration, are of the other process. The program asks it before it makes the device, and gives them with two options.
use crate::agree::{Agreed, Config, Cx, Virtio, features};
use crate::queue::{Chain, Fault, MOST_PLACES};
use crate::Look;
use oxhive_engine_base::{Answer, Ask, Opt, Options, Refused, Request, Shared, Tell, state};

/// The lines of these devices, after those of the queues. Whoever has the queues gave something back in the one that the message says.
pub const GIVES: u16 = 0;
/// Eight bytes of the configuration are others now: where, and which. The guest hears of it with the next one.
pub const CHANGES: u16 = 1;
pub const CHANGED: u16 = 2;

pub const BLK: u8 = 0;
pub const FS: u8 = 1;
pub const GPIO: u8 = 2;

/// In the place of a queue that the guest took away while it was lent.
const NONE: u16 = u16::MAX;

state! {
    /// Who has the queues.
    #[derive(Default)]
    pub struct Out: "virtio-lent", version 1 {
        /// The request that has them, and which ones, in their order.
        out: Option<Ask>,
        queues: Vec<u16>,
        /// The one that wants them back, and those that the guest waits for.
        back: Option<Ask>,
        waits: Vec<u16>,
        /// They did not come back when they were asked for. Whoever has them may still write, so none is lent until the whole machine begins again.
        lost: bool,
    }
}

impl Out {
    pub fn check(&self, queues: usize, next: u64) -> Result<(), Refused> {
        let ask = |a: &Ask| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next;
        let real = |q: &u16| usize::from(*q) < queues;
        let once = |all: &[u16]| all.iter().enumerate().all(|(n, q)| *q == NONE || !all[..n].contains(q));
        let good = self.out.iter().chain(&self.back).all(ask)
            && self.out != self.back.or(Some(Ask(0)))
            && self.out.is_some() != self.queues.is_empty()
            && self.queues.len() <= queues
            && self.queues.iter().all(|q| *q == NONE || real(q))
            && self.waits.iter().all(real)
            && once(&self.queues)
            && once(&self.waits);
        if good { Ok(()) } else { Err(Refused::new("the queues that were lent cannot be")) }
    }

    /// Lends what the guest has given, unless they are away already.
    pub fn lend(&mut self, cx: &mut Cx<'_>) {
        if self.out.is_some() || self.back.is_some() || self.lost {
            return;
        }
        let all = cx.lends();
        if !all.is_empty() {
            self.queues = all.iter().map(|q| q.number).collect();
            self.out = Some(self.ask(cx, all));
        }
    }
    fn ask(&self, cx: &mut Cx<'_>, queues: Vec<Shared>) -> Ask {
        let ask = cx.alone();
        cx.ask(ask, Request::Lend { features: cx.agreed().0, queues: queues.into() });
        ask
    }
    fn want(&mut self, cx: &mut Cx<'_>) {
        if self.out.is_some() && self.back.is_none() {
            self.back = Some(self.ask(cx, Vec::new()));
        }
    }
    /// The guest rang.
    pub fn rung(&mut self, queue: u16, cx: &mut Cx<'_>) {
        if self.queues.contains(&queue) {
            if self.back.is_none() {
                cx.tell(Tell::Rang(queue));
            }
        } else if self.out.is_some() {
            // It gave this one later: they go together.
            self.want(cx);
        } else {
            self.lend(cx);
        }
    }
    pub fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        if !wait {
            // Whoever begins the machine again has made sure that nobody writes any more.
            self.out.iter().chain(&self.back).for_each(|a| cx.forget(*a));
            *self = Out::default();
            return;
        }
        for q in &mut self.queues {
            if *q != NONE && queue.is_none_or(|n| n == *q) {
                cx.leaves(*q);
                self.waits.push(std::mem::replace(q, NONE));
            }
        }
        if !self.waits.is_empty() {
            self.want(cx);
        }
    }
    /// The guest does not let the device use its memory for now. The queues are still its own.
    pub fn halt(&mut self, cx: &mut Cx<'_>) {
        self.want(cx);
    }
    /// Whether it was of here.
    pub fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<bool, Fault> {
        const GONE: Fault = Fault::Device("whoever served its queues is gone, and nobody knows how far it got");
        if self.out == Some(ask) {
            self.out = None;
            let lent = std::mem::take(&mut self.queues);
            let good = match answer {
                Answer::Places(places) if places.len() == lent.len() => lent.iter().zip(places).all(|(q, next)| *q == NONE || cx.comes_back(*q, *next)),
                _ => lent.iter().all(|q| *q == NONE),
            };
            if !good {
                return Err(GONE);
            }
            self.lend(cx);
        } else if self.back == Some(ask) {
            self.back = None;
            // They come before this. If they do not, whoever has them does not do as it should.
            if let Some(out) = self.out.take() {
                cx.forget(out);
            }
            let away = std::mem::take(&mut self.queues).iter().any(|q| *q != NONE);
            if *answer != Answer::Done {
                self.lost = true;
                return Err(GONE);
            }
            for q in std::mem::take(&mut self.waits) {
                cx.left(q);
            }
            if away {
                return Err(GONE);
            }
            self.lend(cx);
        } else {
            return Ok(false);
        }
        Ok(true)
    }
    /// In another engine nobody has them yet. If they were on their way back, nobody knows how far they got.
    pub fn resume(&mut self, cx: &mut Cx<'_>) {
        match (self.out, self.back) {
            (Some(out), None) => {
                let all = cx.lends();
                let all: Vec<Shared> = self.queues.iter().filter_map(|q| all.iter().find(|s| s.number == *q).copied()).collect();
                if all.len() == self.queues.len() {
                    cx.ask(out, Request::Lend { features: cx.agreed().0, queues: all.into() });
                } else {
                    cx.unsure(out);
                }
            }
            (out, Some(back)) => {
                out.iter().for_each(|out| cx.unsure(*out));
                cx.ask(back, Request::Lend { features: cx.agreed().0, queues: Vec::new().into() });
            }
            (None, None) => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Setup {
    pub queues: u16,
    pub places: u16,
    /// Of a folder.
    pub tag: String,
    /// What the other process offers, and its configuration if the device has it from there.
    pub offers: u64,
    pub config: Vec<u8>,
    /// Of a disk: what the guest is not to have, although the other one does.
    pub without: u64,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { queues: 1, places: 128, tag: String::new(), offers: 0, config: Vec::new(), without: 0 }
    }
}

state! {
    pub struct LentState: "vhost-user", version 1 {
        out: Out,
        /// The guest wrote in its configuration, and the other process has not answered yet.
        writes: Vec<Ask>,
        config: Vec<u8>,
    }
}

/// One of these devices.
pub struct Lent<const KIND: u8> {
    setup: Setup,
    s: LentState,
}

/// Those that a disk may offer of its kind: the most in one piece and the most pieces, its shape, whether it is only for reading, its blocks, flushing, how they are best used, its cache, several queues, room given back, zeros.
const OF_BLK: u64 = 1 << 1 | 1 << 2 | 1 << 4 | 1 << 5 | 1 << 6 | 1 << 9 | 1 << 10 | CACHE | 1 << 12 | GIVE_BACK | ZEROS;
const CACHE: u64 = 1 << 11;
const GIVE_BACK: u64 = 1 << 13;
const ZEROS: u64 = 1 << 14;
/// Where a disk says how its cache is, and how many queues it has.
const BLK_CACHE: usize = 32;
const BLK_QUEUES: usize = 34;
/// The queues of a folder that are not for requests.
const FS_FIRST: u16 = 1;
const TAG: usize = 36;
/// The features that are of no kind.
const COMMON: u64 = 0xff << 24 | 0x3ff << 32;
/// Of those, what any of these devices can do.
const SHARED: u64 = features::NOTIFY_ON_EMPTY | features::ANY_LAYOUT | features::INDIRECT | features::EVENT | features::VERSION_1 | features::PACKED;

const OF_THE_PROGRAM: [Opt; 2] = [
    Opt { name: "backend-features", kind: "number", about: "what the other process offers: the program fills it" },
    Opt { name: "backend-config", kind: "text", about: "its configuration, in hexadecimal: the program fills it" },
];

impl<const KIND: u8> Virtio for Lent<KIND> {
    const NAME: &'static str = match KIND {
        BLK => "vhost-user-blk",
        FS => "vhost-user-fs-device",
        _ => "vhost-user-gpio-device",
    };
    const ID: u32 = match KIND {
        BLK => 2,
        FS => 26,
        _ => 41,
    };
    const PCI: Look = match KIND {
        BLK => Look { names: ["vhost-user-blk-pci", "vhost-user-blk-pci-transitional", "vhost-user-blk-pci-non-transitional"], old: Some(0x1001), class: 0x01_00_00 },
        FS => Look { names: ["vhost-user-fs-pci", "", ""], old: None, class: 0x01_80_00 },
        _ => Look { names: ["vhost-user-gpio-pci", "", ""], old: None, class: 0x07_80_00 },
    };
    type Setup = Setup;
    type State = LentState;

    const LINES: u16 = 3;
    const OPTIONS: &'static [Opt] = match KIND {
        BLK => &[
            Opt { name: "num-queues", kind: "number", about: "how many queues" },
            Opt { name: "queue-size", kind: "number", about: "the places of each one: a power of 2 up to 1024" },
            Opt { name: "config-wce", kind: "yes", about: "the guest can change the cache of the disk" },
            Opt { name: "discard", kind: "yes", about: "the guest can give room back" },
            Opt { name: "write-zeroes", kind: "yes", about: "the guest can ask for zeros" },
            OF_THE_PROGRAM[0],
            OF_THE_PROGRAM[1],
        ],
        FS => &[
            Opt { name: "tag", kind: "text", about: "the name by which the guest mounts it, up to 36 bytes" },
            Opt { name: "num-request-queues", kind: "number", about: "how many queues for requests" },
            Opt { name: "queue-size", kind: "number", about: "the places of each one: a power of 2 up to 1024" },
            OF_THE_PROGRAM[0],
        ],
        _ => &OF_THE_PROGRAM,
    };
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let mut s = Setup { offers: o.number("backend-features")?.unwrap_or(0), ..Setup::default() };
        if let Some(t) = o.text("backend-config") {
            let byte = |n: usize| t.get(n..n + 2).and_then(|t| u8::from_str_radix(t, 16).ok());
            s.config = (0..t.len()).step_by(2).map(byte).collect::<Option<Vec<u8>>>().filter(|c| c.len() <= 256 && t.bytes().all(|b| b.is_ascii_hexdigit())).ok_or_else(|| Refused::new("backend-config: that is not a configuration"))?;
        }
        let places = o.number("queue-size")?.unwrap_or(s.places.into());
        let no = |text: &'static str| Err(Refused::new(text));
        match KIND {
            BLK => {
                s.queues = o.fitting("num-queues")?.unwrap_or(s.queues);
                if s.queues == 0 || s.queues > MOST_PLACES {
                    return no("invalid number of IO queues");
                }
                if places == 0 {
                    return no("queue size must be non-zero");
                }
                if places > u64::from(MOST_PLACES) {
                    return no("queue size must not exceed 1024");
                }
                if !places.is_power_of_two() {
                    return no("queue size must be a power of 2");
                }
                for (name, bit) in [("config-wce", CACHE), ("discard", GIVE_BACK), ("write-zeroes", ZEROS)] {
                    if !o.yes(name)?.unwrap_or(true) {
                        s.without |= bit;
                    }
                }
            }
            FS => {
                match o.text("tag") {
                    None => return no("missing tag property"),
                    Some("") => return no("tag property cannot be empty"),
                    Some(t) if t.len() > TAG => return no("tag property must be 36 bytes or less"),
                    Some(t) => s.tag = t.into(),
                }
                let requests: u16 = o.fitting("num-request-queues")?.unwrap_or(1);
                if requests == 0 {
                    return no("num-request-queues property must be larger than 0");
                }
                if requests > MOST_PLACES - FS_FIRST {
                    return no("num-request-queues property must be 1023 or smaller");
                }
                if !places.is_power_of_two() {
                    return no("queue-size property must be a power of 2");
                }
                if places > u64::from(MOST_PLACES) {
                    return no("queue-size property must be 1024 or smaller");
                }
                s.queues = requests + FS_FIRST;
            }
            _ => (s.queues, s.places) = (2, 64),
        }
        if KIND != GPIO {
            s.places = places as u16;
        }
        Ok(s)
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        let config = if KIND == FS {
            let mut c = setup.tag.as_bytes().to_vec();
            c.resize(TAG, 0);
            c.extend(u32::from(setup.queues - FS_FIRST).to_le_bytes());
            c
        } else {
            setup.config.clone()
        };
        Ok(Lent { s: LentState { out: Out::default(), writes: Vec::new(), config }, setup })
    }
    fn queues(&self) -> Vec<u16> {
        vec![self.setup.places; self.setup.queues.into()]
    }
    fn offers(&self, _modern: bool) -> u64 {
        let own = if KIND == BLK { OF_BLK & !self.setup.without } else { !COMMON };
        self.setup.offers & own
    }
    fn allows(&self) -> u64 {
        // One queue by itself is not taken back from the other process without the rest, so it is not offered; the marks and the protocol are not of the guest.
        !COMMON | self.setup.offers & SHARED
    }
    fn state(&mut self) -> &mut LentState {
        &mut self.s
    }
    fn check(&self, s: &LentState, next: u64) -> Result<(), Refused> {
        s.out.check(self.setup.queues.into(), next)?;
        let ask = |a: &Ask| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next;
        if s.config.len() == self.s.config.len() && s.writes.len() <= WRITES && s.writes.iter().all(ask) {
            Ok(())
        } else {
            Err(Refused::new("the configuration is of another device"))
        }
    }

    fn config(&self, _: Agreed) -> Config {
        let config = Config::new(self.s.config.len()).with(0, &self.s.config);
        // How many there are is said by who presents them.
        if KIND == BLK { config.with(BLK_QUEUES, &self.setup.queues.to_le_bytes()) } else { config }
    }
    fn write_config(&mut self, at: usize, bytes: &[u8], cx: &mut Cx<'_>) {
        // Only the cache of a disk, if that was agreed.
        let Some(value) = BLK_CACHE.checked_sub(at).and_then(|n| bytes.get(n)).copied().filter(|_| KIND == BLK && cx.agreed().has(CACHE)) else { return };
        let new = u8::from(value & 1 == 1);
        if let Some(now) = self.s.config.get_mut(BLK_CACHE)
            && *now != new
            && self.s.writes.len() < WRITES
        {
            *now = new;
            let ask = cx.alone();
            self.s.writes.push(ask);
            cx.ask(ask, Request::Write { at: BLK_CACHE as u64, bytes: [new].into() });
        }
    }

    fn started(&mut self, cx: &mut Cx<'_>) -> Result<(), Fault> {
        self.s.out.lend(cx);
        Ok(())
    }
    fn halted(&mut self, cx: &mut Cx<'_>) {
        self.s.out.halt(cx);
    }
    fn rung(&mut self, queue: u16, _: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        self.s.out.rung(queue, cx);
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if let Some(n) = self.s.writes.iter().position(|a| *a == ask) {
            self.s.writes.remove(n);
            return Ok(());
        }
        self.s.out.answered(ask, answer, cx).map(|_| ())
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        match line {
            GIVES => {
                if let Ok(queue) = at.try_into() {
                    cx.told(queue);
                }
            }
            CHANGES if KIND != FS => {
                let from = usize::try_from(at).unwrap_or(usize::MAX);
                for (to, b) in self.s.config.iter_mut().skip(from).zip(data.to_le_bytes()) {
                    *to = b;
                }
            }
            CHANGED if KIND != FS => cx.config_changed(),
            _ => {}
        }
        Ok(())
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.out.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        if whole {
            self.s.writes.drain(..).for_each(|a| cx.forget(a));
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.s.out.resume(cx);
        for ask in &self.s.writes {
            // Twice does no harm: it is how it is now.
            let now = self.s.config.get(BLK_CACHE).copied().unwrap_or(0);
            cx.ask(*ask, Request::Write { at: BLK_CACHE as u64, bytes: [now].into() });
        }
    }
}
/// How many changes of its cache a guest may have waiting. What goes over that is not taken, and it reads the one of before.
const WRITES: usize = 16;

#[cfg(test)]
mod tests;
