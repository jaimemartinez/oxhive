// Spec: docs/engine-specs/nvme-zoned.md
// Public: NVM Express Zoned Namespace Command Set Specification 1.1, NVM Express, May 2021
//! The zones of a namespace: where each one is written, how many are open, and the file where that is kept beside the disk.
//!
//! **What is kept.** A record has the zones that fit in some pages of 4 KiB, and is twice in the file: a new one is written over the older of the two, and flushed, before anybody is told what it says. A power cut in the middle leaves the
//! other one. So after a cut each zone is as it was in the last thing that the guest was told, or in a later one.
use super::code;
use crate::parts::Parts;
use oxhive_engine_base::{Ask, Refused, choice, state};

choice! {
    /// The numbers are those that a guest sees.
    pub enum Is { Empty = 1, OpenByItself = 2, Open = 3, Closed = 4, ReadOnly = 13, Full = 14, Offline = 15 }
}

state! {
    pub struct Zone: "nvme-zone", version 1 {
        pub is: Is,
        /// Where the next write has to begin, from the beginning of the zone and in blocks.
        pub next: u64,
        /// Up to where it is written, as far as the drive has said.
        pub done: u64,
        /// Writes that have no answer.
        pub flying: u32,
        /// Where the first one that failed began.
        pub broken: Option<u64>,
        /// In the order in which they opened by themselves.
        pub opened: u64,
        /// It is being emptied: until that ends it is not empty.
        pub emptying: bool,
        /// What the guest wrote of it.
        pub more: Vec<u8>,
    }
}
state! {
    /// A record that is on its way to the file.
    pub struct Saving: "nvme-saving", version 1 {
        pub record: u32,
        pub ask: Ask,
        /// It was written, and is being made safe.
        pub flushing: bool,
        pub bytes: Vec<u8>,
    }
}
state! {
    pub struct Record: "nvme-record", version 1 {
        /// How many times it was written. That says also which of the two it is in.
        pub times: u64,
        /// Somebody waits for another one.
        pub again: bool,
        /// Something of it changed after the last one began.
        pub stale: bool,
    }
}
state! {
    pub struct Counts: "nvme-counts", version 1 {
        pub by_itself: u32,
        pub open: u32,
        pub closed: u32,
    }
}
state! {
    pub struct ZonesState: "nvme-zones", version 1 {
        pub zones: Parts<Zone>,
        /// Empty if nothing is kept.
        pub records: Parts<Record>,
        pub saving: Vec<Saving>,
        /// The next one to read, while the machine starts.
        pub loading: Option<(u32, Ask)>,
        opened: u64,
        /// How many of each: open by themselves, open, closed.
        pub counts: Counts,
    }
}

/// What the person said of them, in blocks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setup {
    pub size: u64,
    pub capacity: u64,
    pub cross_read: bool,
    /// 0 is no limit.
    pub most_active: u32,
    pub most_open: u32,
    /// In 64 bytes.
    pub more: u8,
    /// There is a drive where their state is kept.
    pub kept: bool,
}

const PAGE: usize = 4096;
const HEAD: usize = 64;
const EACH: usize = 16;
const MAGIC: &[u8; 8] = b"OXZONES1";

/// Of the file where they are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shape {
    pub zones: u32,
    /// Of each record.
    pub in_each: u32,
    pub record: usize,
}

impl Setup {
    pub fn zones(&self, blocks: u64) -> u32 {
        // The parts of a state are 65536 at most, and `check` of the namespace says so before.
        (blocks / self.size).min(1 << 16) as u32
    }
    pub fn shape(&self, zones: u32) -> Shape {
        let more = usize::from(self.more) * 64;
        let in_each = if more == 0 { (PAGE - HEAD) / EACH } else { 1 };
        Shape { zones, in_each: in_each as u32, record: (HEAD + in_each * (EACH + more)).next_multiple_of(PAGE) }
    }
}
impl Shape {
    pub fn records(&self) -> u32 {
        self.zones.div_ceil(self.in_each)
    }
    /// How long the file is.
    pub fn len(&self) -> u64 {
        u64::from(self.records()) * 2 * self.record as u64
    }
    pub fn is_empty(&self) -> bool {
        self.zones == 0
    }
    /// Where one of the two of a record is.
    pub fn place(&self, record: u32, times: u64) -> u64 {
        (u64::from(record) * 2 + (times & 1)) * self.record as u64
    }
    fn of(&self, record: u32) -> std::ops::Range<usize> {
        let first = record * self.in_each;
        first as usize..(first + self.in_each).min(self.zones) as usize
    }
}

