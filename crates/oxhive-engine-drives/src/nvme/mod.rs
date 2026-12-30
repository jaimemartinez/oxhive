// Spec: docs/engine-specs/nvme.md
// Public: NVM Express Base Specification 1.4 and 2.0, NVM Command Set Specification 1.0, NVM Express
//! `nvme`: a controller of NVM Express, with its namespaces.
//!
//! The bytes of a disk never go through it: it gives the pieces of the memory of the guest to whoever serves the drive. Only what it has to look at does (compare, verify and copy).
//! Drive `2 * n` is the disk of its namespace `n`, counted from 0, and `2 * n + 1` is the file where the state of its zones is kept.
//!
//! Not there yet: metadata and protection of the data, memory of the controller (CMB and PMR), a subsystem with several controllers, virtual functions, placement of data (FDP) and the random write area of the zones. None of them is offered to the guest.
use crate::around::Writes;
use crate::ata::SECTOR;
use crate::parts::Parts;
use oxhive_engine_base::*;
use oxhive_engine_pci::{About, Bar, Cap, Cx, Function, Messages, Pci, Seat, Wide};

mod admin;
mod data;
mod io;
#[cfg(any(test, feature = "trials"))]
pub(crate) mod knows;
mod orders;
#[cfg(test)]
mod tests;
pub mod zones;

pub use orders::{Line, Order, Places};

pub static KIND: Kind = Kind::of::<Pci<Nvme>>();

/// What a command ended with: the type and the code, and in bit 14 that trying again is no use.
pub mod code {
    const NEVER: u16 = 0x4000;
    pub const GOOD: u16 = 0;
    pub const OPCODE: u16 = 1 | NEVER;
    pub const FIELD: u16 = 2 | NEVER;
    pub const TRANSFER: u16 = 4;
    pub const INTERNAL: u16 = 6;
    pub const ABORTED: u16 = 7;
    pub const NAMESPACE: u16 = 0xb | NEVER;
    pub const SEQUENCE: u16 = 0xc | NEVER;
    pub const SEGMENT: u16 = 0xd | NEVER;
    pub const DESCRIPTORS: u16 = 0xe | NEVER;
    pub const SGL_SHORT: u16 = 0xf | NEVER;
    pub const SGL_KIND: u16 = 0x11 | NEVER;
    pub const OFFSET: u16 = 0x13 | NEVER;
    pub const COMMAND_SET: u16 = 0x2b | NEVER;
    pub const FORMATTING: u16 = 0x84;
    pub const BEYOND: u16 = 0x80 | NEVER;
    pub const NO_COMPLETIONS: u16 = 0x100 | NEVER;
    pub const QUEUE_NUMBER: u16 = 0x101 | NEVER;
    pub const QUEUE_SIZE: u16 = 0x102 | NEVER;
    pub const TOO_MANY_EVENTS: u16 = 0x105 | NEVER;
    pub const VECTOR: u16 = 0x108 | NEVER;
    pub const LOG: u16 = 0x109 | NEVER;
    pub const FORMAT: u16 = 0x10a | NEVER;
    pub const QUEUE_USED: u16 = 0x10c | NEVER;
    pub const NOT_SAVED: u16 = 0x10d | NEVER;
    pub const NOT_CHANGED: u16 = 0x10e | NEVER;
    pub const NOT_OF_ONE: u16 = 0x10f | NEVER;
    pub const ATTACHED: u16 = 0x118 | NEVER;
    pub const NOT_ATTACHED: u16 = 0x11a | NEVER;
    pub const LIST: u16 = 0x11c | NEVER;
    pub const SETS: u16 = 0x12b | NEVER;
    pub const OVERLAP: u16 = 0x181 | NEVER;
    pub const SIZE_LIMIT: u16 = 0x183 | NEVER;
    pub const OVER_THE_EDGE: u16 = 0x1b8 | NEVER;
    pub const ZONE_FULL: u16 = 0x1b9 | NEVER;
    pub const ZONE_READ_ONLY: u16 = 0x1ba | NEVER;
    pub const OFFLINE: u16 = 0x1bb | NEVER;
    pub const WRONG_WRITE: u16 = 0x1bc | NEVER;
    pub const TOO_MANY_ACTIVE: u16 = 0x1bd | NEVER;
    pub const TOO_MANY_OPEN: u16 = 0x1be | NEVER;
    pub const WRONG_CHANGE: u16 = 0x1bf | NEVER;
    pub const WRITE_FAULT: u16 = 0x280;
    pub const UNREADABLE: u16 = 0x281;
    pub const DIFFERENT: u16 = 0x285;
    pub const READ_ONLY: u16 = 0x182 | NEVER;
}

