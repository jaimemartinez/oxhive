// Spec: docs/engine-specs/virtio-small.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Traditional Memory Balloon Device"
//! A balloon: the guest leaves memory to the node when it is asked to, and takes it back. It also says how much it uses.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::front;
use crate::queue::{Chain, Fault, MOST_PIECES, Tag, bytes_of};
use crate::{Look, Mmio, Work, ccw, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Ns, Opt, Options, Pieces, Refused, Request, Tell, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Balloon>>();
pub static PCI: [Kind; 3] = pci::kinds::<Balloon>();
pub static CCW: Kind = ccw::kind::<Balloon>();

mod feature {
    pub const FIGURES: u64 = 1 << 1;
    pub const ON_NEED: u64 = 1 << 2;
    pub const POISON: u64 = 1 << 4;
    pub const REPORTS: u64 = 1 << 5;
}
const LEAVES: u16 = 0;
const FIGURES: u16 = 2;
const REPORTS: u16 = 3;

/// The guest counts its memory in these, whatever pages it has.
const PAGE: u64 = 4096;
/// The most that is read of one buffer: a guest sends 256 pages in each one.
const MOST_PAGES: usize = 1 << 14;
/// Of its figures, that are ten numbers.
const MOST_FIGURES: usize = 64;

state! {
    pub struct BalloonState: "virtio-balloon-device", version 1 {
        work: Work<Pieces>,
        /// How many pages it is asked to leave, and how many it says that it has left.
        wanted: u32,
        left: u32,
        /// What it fills the memory with that it does not use.
        poison: u32,
        /// The buffer with its figures, that goes back to it when new ones are wanted.
        figures: Option<(u16, u16)>,
        /// They are wanted so many seconds after the last ones; with 0, only when somebody asks.
        every: u32,
        next: Option<Ns>,
        /// Somebody asked for them when there was no buffer.
        asked: bool,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// The guest takes memory back by itself before it runs out of it.
    pub on_need: bool,
    pub poison: bool,
    /// The guest says which memory it does not use at the moment.
    pub reports: bool,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { on_need: false, poison: true, reports: false }
    }
}

pub struct Balloon {
    setup: Setup,
    s: BalloonState,
}

fn fresh() -> BalloonState {
    BalloonState { work: Work::default(), wanted: 0, left: 0, poison: 0, figures: None, every: 0, next: None, asked: false }
}
fn request(pages: &Pieces) -> Request {
    Request::Leave { pages: pages.clone() }
}

impl Balloon {
    /// The pages of that buffer, those that follow one another together. What is not memory that can be written is left out.
    fn pages(chain: &mut Chain, cx: &mut Cx<'_>) -> Result<Vec<(u64, u32)>, Fault> {
        let n = (bytes_of(&chain.out) / 4).min(MOST_PAGES as u64) as usize;
        let mut b = vec![0; 4 * n];
        let m = cx.memory()?;
        front(m, &mut chain.out, &mut b)?;
        let mut all: Vec<(u64, u32)> = Vec::new();
        for page in b.as_chunks::<4>().0 {
            let at = u64::from(u32::from_le_bytes(*page)) * PAGE;
            if !m.inside(at, PAGE, true) {
                continue;
            }
            match all.last_mut() {
                // No more than `MOST_PAGES` of them, so that its length fits.
                Some((from, len)) if *from + u64::from(*len) == at => *len += PAGE as u32,
                // Drivers go also from the last one to the first.
                Some((from, len)) if *from == at + PAGE => (*from, *len) = (at, *len + PAGE as u32),
                _ => all.push((at, PAGE as u32)),
            }
        }
        Ok(all)
    }
    /// Gives the buffer back, for the guest to put new figures in it.
    fn ask_figures(&mut self, cx: &mut Cx<'_>) {
        self.s.next = None;
        cx.wake(0, None);
        self.s.asked = self.s.figures.is_none();
        if let Some((head, count)) = self.s.figures.take() {
            cx.give(Tag { queue: FIGURES, head, count }, 0);
        }
    }
    fn say_left(&self, cx: &mut Cx<'_>) {
        cx.tell(Tell::Left(u64::from(self.s.left) * PAGE));
    }
}

impl Virtio for Balloon {
    const NAME: &'static str = "virtio-balloon-device";
    const ID: u32 = 5;
    const PCI: Look = Look { names: ["virtio-balloon-pci", "virtio-balloon-pci-transitional", "virtio-balloon-pci-non-transitional"], old: Some(0x1002), class: 0x00_ff_00 };
    /// The first one: `data` is how many bytes the guest should leave. The second: every how many seconds its figures are wanted, and now; with 0, only now.
    const LINES: u16 = 2;
    type Setup = Setup;
    type State = BalloonState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "deflate-on-oom", kind: "yes", about: "the guest takes memory back before it runs out of it" },
        Opt { name: "page-poison", kind: "yes", about: "the guest says with what it fills free memory" },
        Opt { name: "free-page-reporting", kind: "yes", about: "the guest says which memory it does not use at the moment, and the node has it" },
        Opt { name: "guest-stats-polling-interval", kind: "number", about: "only 0: it is set while the machine runs" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        if o.number("guest-stats-polling-interval")?.unwrap_or(0) != 0 {
            return Err(Refused::new("guest-stats-polling-interval: it is set while the machine runs"));
        }
        Ok(Setup {
            on_need: o.yes("deflate-on-oom")?.unwrap_or(own.on_need),
            poison: o.yes("page-poison")?.unwrap_or(own.poison),
            reports: o.yes("free-page-reporting")?.unwrap_or(own.reports),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Balloon { s: fresh(), setup })
    }
    fn queues(&self) -> Vec<u16> {
        let mut all = vec![128; 3];
        if self.setup.reports {
            all.push(32);
        }
        all
    }
    fn offers(&self, _modern: bool) -> u64 {
        let s = &self.setup;
        let all = [(true, feature::FIGURES), (s.on_need, feature::ON_NEED), (s.poison, feature::POISON), (s.reports, feature::REPORTS)];
        all.iter().filter(|(on, _)| *on).fold(0, |all, (_, bit)| all | bit)
    }
    fn state(&mut self) -> &mut BalloonState {
        &mut self.s
    }
    fn check(&self, s: &BalloonState, next: u64) -> Result<(), Refused> {
        let good = s.work.good(self.queues().len(), next, |p| p.len() <= MOST_PAGES.max(MOST_PIECES));
        if good { Ok(()) } else { Err(Refused::new("what the guest leaves cannot be")) }
    }

    fn config(&self, _agreed: Agreed) -> Config {
        Config::new(if self.setup.poison { 16 } else { 8 }).with(0, &self.s.wanted.to_le_bytes()).with(4, &self.s.left.to_le_bytes()).with(12, &self.s.poison.to_le_bytes())
    }
    fn write_config(&mut self, at: usize, written: &[u8], cx: &mut Cx<'_>) {
        let mut b = [0; 16];
        b[4..8].copy_from_slice(&self.s.left.to_le_bytes());
        b[12..].copy_from_slice(&self.s.poison.to_le_bytes());
        for (to, from) in b.iter_mut().skip(at).zip(written) {
            *to = *from;
        }
        let left = u32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        if self.setup.poison {
            self.s.poison = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
        }
        if std::mem::replace(&mut self.s.left, left) != left {
            self.say_left(cx);
        }
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        while cx.take(queue, chain)? {
            let pages = match queue {
                LEAVES => Balloon::pages(chain, cx)?,
                // What it reports is itself what is free. With something other than zeros in it, it would not find it there again.
                REPORTS if self.s.poison == 0 || !cx.agreed().has(feature::POISON) => std::mem::take(&mut chain.into),
                FIGURES => {
                    if let Some((head, count)) = self.s.figures.replace((chain.tag.head, chain.tag.count)) {
                        cx.give(Tag { queue, head, count }, 0);
                    }
                    let n = (bytes_of(&chain.out) / 10).min(MOST_FIGURES as u64) as usize;
                    let mut b = vec![0; 10 * n];
                    front(cx.memory()?, &mut chain.out, &mut b)?;
                    let one = |[a, b, rest @ ..]: &[u8; 10]| (u16::from_le_bytes([*a, *b]), u64::from_le_bytes(*rest));
                    let figures: Vec<(u16, u64)> = b.as_chunks::<10>().0.iter().map(one).collect();
                    if !figures.is_empty() {
                        cx.tell(Tell::Figures(figures.into()));
                    }
                    if self.s.asked {
                        self.ask_figures(cx);
                    } else if self.s.every > 0 {
                        let next = cx.now().after(u64::from(self.s.every) * 1_000_000_000);
                        self.s.next = Some(next);
                        cx.wake(0, Some(next));
                    }
                    continue;
                }
                // What it takes back (1) is its own already.
                _ => Vec::new(),
            };
            if pages.is_empty() {
                cx.give(chain.tag, 0);
            } else {
                self.s.work.next(chain.tag, pages.into(), cx, request);
            }
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, _answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        // If the node could not have them, the guest has nothing to do about it.
        let Some((tag, _)) = self.s.work.end(ask, cx) else { return Ok(()) };
        cx.give(tag, 0);
        Ok(())
    }
    fn due(&mut self, _: u16, cx: &mut Cx<'_>) -> Result<(), Fault> {
        self.ask_figures(cx);
        Ok(())
    }
    fn message(&mut self, line: u16, _at: u64, data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if line == 0 {
            let wanted = u32::try_from(data / PAGE).unwrap_or(u32::MAX);
            if std::mem::replace(&mut self.s.wanted, wanted) != wanted {
                cx.config_changed();
            }
            return Ok(());
        }
        self.s.every = u32::try_from(data).unwrap_or(u32::MAX);
        self.ask_figures(cx);
        Ok(())
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
        if queue.is_none_or(|q| q == FIGURES) {
            (self.s.figures, self.s.next) = (None, None);
            cx.wake(0, None);
        }
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        if whole {
            self.s = fresh();
        }
        (self.s.poison, self.s.asked) = (0, false);
        // A guest that begins again has all its memory.
        if std::mem::take(&mut self.s.left) != 0 || whole {
            self.say_left(cx);
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        // The guest does not use them until it has its buffer back, so twice does no harm.
        self.s.work.resume(cx, request);
        cx.wake(0, self.s.next);
        self.say_left(cx);
    }
}