/// FNV of 64 bits, by words: it finds a record of which only a part arrived. Whoever changes the file on purpose can say what they want in it, and it is checked as any other number.
fn sum(bytes: &[u8]) -> u64 {
    bytes.as_chunks::<8>().0.iter().fold(0xcbf2_9ce4_8422_2325, |all: u64, w| (all ^ u64::from_le_bytes(*w)).wrapping_mul(0x100_0000_01b3).rotate_left(29))
}

/// What there is in one of the two places of a record.
#[derive(Debug, PartialEq)]
pub enum Found {
    /// Zeros: nobody wrote there ever.
    Nothing,
    /// It arrived in part.
    Torn,
    /// It is of other zones than these.
    Other,
    Good(u64, Vec<Zone>),
}

fn counts(by_itself: u32, open: u32, closed: u32) -> Counts {
    Counts { by_itself, open, closed }
}
fn fresh() -> Zone {
    Zone { is: Is::Empty, next: 0, done: 0, flying: 0, broken: None, opened: 0, emptying: false, more: Vec::new() }
}

impl Setup {
    fn write(&self, shape: Shape, block: u8, record: u32, times: u64, zones: &[Zone]) -> Vec<u8> {
        let mut b = vec![0; shape.record];
        b[..8].copy_from_slice(MAGIC);
        for (at, n) in [(16, times), (24, u64::from(record)), (32, u64::from(shape.zones)), (40, self.size), (48, self.capacity)] {
            b[at..at + 8].copy_from_slice(&n.to_le_bytes());
        }
        (b[56], b[57]) = (block, self.more);
        let more = usize::from(self.more) * 64;
        for (z, to) in zones.iter().zip(b[HEAD..].chunks_mut(EACH + more)) {
            to[..8].copy_from_slice(&z.done.to_le_bytes());
            to[8] = z.is as u8;
            to[9] = u8::from(z.emptying);
            to[10] = u8::from(!z.more.is_empty());
            to[EACH..EACH + z.more.len()].copy_from_slice(&z.more);
        }
        let s = sum(&b[16..]);
        b[8..16].copy_from_slice(&s.to_le_bytes());
        b
    }
    /// Reads one place of a record. The numbers of the file are of nobody that is believed.
    pub fn read(&self, shape: Shape, block: u8, record: u32, b: &[u8]) -> Found {
        if b.iter().all(|n| *n == 0) {
            return Found::Nothing;
        }
        let word = |at: usize| b.get(at..at + 8).map_or(0, |w| u64::from_le_bytes([w[0], w[1], w[2], w[3], w[4], w[5], w[6], w[7]]));
        if b.len() != shape.record || b[..8] != *MAGIC || word(8) != sum(&b[16..]) {
            return Found::Torn;
        }
        if (word(24), word(32), word(40), word(48), b[56], b[57]) != (u64::from(record), u64::from(shape.zones), self.size, self.capacity, block, self.more) {
            return Found::Other;
        }
        let more = usize::from(self.more) * 64;
        let zones = b[HEAD..].chunks_exact(EACH + more).take(shape.of(record).len()).map(|e| {
            let done = u64::from_le_bytes([e[0], e[1], e[2], e[3], e[4], e[5], e[6], e[7]]).min(self.capacity);
            let has_more = e[10] != 0 && more > 0;
            let is = match e[8] {
                1 if done == 0 && !has_more => Is::Empty,
                14 => Is::Full,
                13 => Is::ReadOnly,
                15 => Is::Offline,
                _ if done == self.capacity => Is::Full,
                // The power went, and with it whoever had it open.
                _ if done == 0 && !has_more => Is::Empty,
                _ => Is::Closed,
            };
            Zone { is, next: done, done, emptying: e[9] != 0, more: if has_more { e[EACH..].to_vec() } else { Vec::new() }, ..fresh() }
        });
        Found::Good(word(16), zones.collect())
    }
    /// The newest of the two. Without any that is whole, `None` if the file is new.
    pub fn newest(&self, shape: Shape, block: u8, record: u32, both: &[u8]) -> Result<Option<(u64, Vec<Zone>)>, &'static str> {
        if both.len() != 2 * shape.record {
            return Err("it is too short");
        }
        let (a, b) = both.split_at(shape.record);
        match (self.read(shape, block, record, a), self.read(shape, block, record, b)) {
            (Found::Other, _) | (_, Found::Other) => Err("it is of other zones: of another size, or of another disk"),
            (Found::Good(n, a), Found::Good(m, b)) => Ok(Some(if n > m { (n, a) } else { (m, b) })),
            (Found::Good(n, z), _) | (_, Found::Good(n, z)) => Ok(Some((n, z))),
            (Found::Nothing, Found::Nothing) => Ok(None),
            // The first one that was ever written did not arrive: nobody was told of it.
            (Found::Nothing, Found::Torn) => Ok(None),
            _ => Err("neither of the two copies of a record is whole"),
        }
    }
}

