//! Local engine: an append-only, segmented log. Invariants M1 to M7 are in the README.

use crate::disk::Disk;
use crate::record::{HEAD, Kind, Record};
use crate::{BLOCK, Key};
use std::collections::{BTreeMap, BTreeSet};
use std::{fmt, io};

const HEAD64: u64 = HEAD as u64;
const DATA_SIZE: u64 = (HEAD + BLOCK) as u64;
/// Read size when walking segments.
const CHUNK: usize = 1 << 20;
/// Blocks per write while compacting.
const COMPACT_BATCH: usize = 64;

#[derive(Clone, Copy, Debug)]
pub struct Config {
    /// Size beyond which another segment is started.
    pub segment: u64,
    /// Maximum log size; compacting additionally needs room for the live data.
    pub capacity: u64,
}

impl Default for Config {
    fn default() -> Self {
        Self { segment: 64 << 20, capacity: 10 << 30 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Replica of a new cluster: votes from the start.
    New,
    /// Takes the place of a lost replica: does not vote until rebuilt.
    Replacement,
}

#[derive(Debug)]
pub enum Error {
    /// The directory is not formatted.
    NoFormat,
    AlreadyFormatted,
    /// `Config::capacity` was reached. Nothing was written.
    NoSpace,
    /// The engine is out of service until reopened.
    Down(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NoFormat => write!(f, "the data directory is not formatted"),
            Self::AlreadyFormatted => write!(f, "the directory already holds data; refusing to format it"),
            Self::NoSpace => write!(f, "no space left in the store's allowance"),
            Self::Down(e) => write!(f, "replica out of service: {e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Down(e.to_string())
    }
}

type Result<T, E = Error> = std::result::Result<T, E>;

/// Metadata of a volume. Every field only grows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    pub blocks: u64,
    /// Highest promised epoch and the writer it was promised to.
    pub promised: (u64, u64),
    /// Last epoch whose starting state was received in full.
    pub sealed: u64,
    /// Suspicion level already overcome; below `Engine::suspicion`, it does not vote.
    pub healthy: u64,
}

impl Meta {
    fn merge(&mut self, o: Self) {
        self.blocks = self.blocks.max(o.blocks);
        self.promised = self.promised.max(o.promised);
        self.sealed = self.sealed.max(o.sealed);
        self.healthy = self.healthy.max(o.healthy);
    }
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    key: Key,
    /// Segment and offset, or `None` if the data is known to be missing.
    place: Option<(u64, u64)>,
}

#[derive(Default)]
struct Volume {
    meta: Meta,
    index: BTreeMap<u64, Slot>,
}

impl Volume {
    fn merge(&mut self, block: u64, new: Slot) {
        let old = self.index.entry(block).or_insert(new);
        if new.key > old.key || (new.key == old.key && new.place.is_some()) {
            *old = new;
        }
    }
}

#[derive(Clone, Copy)]
struct Segment {
    salt: u64,
    len: u64,
    /// Fsynced up to here.
    synced: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Absent,
    Good(Key, Vec<u8>),
    /// There was a version `Key`, but this replica no longer holds it intact.
    Lost(Key),
}

pub struct Write<'a> {
    pub block: u64,
    pub key: Key,
    /// `None` records that the data is missing.
    pub data: Option<&'a [u8]>,
}

/// What was found on open.
#[derive(Clone, Debug, Default, serde::Serialize)]
pub struct Report {
    /// Bytes of an unconfirmed batch that were trimmed. Normal after a power cut.
    pub torn_tail: u64,
    /// Damage to data that had already been confirmed.
    pub corruption: Vec<String>,
}

pub struct Scrubbed {
    pub read: u64,
    /// Reached the end; the next call starts over.
    pub wrapped: bool,
}

pub struct Engine {
    disk: Box<dyn Disk>,
    cfg: Config,
    vols: BTreeMap<u64, Volume>,
    segs: BTreeMap<u64, Segment>,
    active: u64,
    suspicion: u64,
    failed: Option<String>,
    /// The log has damage: better to rewrite it while the index still remembers what was there.
    damaged: bool,
    scrub_at: (u64, u64),
    report: Report,
}

fn name(id: u64) -> String {
    format!("seg-{id:020}.log")
}

fn parse_name(n: &str) -> Option<u64> {
    let id = n.strip_prefix("seg-")?.strip_suffix(".log")?.parse().ok()?;
    (name(id) == n).then_some(id)
}

fn segment_ids(disk: &mut dyn Disk) -> io::Result<Vec<u64>> {
    let mut ids: Vec<u64> = disk.list()?.iter().filter_map(|n| parse_name(n)).collect();
    ids.sort_unstable();
    Ok(ids)
}

/// Contents of a segment as found on disk.
struct Scan {
    len: u64,
    head: Option<Record>,
    /// Records with an intact header, and whether their payload is intact too.
    records: Vec<(Record, bool)>,
    /// Offsets where a header was expected but not found.
    unreadable: Vec<u64>,
    synced: u64,
    sealed: bool,
}

impl Scan {
    fn read(disk: &mut dyn Disk, seg: u64) -> io::Result<Self> {
        let file = name(seg);
        let len = disk.len(&file)?;
        let mut s = Self { len, head: None, records: Vec::new(), unreadable: Vec::new(), synced: 0, sealed: false };
        let (mut buf, mut start) = (Vec::new(), 0u64);
        // Returns the range of `buf` holding [off, off + n), which must fit in the file.
        let mut window = |off: u64, n: usize, buf: &mut Vec<u8>| -> io::Result<std::ops::Range<usize>> {
            if off < start || off + n as u64 > start + buf.len() as u64 {
                buf.resize(CHUNK.min((len - off) as usize), 0);
                start = off;
                disk.read(&file, off, buf)?;
            }
            let i = (off - start) as usize;
            Ok(i..i + n)
        };
        let (mut pos, mut salt) = (0, 0);
        while pos < len {
            if pos + HEAD64 > len {
                s.unreadable.push(pos);
                break;
            }
            let r = window(pos, HEAD, &mut buf)?;
            let Some(rec) = Record::decode(&buf[r], salt, seg, pos) else {
                s.unreadable.push(pos);
                if pos == 0 {
                    break; // Without the key nothing else can be read.
                }
                pos += HEAD64;
                continue;
            };
            if rec.kind == Kind::Segment {
                salt = rec.f[0];
                s.head = Some(rec);
            } else {
                let ok = pos + rec.size() <= len && {
                    let r = window(pos, rec.size() as usize, &mut buf)?;
                    Record::payload_ok(&buf[r.start..r.start + HEAD], salt, &buf[r.start + HEAD..r.end])
                };
                s.records.push((rec, ok));
            }
            s.synced = s.synced.max(rec.synced);
            pos += rec.size();
        }
        if len > HEAD64 && len % (2 * HEAD64) == HEAD64 {
            // The length says a mark was written, and that only happens after fsyncing what
            // precedes it. This holds even if the batch and its mark are both damaged.
            s.synced = s.synced.max(len - HEAD64);
        }
        s.sealed = s.records.last().is_some_and(|(r, _)| r.kind == Kind::Seal);
        Ok(s)
    }