/// The queue of what the controller does by itself.
pub const OWN: u16 = u16::MAX;
/// How many commands begin in one go. The rest come after whoever else has something to do.
const AT_ONCE: usize = 64;
/// How many events are kept while nobody asks.
const EVENTS: usize = 64;
/// How many namespaces there can be.
pub const MOST: usize = 127;
const PAGE: u64 = 4096;
const WORK: u16 = 0;

/// A namespace.
#[derive(Clone, Debug)]
pub struct Space {
    /// From 1.
    pub number: u32,
    /// Its blocks are of 1 << this: 9 to 12, or more.
    pub block: u8,
    pub eui64: u64,
    pub nguid: [u8; 16],
    pub uuid: [u8; 16],
    /// What is given back goes in pieces of so many bytes.
    pub grain: u32,
    pub detached: bool,
    pub zones: Option<zones::Setup>,
}

impl Default for Space {
    fn default() -> Self {
        Space { number: 1, block: 9, eui64: 0, nguid: [0; 16], uuid: [0; 16], grain: 4096, detached: false, zones: None }
    }
}

#[derive(Clone, Debug)]
pub struct Setup {
    pub serial: String,
    pub queues: u16,
    pub vectors: u16,
    /// The longest queue, less one.
    pub longest: u16,
    /// 4 KiB times 1 << this, at most in one command; and to verify; and to append, or 0 if it is the first one.
    pub most: u8,
    pub most_verify: u8,
    pub most_append: u8,
    /// How many commands may wait for an event, less one.
    pub events: u8,
    pub doorbells: bool,
    pub intel: bool,
    pub makes_room: bool,
    pub spaces: Vec<Space>,
}

impl Default for Setup {
    fn default() -> Self {
        Setup { serial: String::new(), queues: 64, vectors: 65, longest: 2047, most: 7, most_verify: 7, most_append: 0, events: 3, doorbells: true, intel: false, makes_room: true, spaces: Vec::new() }
    }
}

state! {
    /// A queue of commands.
    pub struct Sub: "nvme-sub", version 1 {
        pub at: u64,
        /// How many places.
        pub size: u32,
        pub to: u16,
        pub head: u32,
        pub tail: u32,
        pub flight: Vec<Order>,
        /// Who asked to delete it.
        pub leaves: Option<u16>,
    }
}
state! {
    pub struct Done: "nvme-done", version 1 {
        pub result: u64,
        pub sub: u16,
        pub cid: u16,
        pub status: u16,
    }
}
state! {
    /// A queue of what ended.
    pub struct Com: "nvme-com", version 1 {
        pub at: u64,
        pub size: u32,
        pub head: u32,
        pub tail: u32,
        /// The turn of the bit that says that an entry is new.
        pub turn: bool,
        pub vector: Option<u16>,
        /// Those that have no place.
        pub waits: Vec<Done>,
    }
}
state! {
    pub struct SpaceState: "nvme-space", version 1 {
        pub change: u64,
        /// In bytes. Nothing until the drive says it.
        pub bytes: Option<u64>,
        pub read_only: bool,
        pub look: Option<Ask>,
        pub block: u8,
        pub attached: bool,
        /// A number of a command of format that is under way.
        pub formatting: bool,
        pub changed: bool,
        pub zones: Option<zones::ZonesState>,
        /// Since the machine started: sectors and commands, read and written.
        pub read: (u64, u64),
        pub written: (u64, u64),
    }
}
state! {
    /// What the guest set, but for what is of a queue.
    pub struct Features: "nvme-features", version 1 {
        pub over: u16,
        pub under: u16,
        pub cache: bool,
        pub atomic: u32,
        pub events: u32,
        /// What the guest wrote, when, and whether it did.
        pub date: (u64, (Ns, bool)),
        pub host: (u8, u8),
    }
}
state! {
    pub struct NvmeState: "nvme", version 1 {
        pub config: u32,
        pub status: u32,
        pub admin: u32,
        pub admin_subs: u64,
        pub admin_coms: u64,
        /// Which vectors the guest does not want, with the pin.
        pub mask: u32,
        next: u64,
        pub subs: Parts<Option<Sub>>,
        pub coms: Parts<Option<Com>>,
        pub spaces: Parts<SpaceState>,
        /// Those of the controller, and those that the guest left when it turned it off.
        pub own: Vec<Order>,
        /// It is being turned off.
        pub leaving: bool,
        /// It will be turned on when the drives have said what they have.
        pub coming: bool,
        pub features: Features,
        /// Commands that wait for an event.
        pub waits: Vec<u16>,
        /// Kind, and what and page.
        pub events: Vec<(u8, (u8, u8))>,
        /// The kinds that were told and whose page was not read.
        pub hushed: u8,
        /// The pages with the shadows of the doorbells, and those of where it waits.
        pub shadows: Option<(u64, u64)>,
        /// Some work is left for the next turn.
        pub more: bool,
        pub from: u16,
    }
}

