// Spec: docs/engine-specs/iommus.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "IOMMU device"
//! What stands between the cards of a machine and its memory, for a guest that has no other. The guest puts each card in a domain, and says what the domain shows of the memory.
//!
//! Here are its orders and its table ([`domains`]). Who asks for a card where an address is does it with [`Domains::find`], and says what could not be done with a message, that goes to the guest as an event.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::{front, skip};
use crate::queue::{Chain, Fault, bytes_of};
use crate::{Look, Mmio, pci};
use domains::{Domains, Order, Page, Said};
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Refused, state};

pub mod domains;
#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Iommu>>();
pub static PCI: [Kind; 1] = pci::kind::<Iommu>();

const PLACES: u16 = 256;
/// The queue of its orders, and that of what the cards could not do.
const ORDERS: u16 = 0;
const EVENTS: u16 = 1;
/// How many bytes there are for what is told of a card.
const PROBE: u32 = 512;
/// Where `bypass` is in the configuration.
const BYPASS: usize = 36;
/// A range where addresses may go; numbers of domains; maps; what a card has; those of registers; `bypass` in the configuration.
const OFFERS: u64 = 1 | 1 << 1 | 1 << 2 | 1 << 4 | 1 << 5 | 1 << 6;

/// Addresses that a card may not be given: from, to, and whether interrupts go there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reserved {
    pub first: u64,
    pub last: u64,
    pub interrupts: bool,
}

#[derive(Clone, Debug)]
pub struct Setup {
    /// What a card without a domain sees when the machine begins: all, or nothing.
    pub bypass: bool,
    /// The smallest page.
    pub page: u64,
    /// How many bits an address has.
    pub bits: u8,
    pub reserved: Vec<Reserved>,
}
impl Default for Setup {
    fn default() -> Self {
        Setup { bypass: true, page: 4096, bits: 64, reserved: Vec::new() }
    }
}

state! {
    pub struct IommuState: "virtio-iommu-device", version 1 {
        domains: Domains,
        bypass: bool,
    }
}

pub struct Iommu {
    setup: Setup,
    s: IommuState,
}

/// Numbers of the guest, one after another.
struct Taking<'a>(&'a [u8]);
impl Taking<'_> {
    fn number<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (now, rest) = self.0.split_first_chunk()?;
        self.0 = rest;
        Some(*now)
    }
    fn u32(&mut self) -> Option<u32> {
        self.number().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.number().map(u64::from_le_bytes)
    }
}

fn reserved(text: &str) -> Result<Vec<Reserved>, Refused> {
    let one = |(n, t): (usize, &str)| {
        let number = |t: &str| t.strip_prefix("0x").map_or_else(|| t.parse(), |h| u64::from_str_radix(h, 16)).ok();
        let parts: Vec<_> = t.split(':').map(number).collect();
        let [Some(first), Some(last), Some(kind)] = parts[..] else { return Err(Refused::new(format!("reserved region '{t}': it has to be LOW:HIGH:KIND"))) };
        if kind > 1 {
            return Err(Refused::new(format!("reserved region {n} has an invalid type")));
        }
        if last < first {
            return Err(Refused::new(format!("reserved region '{t}' ends before it begins")));
        }
        Ok(Reserved { first, last, interrupts: kind == 1 })
    };
    text.split(',').filter(|t| !t.is_empty()).enumerate().map(one).collect()
}

impl Iommu {
    /// What the guest asks for, without its head. `None` if it is shorter than it should be.
    fn order(&mut self, kind: u8, mut m: Taking<'_>) -> Option<Said> {
        const PASS: u32 = 1;
        let first = m.u32()?;
        let order = match kind {
            1 => {
                let (card, flags, _) = (m.u32()?, m.u32()?, m.u32()?);
                if flags & !PASS != 0 {
                    return Some(Said::Invalid);
                }
                if !self.is_card(card) {
                    return Some(Said::NotThere);
                }
                Order::Attach { card, domain: first, bypass: flags & PASS != 0 }
            }
            2 => {
                let (card, _) = (m.u32()?, m.u64()?);
                if !self.is_card(card) {
                    return Some(Said::NotThere);
                }
                Order::Detach { card, domain: first }
            }
            3 => {
                let (from, last, to, flags) = (m.u64()?, m.u64()?, m.u64()?, m.u32()?);
                Order::Map { domain: first, first: from, page: Page { last, to, flags } }
            }
            4 => {
                let (from, last, _) = (m.u64()?, m.u64()?, m.u32()?);
                Order::Unmap { domain: first, first: from, last }
            }
            _ => return Some(Said::Unknown),
        };
        Some(self.s.domains.does(order))
    }
    /// By its bus, its place there and its function.
    fn is_card(&self, card: u32) -> bool {
        card <= 0xffff
    }
    /// What is told of a card: where it may not be given addresses. `None` if there is no room for all.
    fn about(&self) -> Option<Vec<u8>> {
        let mut out = Vec::new();
        for r in &self.setup.reserved {
            // Reserved memory, of 20 bytes.
            out.extend([1, 0, 20, 0, r.interrupts.into(), 0, 0, 0]);
            out.extend(r.first.to_le_bytes());
            out.extend(r.last.to_le_bytes());
        }
        (out.len() <= PROBE as usize).then(|| {
            out.resize(PROBE as usize, 0);
            out
        })
    }
}

impl Virtio for Iommu {
    const NAME: &'static str = "virtio-iommu-device";
    const ID: u32 = 23;
    const PCI: Look = Look { names: ["virtio-iommu-pci", "", ""], old: None, class: 0x08_06_00 };
    type Setup = Setup;
    type State = IommuState;