    /// First damage past the last known fsync: that is where unconfirmed data starts.
    fn valid_end(&self) -> u64 {
        let bad = self.records.iter().filter(|(_, ok)| !ok).map(|(r, _)| r.off);
        bad.chain(self.unreadable.iter().copied()).filter(|&p| p >= self.synced).min().unwrap_or(self.len)
    }

    fn compact(&self) -> bool {
        self.head.is_some_and(|h| h.f[1] == 1)
    }

    fn prev(&self) -> u64 {
        self.head.map_or(0, |h| h.f[3])
    }

    /// A just-created file that was never used.
    fn unborn(&self) -> bool {
        self.head.is_none() && self.len <= HEAD64
    }
}

/// Segments in use, newest to oldest, and whether the chain is complete.
fn chain(scans: &BTreeMap<u64, Scan>, start: u64) -> (Vec<u64>, bool) {
    let (mut live, mut cur) = (Vec::new(), start);
    while cur != 0 {
        let Some(s) = scans.get(&cur).filter(|s| s.head.is_some()) else { return (live, false) };
        if s.compact() {
            let (older, complete) = chain(scans, s.prev());
            if complete {
                // Everything it copied is still there: the compacted segment may never have settled.
                live.extend(older);
                return (live, true);
            }
            live.push(cur);
            return (live, s.sealed);
        }
        live.push(cur);
        cur = s.prev();
    }
    (live, true)
}

impl Engine {
    pub fn format(mut disk: Box<dyn Disk>, mode: Format) -> Result<()> {
        let ids = segment_ids(&mut *disk)?;
        for &id in &ids {
            if !Scan::read(&mut *disk, id)?.unborn() {
                return Err(Error::AlreadyFormatted);
            }
        }
        for &id in &ids {
            disk.remove(&name(id))?;
        }
        let mut e = Self::empty(disk, Config::default());
        e.suspicion = (mode == Format::Replacement) as u64;
        e.create_segment(ids.last().map_or(1, |i| i + 1), false, 0)?;
        e.disk.sync_dir()?;
        Ok(())
    }