/// The zones while something is done with them.
pub struct Zones<'a> {
    pub setup: &'a Setup,
    pub s: &'a mut ZonesState,
    /// The controller closes one that opened by itself if there is no place for another.
    pub makes_room: bool,
}

impl ZonesState {
    pub fn new(setup: &Setup, blocks: u64) -> ZonesState {
        let zones = setup.zones(blocks);
        let records = if setup.kept { setup.shape(zones).records() } else { 0 };
        ZonesState {
            zones: Parts::new(vec![fresh(); zones as usize]),
            records: Parts::new(vec![Record { times: 0, again: false, stale: false }; records as usize]),
            saving: Vec::new(),
            loading: None,
            opened: 0,
            counts: counts(0, 0, 0),
        }
    }
    pub fn check(&self, setup: &Setup) -> Result<(), Refused> {
        let shape = setup.shape(self.zones.len() as u32);
        let mut counts = counts(0, 0, 0);
        let good = self.zones.iter().all(|z| {
            match z.is {
                Is::OpenByItself => counts.by_itself += 1,
                Is::Open => counts.open += 1,
                Is::Closed => counts.closed += 1,
                _ => {}
            }
            z.done <= setup.capacity && z.next <= setup.capacity && z.done <= z.next && (z.more.is_empty() || z.more.len() == usize::from(setup.more) * 64)
        });
        let records = if setup.kept { shape.records() as usize } else { 0 };
        let saving = self.saving.len() <= records && self.saving.iter().all(|s| (s.record as usize) < records && s.bytes.len() == shape.record);
        let loads = self.loading.is_none_or(|(r, _)| (r as usize) < records);
        if good && saving && loads && self.records.len() == records && counts == self.counts { Ok(()) } else { Err(Refused::new("the zones of a disk do not agree with each other")) }
    }
}

