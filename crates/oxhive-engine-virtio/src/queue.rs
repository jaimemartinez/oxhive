// Public: Virtual I/O Device (VIRTIO) Version 1.3, OASIS, "Virtqueues", "Split Virtqueues" and "Packed Virtqueues"
//! The queues: where a guest leaves buffers and where it is told that they were used. Both kinds, with indirect tables and with the event index.
//!
//! **What the guest writes is read once.** Each descriptor is copied out of its memory whole, looked at in that copy, and never read again: what the guest changes afterwards changes nothing.
//! [`Chain`] has only addresses that were looked at.
//!
//! **Nothing here has an end that the guest chooses**: a chain has at most [`MOST_PIECES`] pieces, and a queue never gives more chains than places it has until some are given back.
use oxhive_engine_base::{Beyond, Memory, Shared, state};
use std::fmt;
use std::sync::atomic::{Ordering, fence};

/// The most places of a queue, and the most pieces of one chain.
pub const MOST_PLACES: u16 = 1024;
pub const MOST_PIECES: usize = 1024;

const NEXT: u16 = 1;
const WRITE: u16 = 2;
const INDIRECT: u16 = 4;
const AVAIL: u16 = 1 << 7;
const USED: u16 = 1 << 15;

state! {
    /// A queue: where the guest put it, and how far each side is.
    #[derive(Copy, Default)]
    pub struct QueueState: "queue", version 1 {
        pub size: u16,
        pub ready: bool,
        /// The descriptors; what the guest writes besides them, and what we write.
        pub table: u64,
        pub driver: u64,
        pub device: u64,
        /// The next one to take. In a packed queue it is a place, and `turn` its wrap counter.
        next: u16,
        turn: bool,
        /// The next one to give back.
        used: u16,
        used_turn: bool,
        /// How many we have: chains, or descriptors in a packed queue.
        pub(crate) inside: u16,
        /// Requests from before the guest took this queue away that have not ended. Until they do, nothing is taken.
        pub(crate) leaving: u16,
    }
}

/// What both sides agreed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Rules {
    pub packed: bool,
    pub indirect: bool,
    pub event: bool,
    /// The guest is told when the queue is empty, also if it said that it did not want to know. Only of the old interface.
    pub empty: bool,
}

/// What a guest did wrong. The device stops until the guest resets it. The words are those of QEMU, that people look for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fault {
    Table,
    Used,
    Avail,
    Moved { from: u16, to: u16 },
    Head(u16),
    Next(u16),
    Indirect,
    Looped,
    Exceeded,
    Order,
    Empty,
    TooMany,
    Buffer,
    /// The guest took the bus away from the device. It breaks nothing: what was being done is left.
    Bus,
    /// Of the device itself.
    Device(&'static str),
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Fault::Bus => f.write_str("The device may not use the bus"),
            Fault::Table => f.write_str("Cannot map desc"),
            Fault::Used => f.write_str("Cannot map used"),
            Fault::Avail => f.write_str("Cannot map avail"),
            Fault::Moved { from, to } => write!(f, "Guest moved used index from {from} to {to}"),
            Fault::Head(n) => write!(f, "Guest says index {n} is available"),
            Fault::Next(n) => write!(f, "Desc next is {n}"),
            Fault::Indirect => f.write_str("Invalid size for indirect buffer table"),
            Fault::Looped => f.write_str("Looped descriptor"),
            Fault::Exceeded => f.write_str("Virtqueue size exceeded"),
            Fault::Order => f.write_str("Incorrect order for descriptors"),
            Fault::Empty => f.write_str("virtio: zero sized buffers are not allowed"),
            Fault::TooMany => f.write_str("virtio: too many write descriptors in indirect table"),
            Fault::Buffer => f.write_str("virtio: bogus descriptor or out of resources"),
            Fault::Device(what) => f.write_str(what),
        }
    }
}