    fn empty(disk: Box<dyn Disk>, cfg: Config) -> Self {
        Self {
            disk,
            cfg,
            vols: BTreeMap::new(),
            segs: BTreeMap::new(),
            active: 0,
            suspicion: 0,
            failed: None,
            damaged: false,
            scrub_at: (0, 0),
            report: Report::default(),
        }
    }

    pub fn open(disk: Box<dyn Disk>, cfg: Config) -> Result<Self> {
        let mut e = Self::empty(disk, cfg);
        let mut scans = BTreeMap::new();
        for id in segment_ids(&mut *e.disk)? {
            scans.insert(id, Scan::read(&mut *e.disk, id)?);
        }
        let max_id = scans.keys().last().copied().unwrap_or(0);
        let mut trash = Vec::new();
        while let Some(last) = scans.last_entry().filter(|s| s.get().unborn()) {
            trash.push(*last.key());
            last.remove();
        }
        if scans.is_empty() {
            return Err(Error::NoFormat);
        }

        let mut problems = Vec::new();
        let mut unknown_loss = false;
        for (id, s) in &scans {
            if s.head.is_none() && *id == *scans.keys().last().expect("not empty") {
                problems.push(format!("the header of segment {id} is unreadable"));
                unknown_loss = true;
            }
            e.suspicion = e.suspicion.max(s.head.map_or(0, |h| h.f[2]));
        }
        let start = scans.iter().rev().find(|(_, s)| s.head.is_some()).map_or(0, |(id, _)| *id);
        let (live, complete) = chain(&scans, start);
        // Before anything is deleted, a compacted segment is always followed by another one.
        let headless = live.first() == Some(&start) && scans[&start].compact();
        if start == 0 || !complete || headless {
            problems.push("a log segment is missing or incomplete".into());
            unknown_loss = true;
        }

        for &id in live.iter().rev() {
            let s = &scans[&id];
            let end = if id == start { s.valid_end() } else { s.len };
            if id != start && !s.sealed {
                problems.push(format!("segment {id} was not sealed"));
                unknown_loss = true;
            }
            if s.unreadable.iter().any(|&p| p < end) {
                problems.push(format!("segment {id} has unreadable records"));
                unknown_loss = true;
            }
            for (r, ok) in s.records.iter().filter(|(r, _)| r.off < end) {
                if !ok {
                    problems.push(format!("block {} of volume {} is damaged in segment {id}", r.f[0], r.vol));
                }
                e.replay(r, *ok);
            }
            let salt = s.head.expect("the chain only holds segments with a header").f[0];
            e.segs.insert(id, Segment { salt, len: end, synced: end });
        }

        // Whatever follows the last known fsync may live only in the cache.
        if live.first() == Some(&start) {
            let s = &scans[&start];
            e.report.torn_tail = s.len - s.valid_end();
            e.settle_tail(start, s)?;
        }
        e.active = max_id;
        trash.extend(scans.keys().filter(|id| !live.contains(id)));
        if unknown_loss {
            // We cannot tell what is missing: this replica stops voting until rebuilt.
            e.suspicion += 1;
            e.rewrite(start)?;
        } else {
            let useless: Vec<u64> = live.iter().copied().filter(|id| scans[id].records.iter().all(|(r, _)| matches!(r.kind, Kind::Mark | Kind::Seal))).collect();
            let prev = live.iter().copied().find(|id| !useless.contains(id)).unwrap_or(0);
            // Only trailing empty segments are removed: those in the middle are links of the chain.
            let tail: Vec<u64> = useless.into_iter().filter(|&id| id > prev).collect();
            e.create_segment(max_id + 1, false, prev)?;
            e.disk.sync_dir()?;
            for id in tail {
                e.segs.remove(&id);
                trash.push(id);
            }
        }
        if !trash.is_empty() {
            for id in trash {
                e.disk.remove(&name(id))?;
            }
            e.disk.sync_dir()?;
        }
        e.report.corruption = problems;
        Ok(e)
    }

