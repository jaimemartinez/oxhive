// Spec: docs/engine-specs/virtio-common.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Virtio Over MMIO" and its "Legacy interface"
//! A device of VirtIO in 512 bytes of memory with one line: what a machine without PCI has. With both interfaces, one or the other as it was made.
use crate::agree::{Common, Core, CoreState, Virtio, Way, Whole, options};
use crate::queue::QueueState;
use oxhive_engine_base::{Answer, Area, Ask, Beyond, Device, Lines, Memory, Ns, Opt, Options, Place, Refused, Request, Reset, Shape, Size, Tell, Value, state};

/// How long its area is.
pub const LEN: u64 = 0x200;
const CONFIG: u64 = 0x100;
const IRQ: u16 = 0;
/// `virt` in the lowest byte first, and `QEMU`, that drivers may look for.
const MAGIC: u32 = 0x7472_6976;
const VENDOR: u32 = 0x554d_4551;

mod reg {
    pub const MAGIC: u64 = 0x00;
    pub const VERSION: u64 = 0x04;
    pub const KIND: u64 = 0x08;
    pub const VENDOR: u64 = 0x0c;
    pub const OFFERS: u64 = 0x10;
    pub const OFFERS_WHICH: u64 = 0x14;
    pub const TAKES: u64 = 0x20;
    pub const TAKES_WHICH: u64 = 0x24;
    pub const PAGE: u64 = 0x28;
    pub const QUEUE: u64 = 0x30;
    pub const MOST: u64 = 0x34;
    pub const SIZE: u64 = 0x38;
    pub const ALIGN: u64 = 0x3c;
    pub const PLACE: u64 = 0x40;
    pub const READY: u64 = 0x44;
    pub const RING: u64 = 0x50;
    pub const INTERRUPT: u64 = 0x60;
    pub const SEEN: u64 = 0x64;
    pub const STATUS: u64 = 0x70;
    pub const TABLE: u64 = 0x80;
    pub const DRIVER: u64 = 0x90;
    pub const DEVICE: u64 = 0xa0;
    pub const SHARED_FIRST: u64 = 0xb0;
    pub const SHARED_LAST: u64 = 0xbc;
    pub const AGAIN: u64 = 0xc0;
    pub const GENERATION: u64 = 0xfc;
}

state! {
    /// What is only of this way.
    pub struct MmioState: "virtio-mmio", version 1 {
        offers_which: u32,
        takes_which: u32,
        queue: u32,
        /// Of the old interface: how long its pages are, and to what the second half of a queue is aligned.
        page: u32,
        align: u32,
        /// Where each queue is, in those pages, as the guest wrote it.
        places: Vec<u32>,
    }
}

fn fresh(queues: u16) -> MmioState {
    MmioState { offers_which: 0, takes_which: 0, queue: 0, page: 4096, align: 4096, places: vec![0; queues.into()] }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup<S> {
    /// The old interface (version 1), which is what QEMU gives if nothing else is said.
    pub legacy: bool,
    pub common: Common,
    pub device: S,
}

pub struct Mmio<D: Virtio> {
    pub(crate) core: Core<D>,
    s: MmioState,
    legacy: bool,
    /// Only for `state`: a copy of all of it.
    whole: Whole<MmioState, D::State>,
}

struct Line<'a, 'b>(&'a mut oxhive_engine_base::Cx<'b>);

impl Way for Line<'_, '_> {
    #[inline]
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        Ok(self.0.memory())
    }
    fn now(&mut self) -> Ns {
        self.0.now()
    }
    fn wake(&mut self, timer: u16, at: Option<Ns>) {
        self.0.wake(timer, at);
    }
    fn ask(&mut self, ask: Ask, what: Request) {
        self.0.ask(ask, what);
    }
    fn forget(&mut self, ask: Ask) {
        self.0.forget(ask);
    }
    fn tell(&mut self, what: Tell) {
        self.0.tell(what);
    }
    fn raise(&mut self, s: &CoreState, _queue: Option<u16>) {
        self.lower(s);
    }
    fn lower(&mut self, s: &CoreState) {
        self.0.set(IRQ, s.interrupt != 0);
    }
}