impl Zones<'_> {
    pub fn shape(&self) -> Shape {
        self.setup.shape(self.s.zones.len() as u32)
    }
    /// Which one a block is of, and how far in it.
    pub fn of(&self, at: u64) -> Option<(u32, u64)> {
        let n = at / self.setup.size;
        (n < self.s.zones.len() as u64).then_some((n as u32, at % self.setup.size))
    }
    pub fn start(&self, zone: u32) -> u64 {
        u64::from(zone) * self.setup.size
    }
    fn count(&mut self, is: Is) -> Option<&mut u32> {
        match is {
            Is::OpenByItself => Some(&mut self.s.counts.by_itself),
            Is::Open => Some(&mut self.s.counts.open),
            Is::Closed => Some(&mut self.s.counts.closed),
            _ => None,
        }
    }
    /// Every change goes by here: the counts, and that its record has to be written.
    pub fn become_(&mut self, zone: u32, is: Is) {
        self.stale(zone);
        let Some(z) = self.s.zones.touch(zone as usize) else { return };
        let old = std::mem::replace(&mut z.is, is);
        if let Some(n) = self.count(old) {
            *n = n.saturating_sub(1);
        }
        if let Some(n) = self.count(is) {
            *n += 1;
        }
    }
    pub fn zone(&mut self, zone: u32) -> Option<&mut Zone> {
        self.stale(zone);
        self.s.zones.touch(zone as usize)
    }

    fn stale(&mut self, zone: u32) {
        if !self.s.records.is_empty() {
            let record = self.record_of(zone) as usize;
            if self.s.records.get(record).is_some_and(|r| !r.stale)
                && let Some(r) = self.s.records.touch(record)
            {
                r.stale = true;
            }
        }
    }

    /// Room for so many more that are active, and that are open.
    fn room(&mut self, active: u32, open: u32) -> Result<(), u16> {
        let Counts { by_itself, open: by_guest, closed } = self.s.counts;
        if self.setup.most_active != 0 && by_itself + by_guest + closed + active > self.setup.most_active {
            return Err(code::TOO_MANY_ACTIVE);
        }
        if self.setup.most_open != 0 && by_itself + by_guest + open > self.setup.most_open {
            let oldest = self.s.zones.iter().enumerate().filter(|(_, z)| z.is == Is::OpenByItself).min_by_key(|(_, z)| z.opened);
            match oldest {
                Some((n, _)) if self.makes_room => self.close(n as u32),
                _ => return Err(code::TOO_MANY_OPEN),
            }
        }
        Ok(())
    }
    pub fn open(&mut self, zone: u32, by_guest: bool) -> Result<(), u16> {
        let Some(z) = self.s.zones.get(zone as usize) else { return Err(code::BEYOND) };
        match z.is {
            Is::Empty => self.room(1, 1)?,
            Is::Closed => self.room(0, 1)?,
            Is::OpenByItself | Is::Open => {}
            is => return Err(why_not(is)),
        }
        if by_guest {
            self.become_(zone, Is::Open);
        } else if matches!(self.s.zones[zone as usize].is, Is::Empty | Is::Closed) {
            self.become_(zone, Is::OpenByItself);
            self.s.opened += 1;
            let opened = self.s.opened;
            if let Some(z) = self.zone(zone) {
                z.opened = opened;
            }
        }
        Ok(())
    }
    /// One with nothing in it is empty again.
    pub fn close(&mut self, zone: u32) {
        let Some(z) = self.s.zones.get(zone as usize) else { return };
        if matches!(z.is, Is::Open | Is::OpenByItself) {
            let nothing = z.next == 0 && z.more.is_empty();
            self.become_(zone, if nothing { Is::Empty } else { Is::Closed });
        }
    }
    pub fn finish(&mut self, zone: u32) -> Result<(), u16> {
        let Some(z) = self.s.zones.get(zone as usize) else { return Err(code::BEYOND) };
        match z.is {
            Is::Empty => self.room(1, 1)?,
            Is::Closed => self.room(0, 1)?,
            Is::Open | Is::OpenByItself | Is::Full => {}
            is => return Err(if matches!(is, Is::Offline) { code::OFFLINE } else { code::WRONG_CHANGE }),
        }
        self.become_(zone, Is::Full);
        Ok(())
    }
    pub fn emptied(&mut self, zone: u32) {
        self.become_(zone, Is::Empty);
        if let Some(z) = self.zone(zone) {
            *z = fresh();
        }
    }

    /// Whether so many blocks may be written there now, and then the place is theirs. `append`: `at` is the beginning of the zone, and the answer is where they go.
    pub fn write(&mut self, at: u64, count: u64, append: bool) -> Result<u64, u16> {
        let (zone, from) = self.of(at).ok_or(code::BEYOND)?;
        let z = &self.s.zones[zone as usize];
        if append && from != 0 {
            return Err(code::FIELD);
        }
        match z.is {
            Is::Empty | Is::OpenByItself | Is::Open | Is::Closed if !z.emptying => {}
            Is::Empty | Is::OpenByItself | Is::Open | Is::Closed => return Err(code::WRONG_WRITE),
            is => return Err(why_not(is)),
        }
        let from = if append { z.next } else { from };
        if from.checked_add(count).is_none_or(|end| end > self.setup.capacity) {
            return Err(code::OVER_THE_EDGE);
        }
        if from != z.next {
            return Err(code::WRONG_WRITE);
        }
        self.open(zone, false)?;
        if let Some(z) = self.zone(zone) {
            z.next += count;
            z.flying += 1;
        }
        Ok(self.start(zone) + from)
    }
    /// The drive answered to one of those.
    pub fn written(&mut self, at: u64, count: u64, well: bool) {
        let Some((zone, from)) = self.of(at) else { return };
        let capacity = self.setup.capacity;
        let Some(z) = self.zone(zone) else { return };
        z.flying = z.flying.saturating_sub(1);
        if well {
            z.done = z.done.max(from + count).min(z.next);
        } else {
            z.broken = Some(z.broken.map_or(from, |b| b.min(from)));
        }
        if z.flying > 0 {
            return;
        }
        let is = z.is;
        match z.broken.take() {
            // Nothing after it is written: the next one begins there.
            Some(broken) if z.done <= broken => z.next = z.done,
            // There is a hole before something that the guest was told that is written.
            Some(_) => {
                z.next = z.done;
                if !matches!(is, Is::Offline) {
                    self.become_(zone, Is::ReadOnly);
                }
                return;
            }
            None => {}
        }
        if self.s.zones[zone as usize].done == capacity && matches!(is, Is::Open | Is::OpenByItself | Is::Closed) {
            self.become_(zone, Is::Full);
        }
    }
    pub fn readable(&self, at: u64, count: u64) -> Result<(), u16> {
        let (first, _) = self.of(at).ok_or(code::BEYOND)?;
        let (last, _) = self.of(at + count - 1).ok_or(code::BEYOND)?;
        if first != last && !self.setup.cross_read {
            return Err(code::OVER_THE_EDGE);
        }
        if self.s.zones[first as usize..=last as usize].iter().any(|z| z.is == Is::Offline) { Err(code::OFFLINE) } else { Ok(()) }
    }

    /// The machine is turned off, or the guest leaves the controller: nobody has anything open.
    pub fn close_all(&mut self) {
        if self.s.counts.by_itself + self.s.counts.open == 0 {
            return;
        }
        (0..self.s.zones.len() as u32).for_each(|n| self.close(n));
    }

    // ---- the file

    pub fn record_of(&self, zone: u32) -> u32 {
        zone / self.shape().in_each
    }
    /// The record with this zone has to be written: which time of it has what there is now. Nothing if nobody keeps it.
    pub fn keep(&mut self, record: u32) -> Option<u64> {
        let busy = self.s.saving.iter().any(|s| s.record == record);
        let r = self.s.records.touch(record as usize)?;
        r.again = true;
        // The one that is on its way has not this.
        Some(r.times + if busy { 2 } else { 1 })
    }
    /// All that is not in the file: which records, and which time of each.
    pub fn keep_all(&mut self) -> Vec<(u32, u64)> {
        let mut all = Vec::new();
        for n in 0..self.s.records.len() as u32 {
            if self.s.records[n as usize].stale {
                all.extend(self.keep(n).map(|t| (n, t)));
            } else if self.s.saving.iter().any(|s| s.record == n) {
                all.push((n, self.s.records[n as usize].times + 1));
            }
        }
        all
    }
    /// The next one that can begin, with where its bytes go.
    pub fn next_to_save(&mut self, block: u8) -> Option<(u32, u64, Vec<u8>)> {
        let record = self.s.records.iter().enumerate().position(|(n, r)| r.again && !self.s.saving.iter().any(|s| s.record as usize == n))? as u32;
        let shape = self.shape();
        let r = self.s.records.touch(record as usize)?;
        (r.again, r.stale) = (false, false);
        let times = r.times + 1;
        let bytes = self.setup.write(shape, block, record, times, self.s.zones.get(shape.of(record))?);
        Some((record, shape.place(record, times), bytes))
    }
    /// It is safe: which time of it that is.
    pub fn saved(&mut self, record: u32) -> u64 {
        self.s.records.touch(record as usize).map_or(0, |r| {
            r.times += 1;
            r.times
        })
    }
    /// What the file says of a record, when the machine starts. If it cannot be believed its zones are not used: they are never given as empty.
    pub fn loaded(&mut self, block: u8, record: u32, both: Option<&[u8]>) {
        let shape = self.shape();
        let found = both.map_or(Err("it cannot be read"), |b| self.setup.newest(shape, block, record, b));
        let range = shape.of(record);
        match found {
            Ok(None) => {}
            Ok(Some((times, zones))) => {
                if let Some(r) = self.s.records.touch(record as usize) {
                    (r.times, r.stale) = (times, false);
                }
                for (n, new) in range.zip(zones) {
                    let is = new.is;
                    self.become_(n as u32, is);
                    if let Some(z) = self.zone(n as u32) {
                        *z = new;
                    }
                }
            }
            Err(_) => range.for_each(|n| self.become_(n as u32, Is::Offline)),
        }
        // It is as the file says, or it cannot be written over what may still be of use to somebody.
        if let Some(r) = self.s.records.touch(record as usize) {
            r.stale = false;
        }
    }
}