    fn replay(&mut self, r: &Record, ok: bool) {
        let [a, b, c, d, h] = r.f;
        match r.kind {
            Kind::Data | Kind::Lost => {
                let place = (ok && r.kind == Kind::Data).then_some((r.seg, r.off));
                let key = Key { epoch: b, version: c };
                self.vols.entry(r.vol).or_default().merge(a, Slot { key, place });
            }
            Kind::Meta => self.vols.entry(r.vol).or_default().meta.merge(Meta { blocks: a, promised: (b, c), sealed: d, healthy: h }),
            Kind::Segment | Kind::Mark | Kind::Seal => {}
        }
    }

    /// Rewrites in place whatever follows the last known fsync, trims what is not valid and
    /// seals the segment. Rewriting the same bytes is harmless even if interrupted.
    fn settle_tail(&mut self, id: u64, s: &Scan) -> Result<()> {
        let (file, end) = (name(id), s.valid_end());
        let mut buf = vec![0; (end - s.synced) as usize];
        self.disk.read(&file, s.synced, &mut buf)?;
        self.disk.write(&file, s.synced, &buf)?;
        self.disk.sync(&file)?;
        if s.len > end {
            self.disk.truncate(&file, end)?;
            self.disk.sync(&file)?;
        }
        if !s.sealed || end < s.len {
            self.active = id;
            self.seal_active()?;
        }
        Ok(())
    }

    // ---- Writing ----

    fn alive(&self) -> Result<()> {
        self.failed.as_ref().map_or(Ok(()), |e| Err(Error::Down(e.clone())))
    }

    /// After a disk error we do not know what was written: the engine is not used any further.
    fn guard<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.alive()?;
        let r = f(self);
        if let Err(Error::Down(e)) = &r {
            self.failed = Some(e.clone());
        }
        r
    }

    fn encode(&self, kind: Kind, vol: u64, f: [u64; 5], payload: &[u8], out: &mut Vec<u8>) {
        let s = &self.segs[&self.active];
        let r = Record { kind, vol, f, synced: s.synced, off: s.len + out.len() as u64, seg: self.active };
        r.encode(s.salt, payload, out);
    }

    /// Appends to the active segment, without fsync.
    fn append(&mut self, buf: &[u8]) -> Result<()> {
        let id = self.active;
        let len = self.segs[&id].len;
        self.disk.write(&name(id), len, buf)?;
        self.active_mut().len += buf.len() as u64;
        Ok(())
    }

    fn sync_active(&mut self) -> Result<()> {
        self.disk.sync(&name(self.active))?;
        let s = self.active_mut();
        s.synced = s.len;
        Ok(())
    }

    fn active_mut(&mut self) -> &mut Segment {
        self.segs.get_mut(&self.active).expect("there is always an active segment")
    }

    /// Requires everything before it to be fsynced already.
    fn seal_active(&mut self) -> Result<()> {
        let mut buf = Vec::new();
        self.encode(Kind::Seal, 0, [0; 5], &[], &mut buf);
        self.append(&buf)?;
        self.sync_active()
    }