/// Which chain it is, to give it back.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Tag {
    pub queue: u16,
    pub head: u16,
    /// How many places it takes in a packed queue.
    pub count: u16,
}

/// A buffer of the guest: the pieces that we read, and those that we write. The same one serves for one request after another, so that taking them asks for no memory.
#[derive(Clone, Debug, Default)]
pub struct Chain {
    pub tag: Tag,
    pub out: Vec<(u64, u32)>,
    pub into: Vec<(u64, u32)>,
}

impl Chain {
    fn clear(&mut self) {
        self.out.clear();
        self.into.clear();
    }
    fn add(&mut self, m: &Memory, d: &Descriptor) -> Result<(), Fault> {
        if d.len == 0 {
            return Err(Fault::Empty);
        }
        let write = d.flags & WRITE != 0;
        if self.out.len() + self.into.len() >= MOST_PIECES {
            return Err(if write { Fault::TooMany } else { Fault::Exceeded });
        }
        if !m.inside(d.at, d.len.into(), write) {
            return Err(Fault::Buffer);
        }
        if write {
            self.into.push((d.at, d.len));
        } else if self.into.is_empty() {
            self.out.push((d.at, d.len));
        } else {
            return Err(Fault::Order);
        }
        Ok(())
    }
}

pub fn bytes_of(pieces: &[(u64, u32)]) -> u64 {
    pieces.iter().map(|p| u64::from(p.1)).sum()
}

/// A descriptor, copied out of the memory of the guest.
struct Descriptor {
    at: u64,
    len: u32,
    flags: u16,
    /// In a packed queue, the number of its buffer.
    next: u16,
}

impl Descriptor {
    fn read(m: &Memory, table: u64, n: u32, packed: bool) -> Result<Descriptor, Beyond> {
        let mut b = [0; 16];
        m.read(table.wrapping_add(16 * u64::from(n)), &mut b)?;
        let all = u128::from_le_bytes(b);
        let (one, two) = ((all >> 96) as u16, (all >> 112) as u16);
        let (flags, next) = if packed { (two, one) } else { (one, two) };
        Ok(Descriptor { at: all as u64, len: (all >> 64) as u32, flags, next })
    }
}

/// Whether going from `old` to `new` went over `event`.
fn went_over(event: u16, new: u16, old: u16) -> bool {
    new.wrapping_sub(event).wrapping_sub(1) < new.wrapping_sub(old)
}

impl QueueState {
    /// How many of its places have buffers that the guest has not back yet.
    pub(crate) fn inside(&self) -> u16 {
        self.inside
    }
    pub(crate) fn new(size: u16) -> QueueState {
        QueueState { size, turn: true, used_turn: true, ..QueueState::default() }
    }
    /// Whether that number of places may be. A packed queue may have any.
    pub fn may_be(size: u16, most: u16, packed: bool) -> bool {
        size > 0 && size <= most && (packed || size.is_power_of_two())
    }
    /// Whether nothing here can go wrong with a state that comes from outside.
    pub(crate) fn good(&self, most: u16, packed: bool) -> bool {
        let places = !packed || self.next < self.size.max(1) && self.used < self.size.max(1);
        self.size <= most && self.inside <= self.size && places && (!self.ready || QueueState::may_be(self.size, most, packed))
    }

    /// Before the first one is taken: whether the guest put it in its memory.
    pub(crate) fn there(&self, m: &Memory, rules: Rules) -> Result<(), Fault> {
        let n = u64::from(self.size);
        let event = if rules.event { 2 } else { 0 };
        let (driver, device) = if rules.packed { (4, 4) } else { (4 + 2 * n + event, 4 + 8 * n + event) };
        if !m.inside(self.table, 16 * n, rules.packed) || !self.table.is_multiple_of(16) {
            return Err(Fault::Table);
        }
        if !m.inside(self.driver, driver, false) || !self.driver.is_multiple_of(if rules.packed { 4 } else { 2 }) {
            return Err(Fault::Avail);
        }
        if !m.inside(self.device, device, true) || !self.device.is_multiple_of(4) {
            return Err(Fault::Used);
        }
        Ok(())
    }