fn why_not(is: Is) -> u16 {
    match is {
        Is::Full => code::ZONE_FULL,
        Is::ReadOnly => code::ZONE_READ_ONLY,
        Is::Offline => code::OFFLINE,
        _ => code::WRONG_CHANGE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup(more: u8) -> Setup {
        Setup { size: 16, capacity: 12, cross_read: false, most_active: 3, most_open: 2, more, kept: true }
    }

    /// A record that arrived in part, at any place of it, is not believed, and the other one is.
    #[test]
    fn a_record_that_did_not_arrive_whole() {
        for more in [0, 2] {
            let set = setup(more);
            let mut s = ZonesState::new(&set, 16 * 300);
            let shape = set.shape(300);
            let mut z = Zones { setup: &set, s: &mut s, makes_room: true };
            let mut file = vec![0; shape.len() as usize];
            let store = |z: &mut Zones<'_>, file: &mut Vec<u8>, torn: usize| {
                let (record, at, bytes) = z.next_to_save(9).unwrap();
                let at = at as usize;
                file[at..at + torn].copy_from_slice(&bytes[..torn]);
                z.saved(record);
            };
            let read = |file: &[u8]| set.newest(shape, 9, 0, &file[..2 * shape.record]);
            assert_eq!(read(&file), Ok(None));
            z.write(0, 4, false).unwrap();
            z.written(0, 4, true);
            assert_eq!(z.keep(0), Some(1));
            store(&mut z, &mut file, shape.record);
            assert_eq!(read(&file).unwrap().unwrap().1[0].done, 4);
            z.write(4, 2, false).unwrap();
            z.written(4, 2, true);
            for torn in (0..shape.record).step_by(8) {
                let mut cut = file.clone();
                z.s.records.touch(0).unwrap().times = 1;
                z.keep(0);
                store(&mut z, &mut cut, torn);
                let got = read(&cut).unwrap().unwrap().1[0].done;
                // What is not there may be zeros too, and then it is whole.
                assert!(got == 4 || got == 6 && torn > 72, "{torn}: {got}");
            }
            // Of other zones, or both spoiled: never empty ones.
            let other = Setup { size: 32, ..set.clone() };
            assert!(other.newest(shape, 9, 0, &file[..2 * shape.record]).is_err());
            for n in [0, 1] {
                file[n * shape.record + 70] ^= 1;
            }
            file[20] ^= 1;
            assert!(read(&file).is_err());
            z.loaded(9, 0, Some(&file[..2 * shape.record]));
            assert_eq!(z.s.zones[0].is, Is::Offline);
        }
    }

    #[test]
    fn where_a_write_may_go() {
        let set = setup(0);
        let mut s = ZonesState::new(&set, 16 * 8 + 3);
        assert_eq!(s.zones.len(), 8);
        let mut z = Zones { setup: &set, s: &mut s, makes_room: true };
        assert_eq!(z.write(1, 1, false), Err(code::WRONG_WRITE));
        assert_eq!(z.write(0, 13, false), Err(code::OVER_THE_EDGE));
        // Several under way, in their order.
        assert_eq!((z.write(0, 2, false), z.write(2, 2, false), z.write(0, 2, true)), (Ok(0), Ok(2), Ok(4)));
        z.written(4, 2, true);
        z.written(0, 2, true);
        z.written(2, 2, true);
        assert_eq!((z.s.zones[0].done, z.s.zones[0].next, z.s.counts.clone()), (6, 6, counts(1, 0, 0)));
        // The last ones fail: the next one goes in their place.
        z.write(6, 2, false).unwrap();
        z.write(8, 2, false).unwrap();
        z.written(6, 2, false);
        z.written(8, 2, false);
        assert_eq!((z.s.zones[0].next, z.s.zones[0].is), (6, Is::OpenByItself));
        // One fails and a later one does not: what is written is not lost, and nothing more goes there.
        z.write(6, 2, false).unwrap();
        z.write(8, 2, false).unwrap();
        z.written(6, 2, false);
        z.written(8, 2, true);
        assert_eq!((z.s.zones[0].is, z.s.zones[0].done, z.write(10, 1, false)), (Is::ReadOnly, 10, Err(code::ZONE_READ_ONLY)));
        // Two open, and the oldest is closed for a third one; with three active there is no place for more.
        for n in 1..4 {
            z.write(n * 16, 1, false).unwrap();
        }
        assert_eq!((z.s.zones[1].is, z.s.counts.clone()), (Is::Closed, counts(2, 0, 1)));
        assert_eq!(z.write(4 * 16, 1, false), Err(code::TOO_MANY_ACTIVE));
        z.makes_room = false;
        assert_eq!(z.write(17, 1, false), Err(code::TOO_MANY_OPEN));
        assert_eq!(z.readable(15, 2), Err(code::OVER_THE_EDGE));
        z.close_all();
        assert_eq!(z.s.counts, counts(0, 0, 3));
        z.s.check(&set).unwrap();
    }
}