    /// Creates the segment and settles its header before it holds anything else, so an
    /// unreadable header in a file with data is always damage. The caller syncs the directory.
    fn create_segment(&mut self, id: u64, compact: bool, prev: u64) -> Result<()> {
        let salt = self.disk.random()?;
        self.disk.create(&name(id))?;
        self.segs.insert(id, Segment { salt, len: 0, synced: 0 });
        self.active = id;
        let mut buf = Vec::new();
        self.encode(Kind::Segment, 0, [salt, compact as u64, self.suspicion, prev, 0], &[], &mut buf);
        self.append(&buf)?;
        self.sync_active()
    }

    fn roll(&mut self) -> Result<()> {
        self.seal_active()?;
        self.create_segment(self.active + 1, false, self.active)?;
        Ok(self.disk.sync_dir()?)
    }

    /// Writes a batch and fsyncs it, then does the same with a mark that vouches for it.
    /// Without the second fsync, damage to the last confirmed batch would look like a torn one
    /// after a power cut. The index only changes at the end.
    fn commit(&mut self, size: u64, fill: impl Fn(&Self, &mut Vec<u8>)) -> Result<u64> {
        let s = self.segs[&self.active];
        if s.len > HEAD64 && s.len + size > self.cfg.segment {
            self.roll()?;
        }
        let start = self.segs[&self.active].len;
        let mut buf = Vec::with_capacity(size as usize + HEAD);
        fill(self, &mut buf);
        if buf.len().is_multiple_of(2 * HEAD) {
            // Batches take an odd number of 128-byte units and marks take one, so the length
            // of the file tells whether it ends in a mark.
            self.encode(Kind::Mark, 0, [0; 5], &[], &mut buf);
        }
        self.append(&buf)?;
        self.sync_active()?;
        buf.clear();
        self.encode(Kind::Mark, 0, [0; 5], &[], &mut buf);
        self.append(&buf)?;
        self.sync_active()?;
        Ok(start)
    }

    /// Stores a batch. Anything already held at the same or a newer version counts as written.
    pub fn write(&mut self, vol: u64, writes: &[Write]) -> Result<()> {
        self.alive()?;
        let mut newest: BTreeMap<u64, &Write> = BTreeMap::new();
        for w in writes {
            let better = |key: Key, has: bool| w.key > key || (w.key == key && !has && w.data.is_some());
            let stored = self.vols.get(&vol).and_then(|v| v.index.get(&w.block));
            if stored.is_none_or(|s| better(s.key, s.place.is_some())) && newest.get(&w.block).is_none_or(|n| better(n.key, n.data.is_some())) {
                newest.insert(w.block, w);
            }
        }
        if newest.is_empty() {
            return Ok(());
        }
        let size: u64 = newest.values().map(|w| if w.data.is_some() { DATA_SIZE } else { HEAD64 }).sum();
        if self.used() + size > self.cfg.capacity {
            // Rewriting everything is only worth it if it frees a sizeable part.
            if self.used() - self.live().min(self.used()) < self.cfg.capacity / 8 {
                return Err(Error::NoSpace);
            }
            self.compact()?;
            if self.used() + size > self.cfg.capacity {
                return Err(Error::NoSpace);
            }
        }
        let mut pos = self.guard(|e| {
            e.commit(size, |e, buf| {
                for w in newest.values() {
                    let kind = if w.data.is_some() { Kind::Data } else { Kind::Lost };
                    e.encode(kind, vol, [w.block, w.key.epoch, w.key.version, 0, 0], w.data.unwrap_or(&[]), buf);
                }
            })
        })?;
        let v = self.vols.entry(vol).or_default();
        for w in newest.values() {
            v.merge(w.block, Slot { key: w.key, place: w.data.map(|_| (self.active, pos)) });
            pos += if w.data.is_some() { DATA_SIZE } else { HEAD64 };
        }
        Ok(())
    }