    /// For somebody else to serve it. Nothing of it is under way here.
    pub(crate) fn lent(&self, number: u16, rules: Rules) -> Shared {
        let half = |at: u16, turn: bool| u32::from(at) | u32::from(turn) << 15;
        let next = if rules.packed { half(self.next, self.turn) | half(self.used, self.used_turn) << 16 } else { self.next.into() };
        Shared { number, size: self.size, table: self.table, driver: self.driver, device: self.device, next }
    }
    /// It comes back, with all that was taken given back. False if there is no such place, and then nothing changes.
    pub(crate) fn comes_back(&mut self, next: u32, rules: Rules) -> bool {
        let (low, high) = (next as u16, (next >> 16) as u16);
        if !rules.packed {
            if high == 0 {
                (self.next, self.used) = (low, low);
            }
            return high == 0;
        }
        let part = |n: u16| (n & 0x7fff, n >> 15 == 1);
        // What was taken was given back, or some of it would be lost.
        let good = low == high && part(low).0 < self.size;
        if good {
            (self.next, self.turn) = part(low);
            (self.used, self.used_turn) = part(high);
        }
        good
    }

    /// For the guests of the tests: which one it takes next.
    #[cfg(test)]
    pub(crate) fn next(&self) -> (u16, bool) {
        (self.next, self.turn)
    }

    /// The next chain, if there is one.
    #[inline]
    pub(crate) fn take(&mut self, m: &Memory, rules: Rules, chain: &mut Chain) -> Result<bool, Fault> {
        chain.clear();
        if rules.packed { self.take_packed(m, rules, chain) } else { self.take_split(m, rules, chain) }
    }

    fn take_split(&mut self, m: &Memory, rules: Rules, chain: &mut Chain) -> Result<bool, Fault> {
        let given = m.load_u16(self.driver.wrapping_add(2)).map_err(|_| Fault::Avail)?;
        let waiting = given.wrapping_sub(self.next);
        if waiting == 0 {
            return Ok(false);
        }
        if waiting > self.size {
            return Err(Fault::Moved { from: self.next, to: given });
        }
        // We would have more than there are: the same one came twice.
        if self.inside >= self.size {
            return Err(Fault::Exceeded);
        }
        let head = m.load_u16(self.driver.wrapping_add(4 + 2 * u64::from(self.next % self.size))).map_err(|_| Fault::Avail)?;
        if head >= self.size {
            return Err(Fault::Head(head));
        }
        let (mut table, mut places, mut indirect) = (self.table, u32::from(self.size), false);
        let (mut n, mut seen) = (u32::from(head), 0);
        loop {
            if seen == places {
                return Err(Fault::Looped);
            }
            seen += 1;
            let d = Descriptor::read(m, table, n, false).map_err(|_| if indirect { Fault::Indirect } else { Fault::Table })?;
            if d.flags & INDIRECT != 0 {
                // One in another one is not allowed, nor one that goes on after it.
                if indirect || !rules.indirect || d.flags & NEXT != 0 || d.len == 0 || !d.len.is_multiple_of(16) {
                    return Err(Fault::Indirect);
                }
                (table, places, indirect, n, seen) = (d.at, d.len / 16, true, 0, 0);
                continue;
            }
            chain.add(m, &d)?;
            if d.flags & NEXT == 0 {
                break;
            }
            if u32::from(d.next) >= places {
                return Err(Fault::Next(d.next));
            }
            n = d.next.into();
        }
        (chain.tag.head, chain.tag.count) = (head, 1);
        self.next = self.next.wrapping_add(1);
        self.inside += 1;
        Ok(true)
    }

