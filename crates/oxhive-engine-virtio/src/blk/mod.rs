// Spec: docs/engine-specs/virtio-blk.md
// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Block Device"
//! A disk. What it reads and writes goes between the drive and the memory of the guest without passing through here.
//!
//! **A request whose end nobody knows is done again**: the same bytes in the same place give the same disk. What to do with an error of the drive (stop the machine, say it, pass over it) is of whoever serves the drive.
use crate::agree::{Agreed, Config, Cx, Virtio};
use crate::bytes::{front, last, scatter};
use crate::queue::{Chain, Fault, MOST_PIECES, MOST_PLACES, Tag, bytes_of};
use crate::{Look, Mmio, Work, pci};
use oxhive_engine_base::{Answer, Ask, Kind, Opt, Options, Pieces, Refused, Request, choice, state};

#[cfg(test)]
mod tests;

pub static KIND: Kind = Kind::of::<Mmio<Blk>>();
pub static PCI: [Kind; 3] = pci::kinds::<Blk>();

const SECTOR: u64 = 512;
/// How many bytes the head of a request has, and what comes in an order to give room back or to write zeros.
const HEAD: usize = 16;
const RANGE: usize = 16;
const SERIAL: usize = 20;

mod feature {
    pub const PIECES: u64 = 1 << 2;
    pub const GEOMETRY: u64 = 1 << 4;
    pub const READ_ONLY: u64 = 1 << 5;
    pub const BLOCK: u64 = 1 << 6;
    pub const FLUSH: u64 = 1 << 9;
    pub const TOPOLOGY: u64 = 1 << 10;
    pub const CACHE: u64 = 1 << 11;
    pub const QUEUES: u64 = 1 << 12;
    pub const GIVE_BACK: u64 = 1 << 13;
    pub const ZEROS: u64 = 1 << 14;
}
mod order {
    pub const READ: u32 = 0;
    pub const WRITE: u32 = 1;
    pub const FLUSH: u32 = 4;
    pub const SERIAL: u32 = 8;
    pub const GIVE_BACK: u32 = 11;
    pub const ZEROS: u32 = 13;
    /// Of old drivers: it says nothing any more.
    pub const BARRIER: u32 = 1 << 31;
}
const GOOD: u8 = 0;
const FAILED: u8 = 1;
const UNKNOWN: u8 = 2;
/// Where the configuration has the only byte that is written.
const CACHE_AT: usize = 32;

choice! {
    pub enum What { Read = 0, Write = 1, Zeros = 2, GiveBack = 3, Flush = 4 }
}
state! {
    /// One that the drive has.
    pub struct UnderState: "virtio-blk-request", version 1 {
        what: What,
        at: u64,
        len: u64,
        pieces: Pieces,
        /// Of zeros: the room may be given back.
        unmap: bool,
        /// It has to survive a power cut before its answer.
        safe: bool,
        /// Where the guest wants to know how it went.
        answer: u64,
    }
}
state! {
    pub struct BlkState: "virtio-blk-device", version 1 {
        work: Work<UnderState>,
        /// The guest is told that a write is done before it is safe.
        cache: bool,
        /// Which drive it is of those that there have been, its size, and whether it is only to read.
        change: u64,
        bytes: u64,
        read_only: bool,
        watching: Option<Ask>,
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub queues: u16,
    pub places: u16,
    pub serial: String,
    pub logical: u32,
    pub physical: u32,
    pub min_io: u32,
    pub opt_io: u32,
    pub cache: bool,
    /// The guest may change that.
    pub cache_can_change: bool,
    pub flush_without_cache: bool,
    pub give_back: bool,
    pub zeros: bool,
    pub most_give_back: u32,
    pub most_zeros: u32,
    pub give_back_granularity: Option<u32>,
    pub pieces: u32,
    /// Cylinders, heads and sectors, if they are not worked out.
    pub geometry: Option<(u16, u8, u8)>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup {
            queues: 1,
            places: 256,
            serial: String::new(),
            logical: 512,
            physical: 512,
            min_io: 0,
            opt_io: 0,
            cache: true,
            cache_can_change: true,
            flush_without_cache: true,
            give_back: true,
            zeros: true,
            most_give_back: MOST_SECTORS,
            most_zeros: MOST_SECTORS,
            give_back_granularity: None,
            pieces: 254,
            geometry: None,
        }
    }
}
/// 2 GiB less a sector, so that it fits in 31 bits of bytes.
const MOST_SECTORS: u32 = 4_194_303;