pub struct Nvme {
    setup: Setup,
    s: NvmeState,
}

/// The controller while something is done with it.
pub(crate) struct Work<'a, 'b, 'c> {
    set: &'a Setup,
    s: &'a mut NvmeState,
    cx: &'a mut Cx<'b, 'c>,
    writes: &'a mut Writes,
}

mod register {
    pub const VERSION: u64 = 8;
    pub const MASK: u64 = 0xc;
    pub const UNMASK: u64 = 0x10;
    pub const CONFIG: u64 = 0x14;
    pub const STATUS: u64 = 0x1c;
    pub const ADMIN: u64 = 0x24;
    pub const SUBS: u64 = 0x28;
    pub const COMS: u64 = 0x30;
    pub const DOORBELLS: u64 = 0x1000;
}
const ON: u32 = 1;
const READY: u32 = 1;
const FATAL: u32 = 2;
const RESTING: u32 = 1 << 2;
const RESTS: u32 = 2 << 2;
const REST: u32 = 3 << 2;

impl Setup {
    fn drives(&self) -> impl Iterator<Item = (usize, &Space)> {
        self.spaces.iter().enumerate()
    }
    pub fn good(&self) -> Result<(), Refused> {
        let bad = |why: &str| Err(Refused::new(why));
        if self.queues == 0 {
            return bad("max_ioqpairs must be between 1 and 65535");
        }
        if !(1..=2048).contains(&self.vectors) {
            return bad("msix_qsize must be between 1 and 2048");
        }
        if self.serial.is_empty() {
            return bad("serial property not set");
        }
        if self.longest == 0 {
            return bad("mqes property cannot be less than 1");
        }
        if !(1..=9).contains(&self.most) {
            return bad("mdts exceeds IOV_MAX");
        }
        if self.most_append > self.most {
            return bad("zoned.zasl (Zone Append Size Limit) must be less than or equal to mdts (Maximum Data Transfer Size)");
        }
        if !(1..=9).contains(&self.most_verify) {
            return bad("vsl must be non-zero");
        }
        if self.spaces.len() > MOST {
            return Err(Refused::new(format!("{} namespaces: it has up to {MOST}", self.spaces.len())));
        }
        for (n, s) in self.drives() {
            if !(1..=256).contains(&s.number) {
                return bad("invalid namespace id (must be between 0 and 256)");
            }
            if self.spaces[..n].iter().any(|o| o.number == s.number) {
                return Err(Refused::new(format!("namespace id '{}' already allocated", s.number)));
            }
            if !(9..=21).contains(&s.block) {
                return bad("logical_block_size must be a power of 2 between 512 and 2097152");
            }
            if let Some(z) = &s.zones
                && (z.size == 0 || z.capacity == 0 || z.capacity > z.size || z.most_active != 0 && z.most_open > z.most_active)
            {
                return bad("its zones do not agree with each other");
            }
        }
        Ok(())
    }
}

