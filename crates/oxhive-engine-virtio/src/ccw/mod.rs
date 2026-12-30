// Spec: docs/engine-specs/s390x-virtio-ccw.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Virtio Over Channel I/O"
//! A device of VirtIO behind a channel, for s390x: the agreement and the queues are orders of its programs, and it is told of by bits in the memory of the guest.
use crate::agree::{Common, Core, CoreState, Virtio, Whole, options};
use oxhive_engine_base::{Answer, Ask, Beyond, Kind, Lines, Memory, Ns, Opt, Options, Refused, Request, Reset, Tell, state};
use oxhive_engine_ccw::subchannel::{Identity, UNKNOWN};
use oxhive_engine_ccw::{Bad, Ccw, Cx, Data, Unit};

#[cfg(test)]
mod tests;

/// The device by channel of a kind.
pub const fn kind<D: Virtio>() -> Kind {
    Kind::of::<Ccw<VirtioCcw<D>>>()
}

/// The orders of the standard.
mod order {
    pub const WRITE_FEATURES: u8 = 0x11;
    pub const READ_FEATURES: u8 = 0x12;
    pub const SET_QUEUE: u8 = 0x13;
    pub const WRITE_CONFIG: u8 = 0x21;
    pub const READ_CONFIG: u8 = 0x22;
    pub const WRITE_STATUS: u8 = 0x31;
    pub const QUEUE_SIZE: u8 = 0x32;
    pub const RESET: u8 = 0x33;
    pub const INDICATORS: u8 = 0x43;
    pub const CONFIG_INDICATORS: u8 = 0x53;
    pub const READ_STATUS: u8 = 0x72;
    pub const ADAPTER: u8 = 0x73;
    pub const REVISION: u8 = 0x83;
}
/// What control unit it is.
const CONTROL: u16 = 0x3832;
/// The newest revision of the way: 1 is the interface of 1.0, and 2 lets the status be read.
const REVISION: u8 = 2;
/// The bits of the indicators that are of the subchannel itself.
const CLASSIC: u16 = 64;

