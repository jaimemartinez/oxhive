// Spec: docs/engine-specs/virtio-crypto.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Crypto Device"
//! A card that ciphers for the guest. The device only carries its requests to whoever does it, and looks at nothing but how long they are: the keys and the sessions are outside, and are never in a state.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::queue::{Chain, Fault, MOST_PIECES, bytes_of};
use crate::{Look, Mmio, Work, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Pieces, Refused, Request, state};
use std::borrow::Cow;

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Crypto>>();
pub static PCI: [Kind; 1] = pci::kind::<Crypto>();

const PLACES: u16 = 1024;
/// The least that a request has: its head and what is of its kind, for one of control and for one of data.
const HEAD: u64 = 16;
const HEADS: u64 = 72;
/// The most that one ciphers, and the most that a request has in each direction.
const LONGEST: u64 = 1 << 20;
const MOST: u64 = HEADS + LONGEST + 16;
/// AES in ECB, CBC, CTR and XTS, and 3DES in the first three.
const CIPHERS: u32 = 1 << 2 | 1 << 3 | 1 << 4 | 1 << 7 | 1 << 8 | 1 << 9 | 1 << 13;
const RSA: u32 = 1 << 1;
/// Ciphers, and those of two keys. Sums and codes of authentication are not there, and it is not said that they are.
const SERVICES: u32 = 1 | 1 << 4;
const LONGEST_KEY: u32 = 64;

state! {
    #[derive(Default)]
    pub struct CryptoState: "virtio-crypto-device", version 1 {
        /// What each one sent, and its room.
        work: Work<(Pieces, Pieces)>,
        /// Who waits to know whether the guest has a session, and what was said last.
        watching: Option<Ask>,
        used: bool,
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Setup {
    /// Those of data: as many as who does the work has.
    pub queues: u16,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { queues: 1 }
    }
}

pub struct Crypto {
    setup: Setup,
    s: CryptoState,
}
impl Crypto {
    fn watch(&mut self, cx: &mut Cx<'_>) {
        let ask = cx.alone();
        self.s.watching = Some(ask);
        cx.ask(ask, Request::Link { seen: self.s.used });
    }
    /// What is wrong with how long it is, if something is.
    fn wrong(control: bool, chain: &Chain) -> Option<&'static str> {
        let (from, to) = (bytes_of(&chain.out), bytes_of(&chain.into));
        let none = chain.out.is_empty() || chain.into.is_empty();
        match control {
            true if none => Some("virtio-crypto ctrl missing headers"),
            true if from < HEAD => Some("virtio-crypto request ctrl_hdr too short"),
            true if from < HEADS => Some("virtio-crypto request ctrl body too short"),
            false if none => Some("virtio-crypto dataq missing headers"),
            false if from < HEADS => Some("virtio-crypto request outhdr too short"),
            _ if to < 1 => Some("virtio-crypto request inhdr too short"),
            _ if from > MOST || to > MOST => Some("virtio-crypto too big length"),
            _ => None,
        }
    }
}

impl Virtio for Crypto {
    const NAME: &'static str = "virtio-crypto-device";
    const ID: u32 = 20;
    const PCI: Look = Look { names: ["virtio-crypto-pci"; 3], old: None, class: 0x00_ff_00 };
    type Setup = Setup;
    type State = CryptoState;

    const OPTIONS: &'static [Opt] = &[];
    fn setup(_: &Options) -> Result<Setup, Refused> {
        Ok(Setup::default())
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        if !(1..1024).contains(&setup.queues) {
            return Err(Refused::new(format!("Invalid number of queues (= {}), must be a positive integer less than 1024.", setup.queues)));
        }
        Ok(Crypto { setup, s: CryptoState::default() })
    }
    fn queues(&self) -> Vec<u16> {
        vec![PLACES; usize::from(self.setup.queues) + 1]
    }
    fn messages(&self) -> u16 {
        2
    }
    fn offers(&self, _modern: bool) -> u64 {
        0
    }
    fn state(&mut self) -> &mut CryptoState {
        &mut self.s
    }
    fn check(&self, s: &CryptoState, next: u64) -> Result<(), Refused> {
        let good = |(from, to): &(Pieces, Pieces)| from.len().max(to.len()) <= MOST_PIECES && (HEADS..=MOST).contains(&from.len_all()) && (1..=MOST).contains(&to.len_all());
        if s.work.good(usize::from(self.setup.queues) + 1, next, good) { Ok(()) } else { Err(Refused::new("what it was asked cannot be")) }
    }
    fn stays(&self) -> Option<Cow<'static, str>> {
        (self.s.used || !self.s.work.is_empty()).then_some("the guest has keys in its card that ciphers, and they do not go with the machine".into())
    }

    fn config(&self, _: Agreed) -> Config {
        let words = [1, self.setup.queues.into(), SERVICES, CIPHERS, 0, 0, 0, 0, 0, LONGEST_KEY, 0, RSA];
        words.iter().enumerate().fold(Config::new(56), |c, (n, w): (usize, &u32)| c.with(4 * n, &w.to_le_bytes())).with(48, &LONGEST.to_le_bytes())
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let control = queue == self.setup.queues;
        while cx.take(queue, chain)? {
            if let Some(why) = Self::wrong(control, chain) {
                return Err(Fault::Device(why));
            }
            let (from, to): (Pieces, Pieces) = (chain.out.clone().into(), chain.into.clone().into());
            let ask = self.s.work.begin(chain.tag, (from.clone(), to.clone()), cx);
            cx.ask(ask, Request::Of { drive: control.into(), what: Box::new(Request::Serve { from, to }) });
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
            Answer::Unknown => Err(Fault::Device("The keys of the guest are not there any more")),
            _ => Err(Fault::Device("The guest sent a virtio-crypto request that cannot be")),
        }
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        // Who does the work knows by this that the guest begins again, and forgets its keys.
        if let Some(ask) = self.s.watching.take() {
            cx.forget(ask);
        }
        if whole {
            self.s = CryptoState::default();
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