/// The words of `zoned.*`, with the messages that the original has. `bytes` is the size of the disk, if it is known.
pub fn space(options: &Options, bytes: Option<u64>, kept: bool) -> Result<Space, Refused> {
    let number = |name: &str| options.number(name);
    let own = Space::default();
    let block = number("logical_block_size")?.unwrap_or(SECTOR);
    if !block.is_power_of_two() || !(SECTOR..=1 << 21).contains(&block) {
        return Err(Refused::new("parameter logical_block_size must be a power of 2 between 512 and 2097152"));
    }
    let refused = |t: String| Err(Refused::new(t));
    let zones = if options.yes("zoned")?.unwrap_or(false) {
        let size = number("zoned.zone_size")?.filter(|n| *n > 0).unwrap_or(128 << 20);
        let capacity = number("zoned.zone_capacity")?.filter(|n| *n > 0).unwrap_or(size);
        if capacity > size {
            return refused(format!("zone capacity {capacity}B exceeds zone size {size}B"));
        }
        if size < block {
            return refused(format!("zone size {size}B too small, must be at least {block}B"));
        }
        if capacity < block {
            return refused(format!("zone capacity {capacity}B too small, must be at least {block}B"));
        }
        let (active, open) = (options.fitting("zoned.max_active")?.unwrap_or(0), options.fitting("zoned.max_open")?.unwrap_or(0));
        if active != 0 && open > active {
            return refused(format!("max_open_zones ({open}) exceeds max_active_zones ({active})"));
        }
        let more = number("zoned.descr_ext_size")?.unwrap_or(0);
        if !more.is_multiple_of(64) {
            return refused("zone descriptor extension size must be a multiple of 64B".into());
        }
        if more > 255 * 64 {
            return refused("zone descriptor extension size is too large".into());
        }
        // One that is not of whole blocks has the blocks that fit.
        let (size, capacity) = (size / block, capacity / block);
        if let Some(b) = bytes
            && b / block < size
        {
            return refused(format!("insufficient drive capacity, must be at least the size of one zone ({}B)", size * block));
        }
        if bytes.is_some_and(|b| b / block / size > 1 << 16) {
            return refused("there are more than 65536 zones: they have to be larger".into());
        }
        let cross_read = options.yes("zoned.cross_read")?.unwrap_or(false);
        Some(zones::Setup { size, capacity, cross_read, most_active: active, most_open: if open == 0 { active } else { open }, more: (more / 64) as u8, kept })
    } else {
        None
    };
    let id = |name: &str| -> Result<[u8; 16], Refused> {
        let Some(t) = options.text(name) else { return Ok([0; 16]) };
        let hex: String = t.chars().filter(|c| *c != '-').collect();
        match u128::from_str_radix(&hex, 16) {
            Ok(n) if hex.len() == 32 && !hex.starts_with('+') => Ok(n.to_be_bytes()),
            _ => Err(Refused::new(format!("{name}={t}: it has 32 letters from 0 to f"))),
        }
    };
    let grain = number("discard_granularity")?.filter(|n| *n != 0 && *n != 0xffff_ffff).unwrap_or(block.max(4096));
    Ok(Space {
        number: options.fitting("nsid")?.filter(|n| *n != 0).unwrap_or(1),
        block: block.trailing_zeros() as u8,
        eui64: number("eui64")?.unwrap_or(own.eui64),
        nguid: id("nguid")?,
        uuid: id("uuid")?,
        grain: u32::try_from(grain).unwrap_or(4096),
        detached: options.yes("detached")?.unwrap_or(false),
        zones,
    })
}