    /// The flags of the place that comes next, if the guest has given it. What it wrote before is seen from here on.
    fn given(&self, m: &Memory) -> Result<Option<u16>, Fault> {
        let flags = m.load_u16(self.table.wrapping_add(16 * u64::from(self.next) + 14)).map_err(|_| Fault::Table)?;
        Ok(((flags & AVAIL != 0) == self.turn && (flags & USED != 0) != self.turn).then_some(flags))
    }

    fn take_packed(&mut self, m: &Memory, rules: Rules, chain: &mut Chain) -> Result<bool, Fault> {
        let Some(first) = self.given(m)? else { return Ok(false) };
        let (mut count, mut n) = (0, self.next);
        let id = loop {
            if count >= self.size - self.inside {
                return Err(Fault::Exceeded);
            }
            let mut d = Descriptor::read(m, self.table, n.into(), true).map_err(|_| Fault::Table)?;
            if count == 0 {
                // Those that said that it was given, and not what they may be now.
                d.flags = first;
            }
            count += 1;
            n = if n + 1 == self.size { 0 } else { n + 1 };
            if d.flags & INDIRECT != 0 {
                if !rules.indirect || count > 1 || d.flags & NEXT != 0 || d.len == 0 || !d.len.is_multiple_of(16) {
                    return Err(Fault::Indirect);
                }
                // All of them count, one after another: `add` puts an end to it.
                for n in 0..d.len / 16 {
                    let inner = Descriptor::read(m, d.at, n, true).map_err(|_| Fault::Indirect)?;
                    if inner.flags & INDIRECT != 0 {
                        return Err(Fault::Indirect);
                    }
                    chain.add(m, &inner)?;
                }
            } else {
                chain.add(m, &d)?;
            }
            if d.flags & NEXT == 0 {
                break d.next;
            }
        };
        (chain.tag.head, chain.tag.count) = (id, count);
        (self.next, self.turn) = self.further(self.next, self.turn, count);
        self.inside += count;
        Ok(true)
    }
    fn further(&self, at: u16, turn: bool, by: u16) -> (u16, bool) {
        // Never more than twice the size, which is at most 1024.
        let to = at + by;
        if to >= self.size { (to - self.size, !turn) } else { (to, turn) }
    }

    /// Nothing more is taken for now: the guest is told from which one on it has to ring. True if one came meanwhile, and then it may not ring for it.
    pub(crate) fn listen(&self, m: &Memory, rules: Rules) -> Result<bool, Fault> {
        match (rules.packed, rules.event) {
            (true, true) => {
                m.store_u16(self.device, self.next | u16::from(self.turn) << 15).map_err(|_| Fault::Used)?;
                self.say(m, 2, 2)?;
            }
            (true, false) => self.say(m, 2, 0)?,
            (false, true) => m.store_u16(self.device.wrapping_add(4 + 8 * u64::from(self.size)), self.next).map_err(|_| Fault::Used)?,
            (false, false) => self.say(m, 0, 0)?,
        }
        // It has to be seen by the guest before we look again; and the guest does the same the other way around.
        fence(Ordering::SeqCst);
        if rules.packed { Ok(self.given(m)?.is_some()) } else { Ok(m.load_u16(self.driver.wrapping_add(2)).map_err(|_| Fault::Avail)? != self.next) }
    }

    /// Nothing more is taken for now, and somebody looks again by itself: the guest is asked not to ring.
    pub(crate) fn hush(&self, m: &Memory, rules: Rules) -> Result<(), Fault> {
        // Split and with an index, it rings only for the one that was said the last time, and that one has come.
        match (rules.packed, rules.event) {
            (true, _) => self.say(m, 2, 1),
            (false, false) => self.say(m, 0, 1),
            (false, true) => Ok(()),
        }
    }
    /// Its flags, only if they are others: the guest looks at them, and each write takes them away from its processor.
    fn say(&self, m: &Memory, at: u64, flags: u16) -> Result<(), Fault> {
        let at = self.device.wrapping_add(at);
        if m.load_u16(at).map_err(|_| Fault::Used)? != flags { m.store_u16(at, flags).map_err(|_| Fault::Used) } else { Ok(()) }
    }