state! {
    /// What is only of this way.
    pub struct CcwWay: "virtio-ccw", version 1 {
        /// The one that the guest chose with its first order.
        revision: Option<u8>,
        /// Where the bits of the queues are, all 64 together, and that of the configuration. 0 if they are nowhere.
        classic: u64,
        config: u64,
        /// Those of an adapter: the byte that says that there is something, where the bits begin, the first one of them, and the class of its interrupt.
        summary: u64,
        bits: u64,
        first: u64,
        class: u8,
    }
}
fn fresh() -> CcwWay {
    CcwWay { revision: None, classic: 0, config: 0, summary: 0, bits: 0, first: 0, class: 0 }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup<S> {
    pub most_revision: u8,
    pub common: Common,
    pub device: S,
}

pub struct VirtioCcw<D: Virtio> {
    core: Core<D>,
    s: CcwWay,
    most_revision: u8,
    /// Of whom the guest has to be told at the end of the call: the queues, and the configuration. It is empty between calls.
    tells: Tells,
    /// Only for `state`: a copy of all of it.
    whole: Whole<CcwWay, D::State>,
}
#[derive(Default)]
struct Tells {
    queues: Vec<u16>,
    config: bool,
}

struct Way<'t, 'a, 'b, 'c> {
    cx: &'a mut Cx<'b, 'c>,
    tells: &'t mut Tells,
}
impl crate::agree::Way for Way<'_, '_, '_, '_> {
    fn memory(&mut self) -> Result<&Memory, Beyond> {
        Ok(self.cx.memory())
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
    /// Its bits are in the memory, and the guest may look at them at once: they are written when all the rest is.
    fn raise(&mut self, _s: &CoreState, queue: Option<u16>) {
        match queue {
            Some(n) => self.tells.queues.push(n),
            None => self.tells.config = true,
        }
    }
    fn lower(&mut self, _s: &CoreState) {}
}

/// Sets bits of a byte that the guest and other devices change too, and says how it was.
fn set(memory: &Memory, at: u64, bits: u8) -> Result<u8, Beyond> {
    // Not whole yet against the others: `Memory::or_u8` takes its place as soon as it is in the base.
    let was = memory.load_u8(at)?;
    memory.store_u8(at, was | bits)?;
    Ok(was)
}

const OWN: &[Opt] = &[Opt { name: "max_revision", kind: "number", about: "the newest revision that the guest can choose: 0 to 2" }];

impl<D: Virtio> VirtioCcw<D> {
    const ALL: &'static [Opt] = &options(OWN, D::OPTIONS);
    /// That of the bus of PCI, which has as many letters: `virtio-blk-ccw`.
    const NAME_BYTES: [u8; 64] = {
        let from = D::PCI.names[0].as_bytes();
        assert!(from.len() <= 64 && from.len() > 4, "a name of another length");
        let mut to = [0; 64];
        let mut n = 0;
        while n < from.len() {
            to[n] = from[n];
            n += 1;
        }
        assert!(to[n - 4] == b'-' && to[n - 3] == b'p' && to[n - 2] == b'c' && to[n - 1] == b'i', "it does not end in -pci");
        (to[n - 3], to[n - 2], to[n - 1]) = (b'c', b'c', b'w');
        to
    };

    /// Does something with the core, and then tells the guest what there is to tell.
    fn with<R>(&mut self, cx: &mut Cx<'_, '_>, call: impl FnOnce(&mut Core<D>, &mut Way<'_, '_, '_, '_>) -> R) -> R {
        let mut way = Way { cx, tells: &mut self.tells };
        let done = call(&mut self.core, &mut way);
        self.core.finish(&mut way);
        // Here the bits are in the memory, and nothing waits in a register.
        self.core.seen(u8::MAX, &mut way);
        self.told(cx);
        done
    }

    fn told(&mut self, cx: &mut Cx<'_, '_>) {
        let mut asks = false;
        // An address that is not memory is the guest's own fault: it is not told.
        if std::mem::take(&mut self.tells.config) && self.s.config != 0 {
            asks |= set(cx.memory(), self.s.config.saturating_add(7), 1).is_ok();
        }
        let mut adapter = false;
        for n in self.tells.queues.drain(..) {
            if self.s.bits != 0 {
                let Some(bit) = self.s.first.checked_add(n.into()) else { continue };
                let Some(at) = self.s.bits.checked_add(bit / 8) else { continue };
                adapter |= set(cx.memory(), at, 0x80 >> (bit % 8)).is_ok();
            } else if self.s.classic != 0 && n < CLASSIC {
                asks |= set(cx.memory(), self.s.classic.saturating_add(7 - u64::from(n / 8)), 1 << (n % 8)).is_ok();
            }
        }
        if asks {
            cx.attention(0);
        }
        // While its byte is set the guest has still to look, and will see these too.
        if adapter && set(cx.memory(), self.s.summary, 1) == Ok(0) {
            cx.adapter(self.s.class);
        }
    }

    fn modern(&self) -> bool {
        self.s.revision.is_some_and(|r| r > 0)
    }
    /// The device begins again, in the same revision.
    fn begins(&mut self, cx: &mut Cx<'_, '_>) {
        let modern = self.modern();
        self.with(cx, |core, way| core.write_status(0, modern, way));
        self.s = CcwWay { revision: self.s.revision, ..fresh() };
    }

    fn queue(&mut self, data: &mut Data, cx: &mut Cx<'_, '_>) -> Result<(), Bad> {
        let modern = self.modern();
        let (n, size, places) = if modern {
            data.needs(32)?;
            let b = data.array::<32>(cx.memory())?;
            (two(&b, 12), two(&b, 14), [eight(&b, 0), eight(&b, 16), eight(&b, 24)])
        } else {
            data.needs(16)?;
            let b = data.array::<16>(cx.memory())?;
            let (at, align) = (eight(&b, 0), u32::from_be_bytes([b[8], b[9], b[10], b[11]]));
            if at != 0 && align != 4096 {
                return Err(UNKNOWN);
            }
            (two(&b, 12), two(&b, 14), [at, 0, 0])
        };
        let most = self.core.most(n);
        let right = if modern { size <= most } else { size >= most && places[0].is_multiple_of(4096) };
        // One that it does not have has a size of 0 at the most.
        if most == 0 || places[0] != 0 && (!right || size == 0) {
            return Err(UNKNOWN);
        }
        self.with(cx, |core, way| {
            core.close(n, way);
            if places[0] == 0 {
                return;
            }
            if !modern {
                return core.old_queue(n, places[0], 4096, way);
            }
            core.size(n, size.into());
            for (which, at) in (0..).zip(places) {
                core.half(n, which, false, at as u32);
                core.half(n, which, true, (at >> 32) as u32);
            }
            core.open(n, way);
        });
        Ok(())
    }

    fn revision(&mut self, data: &mut Data, cx: &mut Cx<'_, '_>) -> Result<(), Bad> {
        let len = data.len();
        if len < 4 {
            return Err(Bad::Program);
        }
        let b = data.array::<4>(cx.memory())?;
        let (revision, more) = (two(&b, 0), two(&b, 2));
        // What else there is of a revision is after it, and those that there are have nothing.
        data.needs(4 + u32::from(more))?;
        let good = more == 0 && self.s.revision.is_none() && revision <= self.most_revision.into() && (revision > 0 || D::PCI.old.is_some());
        if !good {
            return Err(UNKNOWN);
        }
        self.s.revision = Some(revision as u8);
        Ok(())
    }
}

fn two(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}
fn eight(b: &[u8], at: usize) -> u64 {
    b[at..at + 8].iter().fold(0, |n, b| n << 8 | u64::from(*b))
}

impl<D: Virtio> Unit for VirtioCcw<D> {
    const NAME: &'static str = match std::str::from_utf8(Self::NAME_BYTES.split_at(D::PCI.names[0].len()).0) {
        Ok(name) => name,
        Err(_) => panic!("a name that is not text"),
    };
    type Setup = Setup<D::Setup>;
    type State = Whole<CcwWay, D::State>;

    const OPTIONS: &'static [Opt] = Self::ALL.split_at(OWN.len() + Common::OPTIONS.len() + D::OPTIONS.len()).0;
    fn setup(options: &Options) -> Result<Self::Setup, Refused> {
        let most: u32 = options.fitting("max_revision")?.unwrap_or(REVISION.into());
        if most == 0 && D::PCI.old.is_none() {
            return Err(Refused::new("Invalid value of property max_rev (is 0 expected >= 1)"));
        }
        Ok(Setup { most_revision: most.min(REVISION.into()) as u8, common: Common::setup(options)?, device: D::setup(options)? })
    }
    fn new(setup: Self::Setup) -> Result<Self, Refused> {
        let mut core = Core::<D>::new(setup.common, setup.device)?;
        let s = fresh();
        let whole = Whole { way: s.clone(), core: core.s.clone(), device: core.d.state().clone() };
        Ok(VirtioCcw { core, s, most_revision: setup.most_revision, tells: Tells::default(), whole })
    }
    fn identity(&self) -> Identity {
        Identity { control: CONTROL, control_model: D::ID as u8, device: 0, device_model: 0 }
    }
    fn lines(&self) -> Vec<Lines> {
        let queues = self.core.queues();
        let mut lines = vec![Lines { name: "bell", first: 0, count: queues }];
        if D::LINES > 0 {
            lines.push(Lines { name: "device", first: queues, count: D::LINES });
        }
        lines
    }
    fn state(&mut self) -> &mut Self::State {
        self.whole = Whole { way: self.s.clone(), core: self.core.s.clone(), device: self.core.d.state().clone() };
        &mut self.whole
    }
    fn keep(&mut self, kept: &mut Self::State) {
        kept.way.clone_from(&self.s);
        oxhive_engine_base::Value::keep(&mut self.core.s, &mut kept.core);
        oxhive_engine_base::Value::keep(self.core.d.state(), &mut kept.device);
    }
    fn put(&mut self, state: Self::State) {
        self.s = state.way;
        self.core.s = state.core;
        self.core.forget();
        self.tells = Tells::default();
        *self.core.d.state() = state.device;
    }
    fn check(&self, s: &Self::State) -> Result<(), Refused> {
        let way = &s.way;
        if way.revision.is_some_and(|r| r > self.most_revision) || way.class > 7 || way.classic != 0 && way.bits != 0 {
            return Err(Refused::new("how it tells its guest cannot be so"));
        }
        self.core.check(&s.core, &s.device, way.revision.map(|r| r > 0))
    }
    fn resume(&mut self, cx: &mut Cx<'_, '_>) {
        self.with(cx, |core, way| core.resume(way));
    }
    fn reset(&mut self, why: Reset, cx: &mut Cx<'_, '_>) {
        self.s = fresh();
        self.with(cx, |core, way| core.reset(why, way));
    }
    fn off(&mut self, _cx: &mut Cx<'_, '_>) {
        self.s.revision = None;
    }

    fn order(&mut self, code: u8, data: &mut Data, cx: &mut Cx<'_, '_>) -> Result<(), Bad> {
        if code == order::REVISION {
            return self.revision(data, cx);
        }
        // A driver that does not say which one it wants is of before there were any.
        if self.s.revision.is_none() {
            if D::PCI.old.is_none() {
                return Err(UNKNOWN);
            }
            self.s.revision = Some(0);
        }
        let modern = self.modern();
        match code {
            order::SET_QUEUE => self.queue(data, cx)?,
            order::RESET => self.begins(cx),
            order::READ_FEATURES => {
                data.needs(5)?;
                let mut b = data.array::<5>(cx.memory())?;
                let offered = self.core.offered(b[4].into(), modern);
                b[..4].copy_from_slice(&offered.to_le_bytes());
                data.back();
                data.give(cx.memory(), &b)?;
            }
            order::WRITE_FEATURES => {
                data.needs(5)?;
                let b = data.array::<5>(cx.memory())?;
                let bits = u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
                // Of the third ones on there is none to take.
                if b[4] == 0 || b[4] == 1 && modern {
                    self.core.want(b[4] == 1, bits, modern);
                }
            }
            order::READ_CONFIG => {
                let config = self.core.config();
                let n = data.up_to(config.as_slice().len() as u32)?;
                data.give(cx.memory(), &config.as_slice()[..n as usize])?;
            }
            order::WRITE_CONFIG => {
                // It is written from the beginning on, as much as the guest gives.
                let mut b = vec![0; data.up_to(self.core.config().as_slice().len() as u32)? as usize];
                data.take(cx.memory(), &mut b)?;
                self.with(cx, |core, way| core.write_config(0, &b, way));
            }
            order::READ_STATUS if self.s.revision >= Some(2) => {
                data.needs(1)?;
                data.give(cx.memory(), &[self.core.status()])?;
            }
            order::WRITE_STATUS => {
                data.needs(1)?;
                let [value] = data.array(cx.memory())?;
                if value == 0 {
                    self.begins(cx);
                } else {
                    self.with(cx, |core, way| core.write_status(value, modern, way));
                    if value & !self.core.status() != 0 {
                        return Err(UNKNOWN);
                    }
                }
            }
            order::QUEUE_SIZE => {
                data.needs(4)?;
                let [a, b] = data.array(cx.memory())?;
                let most = self.core.most(u16::from_be_bytes([a, b]));
                if most == 0 {
                    return Err(UNKNOWN);
                }
                data.give(cx.memory(), &most.to_be_bytes())?;
            }
            order::INDICATORS => {
                data.needs(8)?;
                let at = u64::from_be_bytes(data.array(cx.memory())?);
                if self.s.bits != 0 || self.core.queues() > CLASSIC {
                    return Err(UNKNOWN);
                }
                self.s.classic = at;
            }
            order::CONFIG_INDICATORS => {
                data.needs(8)?;
                self.s.config = u64::from_be_bytes(data.array(cx.memory())?);
            }
            order::ADAPTER if modern => {
                data.needs(25)?;
                let b = data.array::<25>(cx.memory())?;
                if self.s.classic != 0 || b[24] > 7 {
                    return Err(UNKNOWN);
                }
                (self.s.summary, self.s.bits, self.s.first, self.s.class) = (eight(&b, 0), eight(&b, 8), eight(&b, 16), b[24]);
            }
            _ => return Err(UNKNOWN),
        }
        Ok(())
    }
    fn rung(&mut self, what: u64, cx: &mut Cx<'_, '_>) {
        if let Ok(n) = u16::try_from(what) {
            self.with(cx, |core, way| core.rung(n, way));
        }
    }
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_, '_>) {
        self.with(cx, |core, way| core.message(line, at, data, way));
    }
    fn due(&mut self, timer: u16, cx: &mut Cx<'_, '_>) {
        self.with(cx, |core, way| core.due(timer, way));
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_, '_>) {
        self.with(cx, |core, way| core.answered(ask, answer, way));
    }
}