impl NvmeState {
    fn new(set: &Setup) -> NvmeState {
        NvmeState {
            config: 0,
            status: 0,
            admin: 0,
            admin_subs: 0,
            admin_coms: 0,
            mask: 0,
            next: 0,
            subs: Parts::new((0..=set.queues).map(|_| None).collect()),
            coms: Parts::new((0..=set.queues).map(|_| None).collect()),
            spaces: Parts::new(
                set.spaces
                    .iter()
                    .map(|s| SpaceState { change: 0, bytes: None, read_only: false, look: None, block: s.block, attached: false, formatting: false, changed: false, zones: None, read: (0, 0), written: (0, 0) })
                    .collect(),
            ),
            own: Vec::new(),
            leaving: false,
            coming: false,
            features: Features { over: 343, under: 0, cache: true, atomic: 0, events: 0, date: (0, (Ns(0), false)), host: (0, 0) },
            waits: Vec::new(),
            events: Vec::new(),
            hushed: 0,
            shadows: None,
            more: false,
            from: 0,
        }
    }
    fn orders(&self) -> impl Iterator<Item = &Order> {
        self.subs.iter().flatten().flat_map(|q| &q.flight).chain(&self.own)
    }
}

impl Nvme {
    fn with(&mut self, cx: &mut Cx, call: impl FnOnce(&mut Work<'_, '_, '_>)) {
        let mut writes = Writes::default();
        let mut w = Work { set: &self.setup, s: &mut self.s, cx, writes: &mut writes };
        call(&mut w);
        w.settle();
        writes.done(cx);
    }
}

impl Work<'_, '_, '_> {
    /// The size of a page of the guest.
    fn page(&self) -> u64 {
        PAGE << (self.s.config >> 7 & 0xf)
    }
    fn number(&mut self) -> Ask {
        let n = self.s.next;
        self.s.next = n.wrapping_add(1);
        Ask(n)
    }
    fn look(&mut self, n: usize) {
        let ask = self.number();
        let Some(s) = self.s.spaces.touch(n) else { return };
        s.look = Some(ask);
        let seen = s.change;
        self.cx.ask(ask, Request::Of { drive: n as u8 * 2, what: Box::new(Request::Medium { seen }) });
    }

    /// What is left to say at the end of each call.
    fn settle(&mut self) {
        // With its pin: whether a queue that wants it has something that the guest did not see.
        let waits = |c: &Com| c.vector.is_some_and(|v| v < 32 && self.s.mask >> v & 1 == 0) && c.head != c.tail;
        let high = self.s.coms.iter().flatten().any(waits);
        self.cx.pin(high);
        let at = self.s.more.then(|| self.cx.now());
        self.cx.wake(WORK, at);
    }

    fn read(&mut self, at: u64) -> u32 {
        let s = &*self.s;
        // Two of the capabilities say how long to wait, and that its pages go from 4 to 64 KiB.
        let capabilities = u64::from(self.set.longest) | 1 << 16 | 15 << 24 | 1 << 37 | 1 << 43 | 4 << 52;
        match at {
            0 => capabilities as u32,
            4 => (capabilities >> 32) as u32,
            register::VERSION => 0x0001_0400,
            register::MASK | register::UNMASK => s.mask,
            register::CONFIG => s.config,
            register::STATUS => s.status,
            register::ADMIN => s.admin,
            register::SUBS => s.admin_subs as u32,
            0x2c => (s.admin_subs >> 32) as u32,
            register::COMS => s.admin_coms as u32,
            0x34 => (s.admin_coms >> 32) as u32,
            _ => 0,
        }
    }
    fn write(&mut self, at: u64, value: u32) {
        let s = &mut *self.s;
        let low = |old: u64| old & !0xffff_ffff | u64::from(value & !0xfff);
        let high = |old: u64| old & 0xffff_ffff | u64::from(value) << 32;
        match at {
            register::MASK => s.mask |= value,
            register::UNMASK => s.mask &= !value,
            register::CONFIG => self.configure(value),
            register::ADMIN => s.admin = value & 0x0fff_0fff,
            register::SUBS => s.admin_subs = low(s.admin_subs),
            0x2c => s.admin_subs = high(s.admin_subs),
            register::COMS => s.admin_coms = low(s.admin_coms),
            0x34 => s.admin_coms = high(s.admin_coms),
            register::DOORBELLS.. => self.rung(((at - register::DOORBELLS) / 4) as u32, value),
            _ => {}
        }
    }

