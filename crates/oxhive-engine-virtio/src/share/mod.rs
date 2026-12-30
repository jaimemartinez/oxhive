// Spec: docs/engine-specs/virtio-9p.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "9P transport"
//! A folder of the host inside the guest. The device only carries messages of 9P between the guest and a server that is outside, and never reads them.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::queue::{Chain, Fault, MOST_PIECES, bytes_of};
use crate::{Look, Mmio, Work, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Pieces, Refused, Request, state};
use std::borrow::Cow;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Share>>();
pub static PCI: [Kind; 3] = pci::kinds::<Share>();

const PLACES: u16 = 128;
/// What there is before each message and each answer.
const HEAD: u64 = 7;
const TAG: usize = 31;
/// It has a name.
const NAMED: u64 = 1;

state! {
    #[derive(Default)]
    pub struct ShareState: "virtio-9p-device", version 1 {
        /// What each one sent, and its room.
        work: Work<(Pieces, Pieces)>,
        /// Who waits to know whether the guest has something of the share, and what was said last.
        watching: Option<Ask>,
        used: bool,
    }
}

#[derive(Clone, Debug, Default)]
pub struct Setup {
    /// The name that the guest mounts, up to 31 bytes.
    pub tag: String,
}

pub struct Share {
    setup: Setup,
    s: ShareState,
}
impl Share {
    fn watch(&mut self, cx: &mut Cx<'_>) {
        let ask = cx.alone();
        self.s.watching = Some(ask);
        cx.ask(ask, Request::Link { seen: self.s.used });
    }
}

impl Virtio for Share {
    const NAME: &'static str = "virtio-9p-device";
    const ID: u32 = 9;
    const PCI: Look = Look { names: ["virtio-9p-pci", "virtio-9p-pci-transitional", "virtio-9p-pci-non-transitional"], old: Some(0x1009), class: 0x00_02_00 };
    type Setup = Setup;
    type State = ShareState;

    const OPTIONS: &'static [Opt] = &[Opt { name: "mount_tag", kind: "text", about: "the name by which the guest mounts it, up to 31 bytes" }];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let tag = o.text("mount_tag").unwrap_or_default();
        if tag.len() > TAG {
            return Err(Refused::new(format!("mount tag '{tag}' ({} bytes) is longer than maximum ({TAG} bytes)", tag.len())));
        }
        Ok(Setup { tag: tag.into() })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Share { setup, s: ShareState::default() })
    }
    fn queues(&self) -> Vec<u16> {
        vec![PLACES]
    }
    fn offers(&self, _modern: bool) -> u64 {
        NAMED
    }
    fn state(&mut self) -> &mut ShareState {
        &mut self.s
    }
    fn check(&self, s: &ShareState, next: u64) -> Result<(), Refused> {
        let good = |p: &Pieces| p.len() <= MOST_PIECES && p.len_all() >= HEAD && p.len_all() <= u32::MAX.into();
        if s.work.good(1, next, |(from, to)| good(from) && good(to)) { Ok(()) } else { Err(Refused::new("what it was asked cannot be")) }
    }
    fn stays(&self) -> Option<Cow<'static, str>> {
        // One that has no answer may open something.
        (self.s.used || !self.s.work.is_empty()).then(|| format!("the guest has the folder '{}' of the host mounted, and it has to unmount it first", self.setup.tag).into())
    }

    fn config(&self, _: Agreed) -> Config {
        let tag = self.setup.tag.as_bytes();
        Config::new(2 + tag.len()).with(0, &(tag.len() as u16).to_le_bytes()).with(2, tag)
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        while cx.take(queue, chain)? {
            if bytes_of(&chain.into) < HEAD {
                return Err(Fault::Device("The guest sent a VirtFS request without space for the reply"));
            }
            if bytes_of(&chain.out) < HEAD {
                return Err(Fault::Device("The guest sent a malformed VirtFS request: it has no header"));
            }
            let ask = self.s.work.begin(chain.tag, (chain.out.clone().into(), chain.into.clone().into()), cx);
            let (from, to) = (chain.out.clone().into(), chain.into.clone().into());
            cx.ask(ask, Request::Serve { from, to });
        }
        Ok(())
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if self.s.watching == Some(ask) {
            if let Answer::Link(used) = answer {
                self.s.used = *used;
                self.watch(cx);
            }
            return Ok(());
        }
        let Some((tag, (_, to))) = self.s.work.end(ask, cx) else { return Ok(()) };
        match answer {
            Answer::Filled(n) if u64::from(*n) <= to.len_all() => {
                cx.give(tag, *n);
                Ok(())
            }
            // What it had open is not there any more either.
            Answer::Unknown => Err(Fault::Device("The folder of the host is not that of before, and has to be mounted again")),
            _ => Err(Fault::Device("The guest sent a malformed VirtFS request, or without space for its reply")),
        }
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        // The server knows by this that the guest begins again.
        if let Some(ask) = self.s.watching.take() {
            cx.forget(ask);
        }
        if whole {
            self.s = ShareState::default();
        }
        self.s.used = false;
        self.watch(cx);
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        if let Some(ask) = self.s.watching {
            cx.ask(ask, Request::Link { seen: self.s.used });
        }
        self.s.work.unsure(cx);
    }
}
