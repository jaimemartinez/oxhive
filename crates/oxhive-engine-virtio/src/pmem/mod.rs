// Spec: docs/engine-specs/virtio-small.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "PMEM Device"
//! Memory that is a file of the node: the guest reads and writes in it without anybody, and what it wants to be safe it asks for here. Who makes the machine puts the memory in its place.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::front;
use crate::queue::{Chain, Fault, bytes_of};
use crate::{Look, Mmio, Work, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Pieces, Refused, Request, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Pmem>>();
pub static PCI: [Kind; 1] = pci::kind::<Pmem>();

state! {
    pub struct PmemState: "virtio-pmem", version 1 {
        /// Of each one, where its answer goes.
        work: Work<Pieces>,
    }
}

/// Where the memory is, and how much.
#[derive(Clone, Copy, Debug, Default)]
pub struct Setup {
    pub at: u64,
    pub size: u64,
}

pub struct Pmem {
    setup: Setup,
    s: PmemState,
}

impl Virtio for Pmem {
    const NAME: &'static str = "virtio-pmem";
    const ID: u32 = 27;
    const PCI: Look = Look { names: ["virtio-pmem-pci", "", ""], old: None, class: 0x00_ff_00 };
    type Setup = Setup;
    type State = PmemState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "memaddr", kind: "size", about: "where its memory is" }, Opt { name: "size", kind: "size", about: "how much it is" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        Ok(Setup { at: o.number("memaddr")?.unwrap_or(0), size: o.number("size")?.unwrap_or(0) })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.at.checked_add(setup.size).is_none() {
            return Err(Refused::new("the memory of virtio-pmem ends beyond the last address"));
        }
        Ok(Pmem { setup, s: PmemState { work: Work::default() } })
    }
    fn queues(&self) -> Vec<u16> {
        vec![128]
    }
    fn offers(&self, _modern: bool) -> u64 {
        0
    }
    fn state(&mut self) -> &mut PmemState {
        &mut self.s
    }
    fn check(&self, s: &PmemState, next: u64) -> Result<(), Refused> {
        if s.work.good(1, next, |to| to.len_all() == 4) { Ok(()) } else { Err(Refused::new("what the guest wants to be safe cannot be")) }
    }
    fn config(&self, _: Agreed) -> Config {
        Config::new(16).with(0, &self.setup.at.to_le_bytes()).with(8, &self.setup.size.to_le_bytes())
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        while cx.take(queue, chain)? {
            let mut kind = [0; 4];
            if bytes_of(&chain.out) < 4 || bytes_of(&chain.into) < 4 {
                return Err(Fault::Device("virtio-pmem request not proper"));
            }
            front(cx.memory()?, &mut chain.out, &mut kind)?;
            let mut to = Vec::new();
            let mut left = 4;
            for (at, len) in &chain.into {
                let now = left.min(*len);
                if now > 0 {
                    to.push((*at, now));
                }
                left -= now;
            }
            if kind == [0; 4] {
                self.s.work.next(chain.tag, to.into(), cx, |_| Request::Flush);
            } else {
                // Nothing else is known, and that nothing was done has to be seen.
                let n = cx.write(&to, &1u32.to_le_bytes());
                cx.give(chain.tag, n);
            }
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let Some((tag, to)) = self.s.work.end(ask, cx) else { return Ok(()) };
        let failed = !matches!(answer, Answer::Done);
        let n = cx.write(&to, &u32::from(failed).to_le_bytes());
        cx.give(tag, n);
        Ok(())
    }
    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, _cx: &mut Cx<'_>) {
        if whole {
            self.s.work = Work::default();
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.s.work.resume(cx, |_| Request::Flush);
    }
}