pub struct Blk {
    setup: Setup,
    s: BlkState,
}

fn fresh(setup: &Setup) -> BlkState {
    BlkState { work: Work::default(), cache: setup.cache, change: 0, bytes: 0, read_only: false, watching: None }
}

fn request(u: &UnderState) -> Request {
    match u.what {
        What::Read => Request::Fill { at: u.at, to: u.pieces.clone() },
        What::Write => Request::Drain { at: u.at, from: u.pieces.clone(), safe: u.safe },
        What::Zeros => Request::Zero { at: u.at, len: u.len, unmap: u.unmap },
        What::GiveBack => Request::GiveBack { at: u.at, len: u.len },
        What::Flush => Request::Flush,
    }
}

impl Blk {
    fn watch(&mut self, cx: &mut Cx<'_>) {
        let ask = cx.alone();
        self.s.watching = Some(ask);
        cx.ask(ask, Request::Medium { seen: self.s.change });
    }

    /// Whether so many bytes from there are all in the disk and in whole blocks.
    fn fits(&self, sector: u64, len: u64) -> Option<u64> {
        let (at, block) = (sector.checked_mul(SECTOR)?, u64::from(self.setup.logical));
        (at.is_multiple_of(block) && len.is_multiple_of(block) && at.checked_add(len)? <= self.s.bytes).then_some(at)
    }

    /// One request of the guest. `Err` in the inner one: it is answered at once with that.
    fn one(&mut self, chain: &mut Chain, answer: u64, cx: &mut Cx<'_>) -> Result<Result<UnderState, (u8, u32)>, Fault> {
        let mut head = [0; HEAD];
        if !front(cx.memory()?, &mut chain.out, &mut head)? {
            return Err(Fault::Device("virtio-blk request outhdr too short"));
        }
        let head = u128::from_le_bytes(head);
        let (kind, sector) = (head as u32 & !order::BARRIER, (head >> 64) as u64);
        let safe = !self.s.cache;
        let under = |what, at, len, pieces| UnderState { what, at, len, pieces, unmap: false, safe, answer };
        Ok(match kind {
            order::READ => {
                let len = bytes_of(&chain.into);
                match self.fits(sector, len) {
                    Some(_) if len == 0 => Err((GOOD, 0)),
                    Some(at) if len < u32::MAX.into() => Ok(under(What::Read, at, len, chain.into.clone().into())),
                    _ => Err((FAILED, 0)),
                }
            }
            order::WRITE => {
                let len = bytes_of(&chain.out);
                match self.fits(sector, len) {
                    _ if self.s.read_only => Err((FAILED, 0)),
                    Some(_) if len == 0 => Err((GOOD, 0)),
                    Some(at) => Ok(under(What::Write, at, len, chain.out.clone().into())),
                    None => Err((FAILED, 0)),
                }
            }
            order::FLUSH => Ok(under(What::Flush, 0, 0, Pieces::default())),
            order::SERIAL => {
                let mut serial = [0; SERIAL];
                for (to, b) in serial.iter_mut().zip(self.setup.serial.bytes()) {
                    *to = b;
                }
                Err((GOOD, scatter(cx.memory()?, &chain.into, &serial)?))
            }
            order::GIVE_BACK | order::ZEROS => {
                let zeros = kind == order::ZEROS;
                let (offered, most) = if zeros { (self.setup.zeros, self.setup.most_zeros) } else { (self.setup.give_back, self.setup.most_give_back) };
                if !offered {
                    return Ok(Err((UNKNOWN, 0)));
                }
                let mut range = [0; RANGE];
                if !front(cx.memory()?, &mut chain.out, &mut range)? {
                    return Err(Fault::Device("virtio-blk discard/write_zeroes header too short"));
                }
                let range = u128::from_le_bytes(range);
                let (sector, sectors, flags) = (range as u64, (range >> 64) as u32, (range >> 96) as u32);
                let len = u64::from(sectors) * SECTOR;
                match self.fits(sector, len) {
                    // Only one range each time, as its configuration says, and no flag but that of giving the room back, for zeros.
                    _ if !chain.out.is_empty() || flags & !u32::from(zeros) != 0 => Err((UNKNOWN, 0)),
                    _ if self.s.read_only || sectors > most => Err((FAILED, 0)),
                    Some(_) if len == 0 => Err((GOOD, 0)),
                    Some(at) => Ok(UnderState { unmap: flags & 1 != 0, ..under(if zeros { What::Zeros } else { What::GiveBack }, at, len, Pieces::default()) }),
                    None => Err((FAILED, 0)),
                }
            }
            _ => Err((UNKNOWN, 0)),
        })
    }