const OWN: &[Opt] = &[Opt { name: "force-legacy", kind: "yes", about: "the old interface, version 1" }];

impl<D: Virtio> Mmio<D> {
    const ALL: &'static [Opt] = &options(OWN, D::OPTIONS);

    fn queue(&self) -> u16 {
        // One that does not exist is no queue.
        u16::try_from(self.s.queue).unwrap_or(u16::MAX)
    }
    fn again(&mut self) {
        self.s = fresh(self.core.queues());
    }

    /// Where the old interface puts the three parts of a queue that begins there.
    fn place(&mut self, page: u32, way: &mut Line<'_, '_>) {
        let n = self.queue();
        let Some(place) = self.s.places.get_mut(usize::from(n)) else { return };
        *place = page;
        let (at, align) = (u64::from(page) * u64::from(self.s.page), u64::from(self.s.align));
        let size = self.core.queue(n).map_or(0, |q| q.size.into());
        self.core.close(n, way);
        self.core.size(n, size);
        self.core.arrange(n, |q| {
            q.table = at;
            q.driver = at + 16 * u64::from(q.size);
            q.device = (q.driver + 2 * (3 + u64::from(q.size))).next_multiple_of(align);
        });
        self.core.open(n, way);
    }

    fn register(&self, at: u64) -> u32 {
        let (s, core) = (&self.s, &self.core);
        let now = core.queue(self.queue());
        match at {
            reg::MAGIC => MAGIC,
            reg::VERSION => if self.legacy { 1 } else { 2 },
            reg::KIND => D::ID,
            reg::VENDOR => VENDOR,
            reg::OFFERS => match s.offers_which {
                0 => core.offers(!self.legacy) as u32,
                1 if !self.legacy => (core.offers(true) >> 32) as u32,
                _ => 0,
            },
            reg::MOST => core.most(self.queue()).into(),
            reg::PLACE if self.legacy => s.places.get(usize::from(self.queue())).copied().unwrap_or(0),
            reg::READY if !self.legacy => now.is_some_and(|q| q.ready).into(),
            reg::INTERRUPT => core.s.interrupt.into(),
            reg::STATUS => core.status().into(),
            // There is no memory to share.
            reg::SHARED_FIRST..=reg::SHARED_LAST if !self.legacy => u32::MAX,
            // It is 1 until what was in it has ended.
            reg::AGAIN if !self.legacy => now.is_some_and(|q| q.leaving > 0).into(),
            reg::GENERATION if !self.legacy => core.s.generation.into(),
            _ => 0,
        }
    }

    fn write_register(&mut self, at: u64, value: u32, way: &mut Line<'_, '_>) {
        let n = self.queue();
        let modern = !self.legacy;
        let half = |old: u64, high: bool| if high { old & 0xffff_ffff | u64::from(value) << 32 } else { old & !0xffff_ffff | u64::from(value) };
        match at {
            reg::OFFERS_WHICH => self.s.offers_which = value,
            reg::TAKES_WHICH => self.s.takes_which = value,
            reg::TAKES => match self.s.takes_which {
                0 => self.core.want(false, value, modern),
                1 if modern => self.core.want(true, value, true),
                _ => {}
            },
            reg::QUEUE => self.s.queue = value,
            reg::SIZE => self.core.size(n, value),
            reg::RING => {
                if let Ok(n) = u16::try_from(value) {
                    self.core.rung(n, way);
                }
            }
            reg::SEEN => self.core.seen(value as u8, way),
            reg::STATUS => {
                self.core.write_status(value as u8, modern, way);
                if value as u8 == 0 {
                    self.again();
                }
            }
            reg::PAGE if self.legacy && value.is_power_of_two() => self.s.page = value,
            reg::ALIGN if self.legacy && value.is_power_of_two() => self.s.align = value,
            reg::PLACE if self.legacy => {
                if value == 0 {
                    // The old way of saying that everything begins again.
                    self.core.write_status(0, false, way);
                    self.again();
                } else {
                    self.place(value, way);
                }
            }
            reg::READY if modern => match value {
                0 => self.core.close(n, way),
                1 => self.core.open(n, way),
                _ => {}
            },
            reg::AGAIN if modern && value == 1 => self.core.close(n, way),
            _ if modern && [reg::TABLE, reg::DRIVER, reg::DEVICE].contains(&(at & !4)) => {
                let high = at & 4 != 0;
                self.core.arrange(n, |q: &mut QueueState| {
                    let to = match at & !4 {
                        reg::TABLE => &mut q.table,
                        reg::DRIVER => &mut q.driver,
                        _ => &mut q.device,
                    };
                    *to = half(*to, high);
                });
            }
            _ => {}
        }
    }
}