    /// Stores metadata, merged with what is already there.
    pub fn set_meta(&mut self, vol: u64, meta: Meta) -> Result<()> {
        self.alive()?;
        let mut new = self.meta(vol).unwrap_or_default();
        new.merge(meta);
        if self.meta(vol) == Some(new) {
            return Ok(());
        }
        self.guard(|e| e.commit(HEAD64, |e, buf| e.encode_meta(vol, new, buf)))?;
        self.vols.entry(vol).or_default().meta = new;
        Ok(())
    }

    fn encode_meta(&self, vol: u64, m: Meta, buf: &mut Vec<u8>) {
        self.encode(Kind::Meta, vol, [m.blocks, m.promised.0, m.promised.1, m.sealed, m.healthy], &[], buf);
    }

    // ---- Compaction ----

    /// Copies everything live to a new segment and deletes the rest.
    pub fn compact(&mut self) -> Result<()> {
        self.guard(|e| {
            e.seal_active()?;
            e.rewrite(e.active)
        })
    }

    /// `prev` is the last segment of the log. All of them must be sealed.
    fn rewrite(&mut self, prev: u64) -> Result<()> {
        let old: Vec<u64> = self.segs.keys().copied().collect();
        self.create_segment(self.active + 1, true, prev)?;
        let vols: Vec<(u64, Meta)> = self.vols.iter().map(|(id, v)| (*id, v.meta)).collect();
        for (vol, meta) in vols {
            let mut buf = Vec::new();
            self.encode_meta(vol, meta, &mut buf);
            self.append(&buf)?;
            let blocks: Vec<u64> = self.vols[&vol].index.keys().copied().collect();
            for batch in blocks.chunks(COMPACT_BATCH) {
                let (mut buf, mut slots) = (Vec::new(), Vec::new());
                for &block in batch {
                    let start = self.segs[&self.active].len + buf.len() as u64;
                    let (key, place) = match self.read(vol, block)? {
                        Block::Good(key, data) => {
                            self.encode(Kind::Data, vol, [block, key.epoch, key.version, 0, 0], &data, &mut buf);
                            (key, Some((self.active, start)))
                        }
                        Block::Lost(key) => {
                            self.encode(Kind::Lost, vol, [block, key.epoch, key.version, 0, 0], &[], &mut buf);
                            (key, None)
                        }
                        Block::Absent => continue,
                    };
                    slots.push((block, Slot { key, place }));
                }
                self.append(&buf)?;
                self.vols.get_mut(&vol).expect("exists").index.extend(slots);
            }
        }
        self.sync_active()?;
        self.seal_active()?;
        self.disk.sync_dir()?;
        self.create_segment(self.active + 1, false, self.active)?;
        self.disk.sync_dir()?;
        // From here on, the new segments are definitive.
        for id in old {
            self.disk.remove(&name(id))?;
            self.segs.remove(&id);
        }
        self.disk.sync_dir()?;
        self.damaged = false;
        Ok(())
    }

    /// Compacts if there is damage to set aside or more than half of the log is garbage.
    pub fn maintain(&mut self) -> Result<()> {
        if self.damaged || self.used() > self.live() * 2 + self.cfg.segment { self.compact() } else { self.alive() }
    }

    fn live(&self) -> u64 {
        self.vols.values().map(|v| v.index.len() as u64 * DATA_SIZE).sum()
    }

    // ---- Reading ----

    pub fn read(&mut self, vol: u64, block: u64) -> Result<Block> {
        self.alive()?;
        let Some(slot) = self.vols.get(&vol).and_then(|v| v.index.get(&block)).copied() else { return Ok(Block::Absent) };
        let Some((seg, off)) = slot.place else { return Ok(Block::Lost(slot.key)) };
        let salt = self.segs[&seg].salt;
        let mut buf = vec![0; HEAD + BLOCK];
        // A read error may be transient: do not give the data up at the first one.
        let ok = (0..2).any(|_| self.disk.read(&name(seg), off, &mut buf).is_ok())
            && Record::decode(&buf[..HEAD], salt, seg, off)
                .is_some_and(|r| r.kind == Kind::Data && r.vol == vol && r.f[..3] == [block, slot.key.epoch, slot.key.version])
            && Record::payload_ok(&buf[..HEAD], salt, &buf[HEAD..]);
        if !ok {
            self.damaged = true;
            self.vols.get_mut(&vol).expect("exists").index.insert(block, Slot { place: None, ..slot });
            return Ok(Block::Lost(slot.key));
        }
        buf.drain(..HEAD);
        Ok(Block::Good(slot.key, buf))
    }