    fn configure(&mut self, value: u32) {
        let old = self.s.config;
        let on = |c: u32| c & ON != 0;
        // While it is off all of it may be written; then only what turns it off and what makes it rest.
        self.s.config = if on(old) { old & !(ON | 0xc000) | value & (ON | 0xc000) } else { value & 0x00ff_fff1 };
        if on(old) && !on(value) {
            self.leave();
        } else if !on(old) && on(value) {
            self.s.coming = true;
            self.come();
        }
        let rest = |c: u32| c >> 14 & 3;
        if rest(value) != 0 && rest(old) == 0 {
            self.s.status = self.s.status & !REST | RESTING;
            self.rest();
        } else if rest(value) == 0 && rest(old) != 0 {
            self.s.status &= !REST;
        }
    }
    /// It is turned on, if nothing is left from before and every drive has said what it has.
    fn come(&mut self) {
        if !self.s.coming || self.s.leaving || self.s.spaces.iter().any(|s| s.bytes.is_none() || s.zones.as_ref().is_some_and(|z| z.loading.is_some())) {
            return;
        }
        self.s.coming = false;
        let page = self.page();
        let config = self.s.config;
        let (subs, coms) = ((self.s.admin & 0xfff) + 1, (self.s.admin >> 16) + 1);
        let sets = config >> 4 & 7;
        let bad = |at: u64| !at.is_multiple_of(page);
        if bad(self.s.admin_subs) || bad(self.s.admin_coms) || config >> 7 & 0xf > 4 || !matches!(sets, 0 | 6) || subs < 2 || coms < 2 {
            self.s.status = FATAL;
            return;
        }
        if let Some(q) = self.s.coms.touch(0) {
            *q = Some(Com { at: self.s.admin_coms, size: coms, head: 0, tail: 0, turn: true, vector: Some(0), waits: Vec::new() });
        }
        if let Some(q) = self.s.subs.touch(0) {
            *q = Some(Sub { at: self.s.admin_subs, size: subs, to: 0, head: 0, tail: 0, flight: Vec::new(), leaves: None });
        }
        for (n, set) in self.set.drives() {
            if let Some(s) = self.s.spaces.touch(n) {
                s.attached = !set.detached && (set.zones.is_none() || sets == 6);
            }
        }
        self.s.features.date = (0, (self.cx.now(), false));
        self.s.status = self.s.status & REST | READY;
    }
    /// The guest turns it off. What the drives are doing is waited for, and until then it is still ready.
    fn leave(&mut self) {
        self.s.coming = false;
        for n in 0..self.s.subs.len() {
            if self.s.subs[n].is_some()
                && let Some(q) = self.s.subs.touch(n).and_then(Option::take)
            {
                self.s.own.extend(q.flight.into_iter().map(|o| Order { sub: OWN, left: true, ..o }));
            }
            if self.s.coms[n].is_some()
                && let Some(q) = self.s.coms.touch(n)
            {
                *q = None;
            }
        }
        let s = &mut *self.s;
        (s.mask, s.hushed, s.shadows, s.more) = (0, 0, None, false);
        (s.waits, s.events) = (Vec::new(), Vec::new());
        s.features.events = 0;
        s.leaving = true;
        self.left();
    }
    fn left(&mut self) {
        if self.s.leaving && !self.s.own.iter().any(|o| o.left) {
            self.s.leaving = false;
            self.s.status &= !(READY | FATAL);
            self.come();
        }
    }
    /// The guest turns the computer off: all is made safe, and then it says so.
    fn rest(&mut self) {
        let order = Order::new(OWN, 0, orders::What::Flush);
        let drives = (0..self.s.spaces.len() as u64).map(|n| (n, 0)).collect();
        for n in 0..self.s.spaces.len() {
            if let Some(mut z) = self.zones(n) {
                z.close_all();
            }
        }
        self.begin(Order { ranges: drives, rests: true, ..order });
    }