    /// Whoever asks it for a card says there what that card could not do.
    const LINES: u16 = 1;
    const OPTIONS: &'static [Opt] = &[
        Opt { name: "boot-bypass", kind: "yes", about: "a card without a domain sees all the memory when the machine begins" },
        Opt { name: "granule", kind: "text", about: "the smallest page: 4k, 8k, 16k, 64k or host" },
        Opt { name: "aw-bits", kind: "number", about: "how many bits an address has, from 32 to 64" },
        Opt { name: "reserved-regions", kind: "text", about: "addresses that no card may be given: LOW:HIGH:KIND, with commas between; the kind is 0, or 1 for those of interrupts" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let page = match o.text("granule") {
            None | Some("host" | "4k") => 4 << 10,
            Some("8k") => 8 << 10,
            Some("16k") => 16 << 10,
            Some("64k") => 64 << 10,
            Some(other) => return Err(Refused::new(format!("Parameter 'granule' does not accept value '{other}'"))),
        };
        let bits = o.fitting("aw-bits")?.unwrap_or(own.bits);
        if !(32..=64).contains(&bits) {
            return Err(Refused::new("aw-bits must be within [32,64]"));
        }
        Ok(Setup { bypass: o.yes("boot-bypass")?.unwrap_or(own.bypass), page, bits, reserved: reserved(o.text("reserved-regions").unwrap_or_default())? })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        Ok(Iommu { s: IommuState { domains: Domains::default(), bypass: setup.bypass }, setup })
    }
    fn queues(&self) -> Vec<u16> {
        vec![PLACES; 2]
    }
    fn offers(&self, _modern: bool) -> u64 {
        OFFERS
    }
    fn state(&mut self) -> &mut IommuState {
        &mut self.s
    }
    fn check(&self, s: &IommuState, _next: u64) -> Result<(), Refused> {
        s.domains.check()
    }

    fn config(&self, _: Agreed) -> Config {
        let last = u64::MAX >> (64 - self.setup.bits);
        let config = Config::new(40).with(0, &(!(self.setup.page - 1)).to_le_bytes()).with(16, &last.to_le_bytes());
        config.with(28, &u32::MAX.to_le_bytes()).with(32, &PROBE.to_le_bytes()).with(BYPASS, &[self.s.bypass.into()])
    }
    fn write_config(&mut self, at: usize, bytes: &[u8], cx: &mut Cx<'_>) {
        let new = BYPASS.checked_sub(at).and_then(|n| bytes.get(n));
        if let Some(value @ (0 | 1)) = new.copied()
            && self.s.bypass != (value == 1)
        {
            self.s.bypass = value == 1;
            cx.config_changed();
        }
    }

    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        // The buffers of the events wait there until there is one.
        while queue == ORDERS && cx.take(queue, chain)? {
            if bytes_of(&chain.into) < 4 || bytes_of(&chain.out) < 4 {
                return Err(Fault::Device("virtio-iommu bad head/tail size"));
            }
            let mut head = [0; 4];
            front(cx.memory()?, &mut chain.out, &mut head)?;
            // None of them is longer, and only the one that asks of a card has more, that nobody reads.
            let mut rest = vec![0; bytes_of(&chain.out).min(64) as usize];
            front(cx.memory()?, &mut chain.out, &mut rest)?;
            let mut done = 0;
            let said = if head[0] == 5 {
                // Its end comes after the room for what is told, also when nothing is.
                match (Taking(&rest).u32(), self.about()) {
                    _ if bytes_of(&chain.into) < u64::from(PROBE) + 4 => Said::Invalid,
                    (Some(card), about) => {
                        let said = match about {
                            _ if !self.is_card(card) => Said::NotThere,
                            None => Said::Invalid,
                            Some(about) => {
                                cx.write(&chain.into, &about);
                                Said::Ok
                            }
                        };
                        skip(&mut chain.into, PROBE.into());
                        done = PROBE;
                        said
                    }
                    (None, _) => Said::Invalid,
                }
            } else {
                self.order(head[0], Taking(&rest)).unwrap_or(Said::Invalid)
            };
            done += cx.write(&chain.into, &[said as u8, 0, 0, 0]);
            cx.give(chain.tag, done);
        }
        Ok(())
    }
    /// What a card could not do: the address, and with it the card (32 bits), the reason (8) and what it wanted (8). Without a buffer it is lost.
    fn message(&mut self, line: u16, at: u64, data: u64, cx: &mut Cx<'_>) -> Result<(), Fault> {
        let mut chain = Chain::default();
        if line != 0 || !cx.take(EVENTS, &mut chain)? {
            return Ok(());
        }
        let flags = u32::from((data >> 40) as u8 & 7) | 1 << 8;
        let mut event = [0; 24];
        event[0] = (data >> 32) as u8;
        event[4..8].copy_from_slice(&flags.to_le_bytes());
        event[8..12].copy_from_slice(&(data as u32).to_le_bytes());
        event[16..].copy_from_slice(&at.to_le_bytes());
        if bytes_of(&chain.into) < event.len() as u64 {
            return Err(Fault::Device("error buffer of wrong size"));
        }
        let done = cx.write(&chain.into, &event);
        cx.give(chain.tag, done);
        Ok(())
    }
    fn answered(&mut self, _: Ask, _: &Answer, _: &mut Cx<'_>) -> Result<(), Fault> {
        Ok(())
    }

    fn stop(&mut self, _: Option<u16>, _: bool, _: &mut Cx<'_>) {}
    fn reset(&mut self, whole: bool, _: &mut Cx<'_>) {
        self.s.domains = Domains::default();
        // The guest does not get it back by resetting the device: only with the whole machine.
        if whole {
            self.s.bypass = self.setup.bypass;
        }
    }
    fn resume(&mut self, _: &mut Cx<'_>) {}
}
