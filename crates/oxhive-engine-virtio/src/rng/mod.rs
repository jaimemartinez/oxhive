// Spec: docs/engine-specs/virtio-small.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Entropy Device"
//! Random numbers, from whoever is outside straight to the memory of the guest.
use crate::agree::{Cx, Virtio};
use crate::queue::{Chain, Fault, MOST_PIECES, bytes_of};
use crate::{Look, Mmio, Work, ccw, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Ns, Opt, Options, Pieces, Refused, Request, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Rng>>();
pub static PCI: [Kind; 3] = pci::kinds::<Rng>();
pub static CCW: Kind = ccw::kind::<Rng>();

const PLACES: u16 = 8;
/// The most that is given for one buffer.
const PIECE: u64 = 64 << 10;
const TIMER: u16 = 0;

state! {
    pub struct RngState: "virtio-rng-device", version 1 {
        work: Work<Pieces>,
        /// How many bytes are left in this period, and when it ends. It begins with the first request.
        left: u64,
        until: Option<Ns>,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// So many bytes in each period, and how many ms it has.
    pub most: u64,
    pub period: u32,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { most: i64::MAX as u64, period: 1 << 16 }
    }
}

pub struct Rng {
    setup: Setup,
    s: RngState,
}

fn request(to: &Pieces) -> Request {
    Request::Fill { at: 0, to: to.clone() }
}

impl Virtio for Rng {
    const NAME: &'static str = "virtio-rng-device";
    const ID: u32 = 4;
    const PCI: Look = Look { names: ["virtio-rng-pci", "virtio-rng-pci-transitional", "virtio-rng-pci-non-transitional"], old: Some(0x1005), class: 0x00_ff_00 };
    type Setup = Setup;
    type State = RngState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "max-bytes", kind: "number", about: "how many bytes the guest can have in each period" },
        Opt { name: "period", kind: "number", about: "how long that period is, in ms" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let most = o.number("max-bytes")?.unwrap_or(own.most);
        if most == 0 || most > own.most {
            return Err(Refused::new("'max-bytes' parameter must be positive, and less than 2^63"));
        }
        let period = o.fitting("period")?.unwrap_or(own.period);
        if period == 0 {
            return Err(Refused::new("'period' parameter expects a positive integer"));
        }
        Ok(Setup { most, period })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Rng { s: RngState { work: Work::default(), left: setup.most, until: None }, setup })
    }
    fn queues(&self) -> Vec<u16> {
        vec![PLACES]
    }
    fn offers(&self, _modern: bool) -> u64 {
        0
    }
    fn state(&mut self) -> &mut RngState {
        &mut self.s
    }
    fn check(&self, s: &RngState, next: u64) -> Result<(), Refused> {
        let good = s.left <= self.setup.most && s.work.good(1, next, |p| p.len() <= MOST_PIECES && p.len_all() <= PIECE);
        if good { Ok(()) } else { Err(Refused::new("what it was asked cannot be")) }
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        // Without anything left the buffers stay with the guest until the period ends.
        while self.s.left > 0 && cx.take(queue, chain)? {
            if self.s.until.is_none() {
                let until = cx.now().after(u64::from(self.setup.period) * 1_000_000);
                self.s.until = Some(until);
                cx.wake(TIMER, Some(until));
            }
            let mut rest = bytes_of(&chain.into).min(PIECE).min(self.s.left);
            self.s.left -= rest;
            let mut to = Vec::new();
            for (at, len) in &chain.into {
                let now = rest.min((*len).into());
                if now == 0 {
                    break;
                }
                to.push((*at, now as u32));
                rest -= now;
            }
            if to.is_empty() {
                cx.give(chain.tag, 0);
            } else {
                self.s.work.next(chain.tag, to.into(), cx, request);
            }
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let Some((tag, to)) = self.s.work.end(ask, cx) else { return Ok(()) };
        cx.give(tag, if *answer == Answer::Done { to.len_all() as u32 } else { 0 });
        Ok(())
    }
    fn due(&mut self, _: u16, cx: &mut Cx<'_>) -> Result<(), Fault> {
        (self.s.left, self.s.until) = (self.setup.most, None);
        cx.again();
        Ok(())
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        // The guest does not get more by resetting it.
        if whole {
            self.s = RngState { work: Work::default(), left: self.setup.most, until: None };
            cx.wake(TIMER, None);
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.s.work.resume(cx, request);
        cx.wake(TIMER, self.s.until);
    }
}