impl<D: Virtio> Device for Mmio<D> {
    const NAME: &'static str = D::NAME;
    type Setup = Setup<D::Setup>;
    type State = Whole<MmioState, D::State>;

    const OPTIONS: &'static [Opt] = Self::ALL.split_at(OWN.len() + Common::OPTIONS.len() + D::OPTIONS.len()).0;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        Ok(Setup { legacy: options.yes("force-legacy")?.unwrap_or(true), common: Common::setup(options)?, device: D::setup(options)? })
    }

    fn new(setup: Self::Setup) -> Result<Self, Refused> {
        let mut core = Core::<D>::new(setup.common, setup.device)?;
        let s = fresh(core.queues());
        let whole = Whole { way: s.clone(), core: core.s.clone(), device: core.d.state().clone() };
        Ok(Mmio { core, s, legacy: setup.legacy, whole })
    }
    fn shape(&self) -> Shape {
        let queues = self.core.queues();
        let mut lines_in = vec![Lines { name: "bell", first: 0, count: queues }];
        if D::LINES > 0 {
            lines_in.push(Lines { name: "device", first: queues, count: D::LINES });
        }
        Shape { areas: vec![Area::new("virtio-mmio", LEN)], lines_in, lines_out: vec![Lines { name: "sysbus-irq", first: IRQ, count: 1 }] }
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
        *self.core.d.state() = state.device;
    }

    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        if s.way.places.len() != usize::from(self.core.queues()) || !s.way.page.is_power_of_two() || !s.way.align.is_power_of_two() {
            return Err(Refused::new("where its queues are cannot be"));
        }
        self.core.check(&s.core, &s.device, Some(!self.legacy))
    }
    fn resume(&mut self, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.core.resume(&mut Line(cx));
    }
    fn reset(&mut self, why: Reset, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.core.reset(why, &mut Line(cx));
        self.again();
    }

    fn read(&mut self, place: Place, size: Size, _cx: &mut oxhive_engine_base::Cx<'_>) -> u64 {
        match place.at.checked_sub(CONFIG) {
            // Its registers are only whole.
            None => if size == Size::Four { self.register(place.at).into() } else { 0 },
            Some(at) => {
                let config = self.core.config();
                let mut b = [0xff; 8];
                let from = config.as_slice().get(at as usize..).unwrap_or_default();
                for (to, b) in b.iter_mut().zip(from) {
                    *to = *b;
                }
                u64::from_le_bytes(b) & size.mask()
            }
        }
    }
    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        let way = &mut Line(cx);
        match place.at.checked_sub(CONFIG) {
            None if size == Size::Four => self.write_register(place.at, value as u32, way),
            None => {}
            Some(at) => self.core.write_config(at as usize, &value.to_le_bytes()[..size.bytes()], way),
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.core.message(line, at, data, &mut Line(cx));
    }
    fn due(&mut self, timer: u16, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.core.due(timer, &mut Line(cx));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut oxhive_engine_base::Cx<'_>) {
        self.core.answered(ask, answer, &mut Line(cx));
    }
}