    /// Something happened that the guest may want to know.
    fn event(&mut self, kind: u8, what: u8, page: u8) {
        if self.s.status & READY != 0 && self.s.events.len() < EVENTS && !self.s.events.contains(&(kind, (what, page))) {
            self.s.events.push((kind, (what, page)));
            self.tell();
        }
    }
    fn tell(&mut self) {
        while let Some(n) = self.s.events.iter().position(|e| self.s.hushed >> e.0 & 1 == 0) {
            if self.s.waits.is_empty() {
                return;
            }
            let cid = self.s.waits.remove(0);
            let (kind, (what, page)) = self.s.events.remove(n);
            self.s.hushed |= 1 << kind;
            self.done(0, cid, code::GOOD, u64::from(kind) | u64::from(what) << 8 | u64::from(page) << 16);
        }
    }
}

impl Function for Nvme {
    const NAME: &'static str = "nvme";
    type Setup = Setup;
    type State = NvmeState;

    const OPTIONS: &'static [Opt] = &[
        Opt { name: "serial", kind: "text", about: "its number, that has to be said" },
        Opt { name: "max_ioqpairs", kind: "number", about: "pairs of queues, besides the first one" },
        Opt { name: "msix_qsize", kind: "number", about: "messages, up to 2048" },
        Opt { name: "mqes", kind: "number", about: "the longest queue, less one" },
        Opt { name: "mdts", kind: "number", about: "4 KiB times 2 to this, at most in a command" },
        Opt { name: "vsl", kind: "number", about: "the same, to verify" },
        Opt { name: "aerl", kind: "number", about: "commands that wait for an event, less one" },
        Opt { name: "dbcs", kind: "yes", about: "the doorbells may be in memory" },
        Opt { name: "use-intel-id", kind: "yes", about: "it says that it is of Intel" },
        Opt { name: "zoned.zasl", kind: "number", about: "the same as mdts, to append to a zone" },
        Opt { name: "zoned.auto_transition", kind: "yes", about: "it closes a zone if there is no place to open another" },
    ];
    fn setup(options: &Options) -> Result<Setup, Refused> {
        let own = Setup::default();
        Ok(Setup {
            serial: options.text("serial").unwrap_or("").into(),
            queues: options.fitting("max_ioqpairs")?.unwrap_or(own.queues),
            vectors: options.fitting("msix_qsize")?.unwrap_or(own.vectors),
            longest: options.fitting("mqes")?.unwrap_or(own.longest),
            most: options.fitting("mdts")?.unwrap_or(own.most),
            most_verify: options.fitting("vsl")?.unwrap_or(own.most_verify),
            most_append: options.fitting("zoned.zasl")?.unwrap_or(own.most_append),
            events: options.fitting("aerl")?.unwrap_or(own.events),
            doorbells: options.yes("dbcs")?.unwrap_or(own.doorbells),
            intel: options.yes("use-intel-id")?.unwrap_or(own.intel),
            makes_room: options.yes("zoned.auto_transition")?.unwrap_or(own.makes_room),
            spaces: Vec::new(),
        })
    }
    fn new(setup: Setup) -> Result<Self, Refused> {
        setup.good()?;
        let s = NvmeState::new(&setup);
        Ok(Nvme { setup, s })
    }
    fn about(&self, _: &Seat) -> About {
        let doorbells = 0x1000 + (u64::from(self.setup.queues) + 1) * 8;
        let table = doorbells.next_multiple_of(PAGE);
        let waits = (table + u64::from(self.setup.vectors) * 16).next_multiple_of(PAGE);
        let size = (waits + u64::from(self.setup.vectors).div_ceil(64) * 8).next_power_of_two();
        let area = Area::new("nvme", table).accepts(Size::One, Size::Eight).works(Size::Four, Size::Four);
        About {
            vendor: if self.setup.intel { 0x8086 } else { 0x1b36 },
            device: if self.setup.intel { 0x5845 } else { 0x10 },
            revision: 2,
            class: 0x01_08_02,
            pin: Some(0),
            express: true,
            bars: vec![Bar { number: 0, wide: Wide::Memory64, size, parts: vec![(0, area)] }],
            caps: vec![
                Cap::Power { at: Some(0x60) },
                Cap::Express { at: Some(0x80), version: 2, resets: true, link: 0 },
                Cap::Msix { at: None, count: self.setup.vectors, table: (0, table as u32), pending: (0, waits as u32) },
            ],
            ..About::default()
        }
    }
    fn state(&mut self) -> &mut NvmeState {
        &mut self.s
    }
    fn check(&self, s: &NvmeState) -> Result<(), Refused> {
        let bad = |why: &str| Err(Refused::new(why));
        let queues = usize::from(self.setup.queues) + 1;
        if s.subs.len() != queues || s.coms.len() != queues || s.spaces.len() != self.setup.spaces.len() {
            return bad("the state is of a controller with other queues or namespaces");
        }
        let longest = u32::from(self.setup.longest).max(4095) + 1;
        let place = |at: u32, size: u32| at < size && (2..=longest).contains(&size);
        for q in s.subs.iter().flatten() {
            if !place(q.head, q.size) || q.tail >= q.size || q.flight.len() > q.size as usize || s.coms.get(usize::from(q.to)).is_none_or(Option::is_none) {
                return bad("a queue of commands is not one that a guest can make");
            }
        }
        for q in s.coms.iter().flatten() {
            if !place(q.head, q.size) || q.tail >= q.size || q.waits.len() > queues * longest as usize || q.vector.is_some_and(|v| v >= self.setup.vectors) {
                return bad("a queue of what ended is not one that a guest can make");
            }
        }
        for (space, set) in s.spaces.iter().zip(&self.setup.spaces) {
            let loaded = space.bytes.is_some();
            let zones = match (&space.zones, &set.zones) {
                (Some(z), Some(set)) => {
                    z.check(set)?;
                    loaded && z.zones.len() as u32 == set.zones(space.bytes.unwrap_or(0) >> space.block)
                }
                (None, Some(_)) => !loaded,
                (None, None) => true,
                _ => false,
            };
            if !zones || !(9..=21).contains(&space.block) || set.zones.is_some() && space.block != set.block || space.bytes.is_some_and(|b| b > 1 << 62) {
                return bad("a namespace is not that of this machine");
            }
        }
        if s.config >> 7 & 0xf > 4 && s.status & READY != 0 || s.waits.len() > usize::from(self.setup.events) + 1 || s.events.len() > EVENTS || s.events.iter().any(|e| e.0 > 7) || s.own.len() > 1 << 20 {
            return bad("the registers do not agree with each other");
        }
        if !s.orders().all(|o| o.good(self.setup.spaces.len())) {
            return bad("something is under way that no guest can ask for");
        }
        Ok(())
    }

    fn resume(&mut self, cx: &mut Cx) {
        self.with(cx, |w| w.ask_again());
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        let looks = self.s.spaces.iter().flat_map(|s| s.look.into_iter().chain(s.zones.iter().flat_map(|z| z.loading.map(|l| l.1).into_iter().chain(z.saving.iter().map(|s| s.ask)))));
        for ask in self.s.orders().filter(|o| o.asked).map(|o| o.ask).chain(looks) {
            cx.forget(ask);
        }
        self.s = NvmeState { next: self.s.next, ..NvmeState::new(&self.setup) };
        self.with(cx, |w| (0..w.s.spaces.len()).for_each(|n| w.look(n)));
    }

    fn read(&mut self, place: Place, _: Size, cx: &mut Cx) -> u64 {
        let mut writes = Writes::default();
        Work { set: &self.setup, s: &mut self.s, cx, writes: &mut writes }.read(place.at).into()
    }
    fn write(&mut self, place: Place, _: Size, value: u64, cx: &mut Cx) {
        self.with(cx, |w| w.write(place.at, value as u32));
    }
    fn due(&mut self, _: u16, cx: &mut Cx) {
        self.with(cx, |w| {
            w.s.more = false;
            w.serve();
        });
    }
    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        self.with(cx, |w| w.answered(ask, answer));
    }
}

/// Whether messages go out, and not the pin.
fn by_message(cx: &mut Cx) -> bool {
    cx.messages() != Messages::Pin
}