    /// How the queue is once those are given back.
    pub(crate) fn after(&self, rules: Rules, all: &[(Tag, u32)]) -> QueueState {
        let mut q = *self;
        for (tag, _) in all {
            let places = if rules.packed { tag.count.min(q.size) } else { 1 };
            (q.used, q.used_turn) = if rules.packed { q.further(q.used, q.used_turn, places) } else { (q.used.wrapping_add(1), q.used_turn) };
            q.inside = q.inside.saturating_sub(places);
        }
        q
    }
    /// Whether the guest wants to be told that the queue went from here to `after`.
    pub(crate) fn wants(&self, m: &Memory, rules: Rules, after: &QueueState) -> Result<bool, Fault> {
        if !rules.packed {
            if rules.empty && after.inside == 0 {
                return Ok(true);
            }
            if rules.event {
                let event = m.load_u16(self.driver.wrapping_add(4 + 2 * u64::from(self.size.max(1)))).map_err(|_| Fault::Avail)?;
                return Ok(went_over(event, after.used, self.used));
            }
            return Ok(m.load_u16(self.driver).map_err(|_| Fault::Avail)? & 1 == 0);
        }
        match m.load_u16(self.driver.wrapping_add(2)).map_err(|_| Fault::Avail)? & 3 {
            1 => Ok(false),
            2 if rules.event => {
                let event = m.load_u16(self.driver).map_err(|_| Fault::Avail)?;
                let mut place = event & 0x7fff;
                if (event >> 15 != 0) != after.used_turn {
                    place = place.wrapping_sub(self.size);
                }
                Ok(went_over(place, after.used, after.used.wrapping_sub(self.inside.saturating_sub(after.inside))))
            }
            _ => Ok(true),
        }
    }

    /// Gives chains back, with how many bytes were written in each one. The guest sees all of them at once.
    pub(crate) fn give(&mut self, m: &Memory, rules: Rules, all: &[(Tag, u32)]) -> Result<(), Fault> {
        let after = self.after(rules, all);
        let mut first = None;
        for (tag, written) in all {
            if !rules.packed {
                let one = u64::from(tag.head) | u64::from(*written) << 32;
                m.write(self.device.wrapping_add(4 + 8 * u64::from(self.used % self.size.max(1))), &one.to_le_bytes()).map_err(|_| Fault::Used)?;
                self.used = self.used.wrapping_add(1);
                continue;
            }
            let at = self.table.wrapping_add(16 * u64::from(self.used));
            let mut b = [0; 6];
            b[..4].copy_from_slice(&written.to_le_bytes());
            b[4..].copy_from_slice(&tag.head.to_le_bytes());
            m.write(at.wrapping_add(8), &b).map_err(|_| Fault::Table)?;
            let flags = if self.used_turn { AVAIL | USED } else { 0 } | if *written > 0 { WRITE } else { 0 };
            if first.is_none() {
                first = Some((at, flags));
            } else {
                m.store_u16(at.wrapping_add(14), flags).map_err(|_| Fault::Table)?;
            }
            (self.used, self.used_turn) = self.further(self.used, self.used_turn, tag.count.min(self.size));
        }
        if !rules.packed {
            m.store_u16(self.device.wrapping_add(2), after.used).map_err(|_| Fault::Used)?;
        } else if let Some((at, flags)) = first {
            // The guest looks at them in their order, so that with the first one it sees all.
            m.store_u16(at.wrapping_add(14), flags).map_err(|_| Fault::Table)?;
        }
        *self = after;
        // It has to be seen by the guest before we look at what it wants.
        fence(Ordering::SeqCst);
        Ok(())
    }
}