    fn finish(tag: Tag, answer: u64, how: u8, written: u32, cx: &mut Cx<'_>) -> Result<(), Fault> {
        cx.memory()?.write(answer, &[how]).map_err(|_| Fault::Buffer)?;
        cx.give(tag, written.saturating_add(1))
    }
}

impl Virtio for Blk {
    const NAME: &'static str = "virtio-blk-device";
    const ID: u32 = 2;
    const PCI: Look = Look { names: ["virtio-blk-pci", "virtio-blk-pci-transitional", "virtio-blk-pci-non-transitional"], old: Some(0x1001), class: 0x01_00_00 };
    type Setup = Setup;
    type State = BlkState;
    const CHANGES: u64 = feature::READ_ONLY;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "num-queues", kind: "number", about: "how many queues" },
        Opt { name: "queue-size", kind: "number", about: "the places of each one: a power of 2 up to 1024" },
        Opt { name: "seg-max-adjust", kind: "yes", about: "a request has as many pieces as fit in the queue, and not 126" },
        Opt { name: "serial", kind: "text", about: "up to 20 letters" },
        Opt { name: "logical_block_size", kind: "number", about: "the least that is read or written" },
        Opt { name: "physical_block_size", kind: "number", about: "what the drive writes at once" },
        Opt { name: "min_io_size", kind: "number", about: "the least that goes well, in bytes" },
        Opt { name: "opt_io_size", kind: "number", about: "what goes best, in bytes" },
        Opt { name: "discard_granularity", kind: "number", about: "the least whose room is given back" },
        Opt { name: "write-cache", kind: "yes", about: "a write is done before it is safe, until the guest flushes" },
        Opt { name: "config-wce", kind: "yes", about: "the guest can change that" },
        Opt { name: "x-enable-wce-if-config-wce", kind: "yes", about: "flushing is offered also without a cache" },
        Opt { name: "discard", kind: "yes", about: "the guest can give room back" },
        Opt { name: "write-zeroes", kind: "yes", about: "the guest can ask for zeros" },
        Opt { name: "max-discard-sectors", kind: "number", about: "the most of the first at once" },
        Opt { name: "max-write-zeroes-sectors", kind: "number", about: "the most of the second at once" },
        Opt { name: "cyls", kind: "number", about: "cylinders, with heads and secs" },
        Opt { name: "heads", kind: "number", about: "heads" },
        Opt { name: "secs", kind: "number", about: "sectors of each track" },
    ];
    fn setup(o: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        let yes = |name: &str, or: bool| -> Result<bool, Refused> { Ok(o.yes(name)?.unwrap_or(or)) };
        let number = |name: &str, or: u32| -> Result<u32, Refused> { Ok(o.fitting(name)?.unwrap_or(or)) };
        let places = o.number("queue-size")?.unwrap_or(own.places.into());
        if places <= 2 {
            return Err(Refused::new(format!("invalid queue-size property ({places}), must be > 2")));
        }
        let places = u16::try_from(places)
            .ok()
            .filter(|n| n.is_power_of_two() && *n <= MOST_PLACES)
            .ok_or_else(|| Refused::new(format!("invalid queue-size property ({places}), must be a power of 2 (max {MOST_PLACES})")))?;
        let queues = o.fitting("num-queues")?.unwrap_or(own.queues);
        if queues == 0 {
            return Err(Refused::new("num-queues property must be larger than 0"));
        }
        let logical = number("logical_block_size", own.logical)?;
        let physical = number("physical_block_size", own.physical.max(logical))?;
        for (name, n) in [("logical_block_size", logical), ("physical_block_size", physical)] {
            if !n.is_power_of_two() || !(512..=2 << 20).contains(&n) {
                return Err(Refused::new(format!("{name}={n}: it is a power of 2 from 512 to 2097152")));
            }
        }
        if logical > physical {
            return Err(Refused::new("logical_block_size > physical_block_size not supported"));
        }
        let (min_io, opt_io) = (number("min_io_size", 0)?, number("opt_io_size", 0)?);
        for (name, n) in [("min_io_size", min_io), ("opt_io_size", opt_io)] {
            if !n.is_multiple_of(logical) {
                return Err(Refused::new(format!("{name} must be a multiple of logical_block_size")));
            }
        }
        if min_io / logical > u16::MAX.into() {
            return Err(Refused::new("min_io_size must not exceed 65535 logical blocks"));
        }
        let give_back_granularity = o.fitting::<u32>("discard_granularity")?;
        if give_back_granularity.is_some_and(|n| !n.is_multiple_of(logical)) {
            return Err(Refused::new("discard_granularity must be a multiple of logical_block_size"));
        }
        let most = |name: &str| -> Result<u32, Refused> {
            let n = o.number(name)?.unwrap_or(MOST_SECTORS.into());
            u32::try_from(n).ok().filter(|n| (1..=MOST_SECTORS).contains(n)).ok_or_else(|| Refused::new(format!("invalid {name} property ({n}), must be between 1 and {MOST_SECTORS}")))
        };
        let part = |name: &str, most: u64| -> Result<Option<u64>, Refused> {
            match o.number(name)?.filter(|n| *n != 0) {
                Some(n) if n > most => Err(Refused::new(format!("{name} must be between 1 and {most}"))),
                n => Ok(n),
            }
        };
        let geometry = match (part("cyls", 65535)?, part("heads", 255)?, part("secs", 255)?) {
            (None, None, None) => None,
            (c, h, s) => {
                let of = |n: Option<u64>, name: &str, most: u32| n.ok_or_else(|| Refused::new(format!("{name} must be between 1 and {most}")));
                Some((of(c, "cyls", 65535)? as u16, of(h, "heads", 255)? as u8, of(s, "secs", 255)? as u8))
            }
        };
        Ok(Setup {
            queues,
            places,
            serial: o.text("serial").unwrap_or_default().into(),
            logical,
            physical,
            min_io,
            opt_io,
            cache: yes("write-cache", own.cache)?,
            cache_can_change: yes("config-wce", own.cache_can_change)?,
            flush_without_cache: yes("x-enable-wce-if-config-wce", own.flush_without_cache)?,
            give_back: yes("discard", own.give_back)?,
            zeros: yes("write-zeroes", own.zeros)?,
            most_give_back: most("max-discard-sectors")?,
            most_zeros: most("max-write-zeroes-sectors")?,
            give_back_granularity,
            pieces: if yes("seg-max-adjust", true)? { u32::from(places) - 2 } else { 126 },
            geometry,
        })
    }

    fn new(setup: Setup) -> Result<Self, Refused> {
        if setup.logical == 0 || !u64::from(setup.logical).is_multiple_of(SECTOR) {
            return Err(Refused::new("logical_block_size: it is a power of 2 from 512 to 2097152"));
        }
        let s = fresh(&setup);
        Ok(Blk { setup, s })
    }
    fn queues(&self) -> Vec<u16> {
        vec![self.setup.places; self.setup.queues.into()]
    }
    fn offers(&self, _modern: bool) -> u64 {
        let (s, own) = (&self.setup, feature::PIECES | feature::GEOMETRY | feature::BLOCK | feature::TOPOLOGY);
        let more = [
            (self.s.read_only, feature::READ_ONLY),
            (s.cache || s.cache_can_change && s.flush_without_cache, feature::FLUSH),
            (s.cache_can_change, feature::CACHE),
            (s.queues > 1, feature::QUEUES),
            (s.give_back, feature::GIVE_BACK),
            (s.zeros, feature::ZEROS),
        ];
        more.iter().filter(|(on, _)| *on).fold(own, |all, (_, bit)| all | bit)
    }
    fn state(&mut self) -> &mut BlkState {
        &mut self.s
    }
    fn check(&self, s: &BlkState, next: u64) -> Result<(), Refused> {
        let good = |u: &UnderState| u.pieces.len() <= MOST_PIECES && u.at.checked_add(u.len).is_some() && (u.what != What::Read || u.len < u32::MAX.into());
        let watching = s.watching.is_none_or(|a| a.0 >> 63 == 1 && a.0 & !(1 << 63) < next);
        if watching && s.work.good(self.setup.queues.into(), next, good) { Ok(()) } else { Err(Refused::new("its requests cannot be")) }
    }

    fn config(&self, _agreed: Agreed) -> Config {
        let (s, block) = (&self.setup, self.setup.logical);
        let sectors = self.s.bytes / SECTOR;
        // What a BIOS would say of it.
        let (cylinders, heads, track) = s.geometry.unwrap_or_else(|| ((sectors / (16 * 63)).clamp(2, 16383) as u16, 16, 63));
        let len = if s.zeros { 57 } else if s.give_back { 48 } else { 36 };
        let aligned = s.give_back_granularity.unwrap_or(block) / SECTOR as u32;
        Config::new(len)
            .with(0, &sectors.to_le_bytes())
            .with(12, &s.pieces.to_le_bytes())
            .with(16, &cylinders.to_le_bytes())
            .with(18, &[heads, track])
            .with(20, &block.to_le_bytes())
            .with(24, &[(s.physical / block).max(1).ilog2() as u8, 0])
            .with(26, &((s.min_io / block) as u16).to_le_bytes())
            .with(28, &(s.opt_io / block).to_le_bytes())
            .with(CACHE_AT, &[self.s.cache.into()])
            .with(34, &s.queues.to_le_bytes())
            .with(36, &if s.give_back { s.most_give_back } else { 0 }.to_le_bytes())
            .with(40, &u32::from(s.give_back).to_le_bytes())
            .with(44, &aligned.max(1).to_le_bytes())
            .with(48, &s.most_zeros.to_le_bytes())
            .with(52, &1u32.to_le_bytes())
            .with(56, &[1])
    }
    fn write_config(&mut self, at: usize, bytes: &[u8], cx: &mut Cx<'_>) {
        if cx.agreed().has(feature::CACHE)
            && let Some(value) = CACHE_AT.checked_sub(at).and_then(|n| bytes.get(n))
        {
            self.s.cache = value & 1 != 0;
        }
    }

    fn started(&mut self, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if !cx.agreed().has(feature::CACHE) {
            // A driver that does not know how to flush loses nothing.
            self.s.cache = cx.agreed().has(feature::FLUSH) && self.setup.cache;
        }
        Ok(())
    }
    fn rung(&mut self, queue: u16, chain: &mut Chain, cx: &mut Cx<'_>) -> Result<(), Fault> {
        while cx.take(queue, chain)? {
            if chain.out.is_empty() || chain.into.is_empty() {
                return Err(Fault::Device("virtio-blk missing headers"));
            }
            let answer = last(&mut chain.into).ok_or(Fault::Device("virtio-blk request inhdr too short"))?;
            match self.one(chain, answer, cx)? {
                Ok(under) => self.s.work.next(chain.tag, under, cx, request),
                Err((how, written)) => Blk::finish(chain.tag, answer, how, written, cx)?,
            }
        }
        Ok(())
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx<'_>) -> Result<(), Fault> {
        if self.s.watching == Some(ask) {
            self.s.watching = None;
            if let Answer::Medium { change, bytes, read_only } = answer {
                let before = (self.s.bytes / SECTOR, self.s.read_only);
                (self.s.change, self.s.bytes, self.s.read_only) = (*change, bytes.unwrap_or(0), *read_only);
                if before != (self.s.bytes / SECTOR, self.s.read_only) {
                    cx.config_changed();
                }
                self.watch(cx);
            }
            return Ok(());
        }
        let Some((tag, under)) = self.s.work.end(ask, cx) else { return Ok(()) };
        let good = *answer == Answer::Done;
        if good && under.safe && matches!(under.what, What::Zeros | What::GiveBack) {
            // These have no way to say that they are safe.
            self.s.work.next(tag, UnderState { what: What::Flush, ..under }, cx, request);
            return Ok(());
        }
        let written = if under.what == What::Read { under.len as u32 } else { 0 };
        Blk::finish(tag, under.answer, if good { GOOD } else { FAILED }, written, cx)
    }

    fn stop(&mut self, queue: Option<u16>, wait: bool, cx: &mut Cx<'_>) {
        self.s.work.stop(queue, wait, cx);
    }
    fn reset(&mut self, whole: bool, cx: &mut Cx<'_>) {
        self.s.cache = self.setup.cache;
        if whole {
            if let Some(ask) = self.s.watching {
                cx.forget(ask);
            }
            self.s = fresh(&self.setup);
            self.watch(cx);
        }
    }
    fn resume(&mut self, cx: &mut Cx<'_>) {
        self.s.work.resume(cx, request);
        if let Some(ask) = self.s.watching {
            cx.ask(ask, Request::Medium { seen: self.s.change });
        }
    }
}