    /// Rereads and checks about `budget` bytes of the log, resuming where it left off.
    /// Damaged data is recorded as lost.
    pub fn scrub(&mut self, budget: u64) -> Result<Scrubbed> {
        self.alive()?;
        let mut out = Scrubbed { read: 0, wrapped: false };
        while out.read < budget {
            let (seg, off) = self.scrub_at;
            let Some((&id, &s)) = self.segs.range(seg..).next() else {
                self.scrub_at = (0, 0);
                out.wrapped = true;
                break;
            };
            let off = if id == seg { off } else { 0 };
            if off >= s.synced {
                self.scrub_at = (id + 1, 0);
                continue;
            }
            let mut head = vec![0; HEAD];
            let record = self.disk.read(&name(id), off, &mut head).ok().and_then(|_| Record::decode(&head, s.salt, id, off));
            let ok = record.is_some_and(|r| {
                let mut p = vec![0; r.payload_len()];
                self.disk.read(&name(id), off + HEAD64, &mut p).is_ok() && Record::payload_ok(&head, s.salt, &p)
            });
            out.read += record.map_or(HEAD64, |r| r.size());
            self.scrub_at = (id, off + record.map_or(HEAD64, |r| r.size()));
            if !ok {
                self.damaged = true;
                out.read += self.verify_segment(id)?;
                self.scrub_at = (id + 1, 0);
            }
        }
        Ok(out)
    }

    /// Checks the current blocks of a segment where damage has been seen.
    fn verify_segment(&mut self, id: u64) -> Result<u64> {
        let mut found = Vec::new();
        for (vol, v) in &self.vols {
            found.extend(v.index.iter().filter(|(_, s)| s.place.is_some_and(|p| p.0 == id)).map(|(b, _)| (*vol, *b)));
        }
        for &(vol, block) in &found {
            self.read(vol, block)?;
        }
        Ok(found.len() as u64 * DATA_SIZE)
    }

    // ---- Queries ----

    pub fn meta(&self, vol: u64) -> Option<Meta> {
        self.vols.get(&vol).map(|v| v.meta)
    }

    pub fn volumes(&self) -> impl Iterator<Item = (u64, Meta)> {
        self.vols.iter().map(|(id, v)| (*id, v.meta))
    }

    /// Up to `limit` blocks starting at `from`: number, version and whether the data is intact.
    pub fn inventory(&self, vol: u64, from: u64, limit: usize) -> Vec<(u64, Key, bool)> {
        let index = self.vols.get(&vol).map(|v| &v.index);
        index.into_iter().flat_map(|i| i.range(from..)).take(limit).map(|(b, s)| (*b, s.key, s.place.is_some())).collect()
    }

    pub fn block_count(&self, vol: u64) -> usize {
        self.vols.get(&vol).map_or(0, |v| v.index.len())
    }

    pub fn lost(&self, vol: u64) -> BTreeSet<u64> {
        let index = self.vols.get(&vol).map(|v| &v.index);
        index.into_iter().flatten().filter(|(_, s)| s.place.is_none()).map(|(b, _)| *b).collect()
    }

    /// Suspicion level of this replica. Grows each time something unidentified is lost.
    pub fn suspicion(&self) -> u64 {
        self.suspicion
    }

    pub fn healthy(&self, vol: u64) -> bool {
        self.meta(vol).unwrap_or_default().healthy >= self.suspicion
    }

    pub fn used(&self) -> u64 {
        self.segs.values().map(|s| s.len).sum()
    }

    pub fn segments(&self) -> usize {
        self.segs.len()
    }

    pub fn failure(&self) -> Option<&str> {
        self.failed.as_deref()
    }

    pub fn report(&self) -> &Report {
        &self.report
    }
}
