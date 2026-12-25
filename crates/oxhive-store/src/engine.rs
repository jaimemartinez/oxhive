//! Local engine: an append-only, segmented log. Invariants M1 to M8 are in the README.

use crate::disk::Disk;
use crate::record::{HEAD, Kind, Record};
use crate::{BLOCK, Key};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::{fmt, io};

const HEAD64: u64 = HEAD as u64;
const DATA_SIZE: u64 = (HEAD + BLOCK) as u64;
/// Read size when walking segments.
const CHUNK: usize = 1 << 20;
/// Blocks per write while compacting.
const COMPACT_BATCH: usize = 64;
/// The least that is worth cleaning at once.
const CLEAN_STEP: u64 = 128 << 10;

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

/// `Meta::blocks` of a deleted volume. Its number is never used again.
pub const DROPPED: u64 = u64::MAX;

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
    /// Highest epoch given by whoever decides where machines run. Apart from the ones above.
    pub guard: u64,
}

impl Meta {
    fn merge(&mut self, o: Self) {
        self.blocks = self.blocks.max(o.blocks);
        self.promised = self.promised.max(o.promised);
        self.sealed = self.sealed.max(o.sealed);
        self.healthy = self.healthy.max(o.healthy);
        self.guard = self.guard.max(o.guard);
    }
}

#[derive(Clone, Copy, Debug)]
struct Slot {
    key: Key,
    /// Segment and offset, or `None` if the data is known to be missing.
    place: Option<(u64, u64)>,
    zero: bool,
}

#[derive(Default)]
struct Volume {
    meta: Meta,
    index: BTreeMap<u64, Slot>,
    /// Blocks of the index without data here.
    lost: BTreeSet<u64>,
    /// Blocks that are only zeros.
    zeros: u64,
}

impl Volume {
    fn merge(&mut self, block: u64, new: Slot) {
        if self.index.get(&block).is_none_or(|old| new.key > old.key || (new.key == old.key && new.place.is_some())) {
            self.set(block, new);
        }
    }

    fn set(&mut self, block: u64, new: Slot) {
        let old = self.index.insert(block, new);
        self.zeros = self.zeros + new.zero as u64 - old.is_some_and(|o| o.zero) as u64;
        if new.place.is_none() {
            self.lost.insert(block);
        } else if old.is_some_and(|o| o.place.is_none()) {
            self.lost.remove(&block);
        }
    }

    fn live(&self) -> u64 {
        let small = self.zeros + self.lost.len() as u64;
        (self.index.len() as u64 - small) * DATA_SIZE + small * HEAD64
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
    /// Without data, the block is all zeros.
    Good(Key, Vec<u8>),
    /// There was a version `Key`, but this replica no longer holds it intact.
    Lost(Key),
}

pub struct Write<'a> {
    pub block: u64,
    pub key: Key,
    /// `None` records that the data is missing; an empty slice, that the block is all zeros.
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
    /// Places found damaged.
    pub damaged: u64,
}

pub struct Engine {
    disk: Box<dyn Disk>,
    cfg: Config,
    vols: BTreeMap<u64, Volume>,
    segs: BTreeMap<u64, Segment>,
    active: u64,
    suspicion: u64,
    failed: Option<String>,
    /// Last segment with damage: better to rewrite up to there while the index still remembers
    /// what was in it.
    damaged: Option<u64>,
    /// Up to where the oldest segment has been copied.
    clean_at: (u64, u64),
    /// Free space of the disk when last asked, less what was written since.
    free_left: u64,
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
    /// Bytes after the seal, which is the end whatever follows it.
    beyond: u64,
}

impl Scan {
    fn read(disk: &mut dyn Disk, seg: u64) -> io::Result<Self> {
        let file = name(seg);
        let len = disk.len(&file)?;
        let mut s = Self { len, head: None, records: Vec::new(), unreadable: Vec::new(), synced: 0, sealed: false, beyond: 0 };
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
            if rec.kind == Kind::Seal {
                (s.sealed, s.len, s.beyond) = (true, pos, len - pos);
                return Ok(s);
            }
        }
        if len > HEAD64 && len % (2 * HEAD64) == HEAD64 {
            // The length says a mark was written, and that only happens after fsyncing what
            // precedes it. This holds even if the batch and its mark are both damaged.
            s.synced = s.synced.max(len - HEAD64);
        }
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
/// `tail` is the first one: whatever came before was copied further on and deleted.
fn chain(scans: &BTreeMap<u64, Scan>, start: u64, tail: u64) -> (Vec<u64>, bool) {
    let (mut live, mut cur) = (Vec::new(), start);
    while cur != 0 && cur >= tail {
        let Some(s) = scans.get(&cur).filter(|s| s.head.is_some()) else { return (live, false) };
        if s.compact() {
            let (older, complete) = chain(scans, s.prev(), tail);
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

/// Whether a record is the one that was written there, whole.
fn holds(head: &[u8], data: &[u8], salt: u64, (seg, off): (u64, u64), (vol, block, key): (u64, u64, Key)) -> bool {
    let kind = if data.is_empty() { Kind::Zero } else { Kind::Data };
    Record::decode(head, salt, seg, off).is_some_and(|r| r.kind == kind && r.vol == vol && r.f[..3] == [block, key.epoch, key.version])
        && Record::payload_ok(head, salt, data)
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
            damaged: None,
            clean_at: (0, 0),
            free_left: 0,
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
        // Written only once everything older had been fsynced further on, so it holds even among
        // torn records.
        let tail = scans.values().flat_map(|s| &s.records).filter(|(r, _)| r.kind == Kind::Tail).map(|(r, _)| r.f[0]).max().unwrap_or(0);
        let (live, complete) = chain(&scans, start, tail);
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

        // Whatever follows the last known fsync may live only in the cache. If something unknown is
        // missing nothing is touched: opening may end halfway, and what is wrong has to be seen again
        // the next time. All of it is copied below, to where it already says that this one is suspect.
        if live.first() == Some(&start) {
            let s = &scans[&start];
            e.report.torn_tail = s.len + s.beyond - s.valid_end();
            if !unknown_loss {
                e.settle_tail(start, s)?;
            }
        }
        for v in e.vols.values_mut().filter(|v| v.meta.blocks == DROPPED) {
            *v = Volume { meta: v.meta, ..Volume::default() };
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
        let [a, b, c, d, h, guard] = r.f;
        match r.kind {
            Kind::Data | Kind::Zero | Kind::Lost => {
                let place = (ok && r.kind != Kind::Lost).then_some((r.seg, r.off));
                let key = Key { epoch: b, version: c };
                self.vols.entry(r.vol).or_default().merge(a, Slot { key, place, zero: place.is_some() && r.kind == Kind::Zero });
            }
            Kind::Meta => self.vols.entry(r.vol).or_default().meta.merge(Meta { blocks: a, promised: (b, c), sealed: d, healthy: h, guard }),
            Kind::Segment | Kind::Mark | Kind::Seal | Kind::Tail => {}
        }
    }

    /// Rewrites in place whatever follows the last known fsync, seals the segment there and trims
    /// what is left. Rewriting the same bytes is harmless even if interrupted. The seal goes before
    /// the trim: it says that what precedes it was fsynced, and until it is on disk the only thing
    /// that says so may be the length of the file.
    fn settle_tail(&mut self, id: u64, s: &Scan) -> Result<()> {
        let (file, end) = (name(id), s.valid_end());
        let mut buf = vec![0; (end - s.synced) as usize];
        self.disk.read(&file, s.synced, &mut buf)?;
        self.disk.write(&file, s.synced, &buf)?;
        self.disk.sync(&file)?;
        if !s.sealed || end < s.len {
            self.active = id;
            self.seal_active()?;
        }
        let len = self.segs[&id].len;
        if s.len + s.beyond > len {
            self.disk.truncate(&file, len)?;
            self.disk.sync(&file)?;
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

    fn encode(&self, kind: Kind, vol: u64, f: [u64; 6], payload: &[u8], out: &mut Vec<u8>) {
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
        self.encode(Kind::Seal, 0, [0; 6], &[], &mut buf);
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
        self.encode(Kind::Segment, 0, [salt, compact as u64, self.suspicion, prev, 0, 0], &[], &mut buf);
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
            self.encode(Kind::Mark, 0, [0; 6], &[], &mut buf);
        }
        self.append(&buf)?;
        self.sync_active()?;
        buf.clear();
        self.encode(Kind::Mark, 0, [0; 6], &[], &mut buf);
        self.append(&buf)?;
        self.sync_active()?;
        Ok(start)
    }

    /// Stores a batch. Anything already held at the same or a newer version counts as written.
    pub fn write(&mut self, vol: u64, writes: &[Write]) -> Result<()> {
        self.store(&[], &writes.iter().map(|w| (vol, w)).collect::<Vec<_>>())
    }

    /// Stores metadata, merged with what is already there.
    pub fn set_meta(&mut self, vol: u64, meta: Meta) -> Result<()> {
        self.store(&[(vol, meta)], &[])
    }

    /// Costs what confirming anything costs, and changes nothing.
    pub fn rehearse(&mut self, vol: u64) -> Result<()> {
        self.alive()?;
        let Some(m) = self.meta(vol) else { return Ok(()) };
        self.make_room(HEAD64, false)?;
        self.guard(|e| e.commit(HEAD64, |e, buf| e.encode_meta(vol, m, buf))).map(drop)
    }

    /// Forgets the contents of a volume for ever.
    pub fn drop_volume(&mut self, vol: u64) -> Result<()> {
        self.set_meta(vol, Meta { blocks: DROPPED, ..Meta::default() })
    }

    /// Metadata and blocks of any volumes, all with the same two fsyncs.
    pub fn store(&mut self, metas: &[(u64, Meta)], writes: &[(u64, &Write)]) -> Result<()> {
        self.alive()?;
        let mut new: BTreeMap<u64, Meta> = BTreeMap::new();
        for (vol, m) in metas {
            new.entry(*vol).or_insert_with(|| self.meta(*vol).unwrap_or_default()).merge(*m);
        }
        new.retain(|vol, m| self.meta(*vol) != Some(*m));
        let mut newest: BTreeMap<(u64, u64), &Write> = BTreeMap::new();
        for (vol, w) in writes {
            let better = |key: Key, has: bool| w.key > key || (w.key == key && !has && w.data.is_some());
            let stored = self.vols.get(vol).and_then(|v| v.index.get(&w.block));
            if self.meta(*vol).is_none_or(|m| m.blocks != DROPPED)
                && stored.is_none_or(|s| better(s.key, s.place.is_some()))
                && newest.get(&(*vol, w.block)).is_none_or(|n| better(n.key, n.data.is_some()))
            {
                newest.insert((*vol, w.block), w);
            }
        }
        if newest.is_empty() && new.is_empty() {
            return Ok(());
        }
        let size_of = |w: &Write| if w.data.is_some_and(|d| !d.is_empty()) { DATA_SIZE } else { HEAD64 };
        let size = newest.values().map(|w| size_of(w)).sum::<u64>() + new.len() as u64 * HEAD64;
        if !newest.is_empty() {
            // Zeros free more than they take, so they may use part of the reserve.
            let frees = newest.values().all(|w| w.data.is_some_and(<[u8]>::is_empty));
            self.make_room(size, frees)?;
        }
        let mut pos = self.guard(|e| {
            e.commit(size, |e, buf| {
                new.iter().for_each(|(vol, m)| e.encode_meta(*vol, *m, buf));
                for ((vol, _), w) in &newest {
                    e.encode_block(*vol, w.block, w.key, w.data, buf);
                }
            })
        })? + new.len() as u64 * HEAD64;
        for (vol, meta) in new {
            let v = self.vols.entry(vol).or_default();
            v.meta = meta;
            if meta.blocks == DROPPED {
                *v = Volume { meta, ..Volume::default() };
            }
        }
        for ((vol, block), w) in &newest {
            let place = w.data.map(|_| (self.active, pos));
            self.vols.entry(*vol).or_default().merge(*block, Slot { key: w.key, place, zero: w.data.is_some_and(<[u8]>::is_empty) });
            pos += size_of(w);
        }
        Ok(())
    }

    /// Space that writes never use, so there is always some to clean with.
    fn reserve(&self) -> u64 {
        (self.cfg.segment * 2).min(self.cfg.capacity / 4)
    }

    /// Makes sure that `size` more bytes fit, cleaning if it is worth it.
    fn make_room(&mut self, size: u64, frees: bool) -> Result<()> {
        let limit = self.cfg.capacity - if frees { self.reserve() / 2 } else { self.reserve() };
        // Whether the disk itself has room, which is asked only now and then.
        let fits = |e: &mut Self| {
            let need = size + e.cfg.segment * if frees { 1 } else { 2 };
            if e.free_left < need {
                e.free_left = e.disk.free();
            }
            e.free_left >= need && e.used() + size <= limit
        };
        // A whole turn frees all that can be freed.
        let mut turn = self.used() + self.cfg.segment;
        while !fits(self) {
            if self.used().saturating_sub(self.live()) <= self.cfg.capacity / 16 || turn == 0 {
                return Err(Error::NoSpace);
            }
            turn = turn.saturating_sub(self.clean(CHUNK as u64)?.max(1));
        }
        self.free_left -= size;
        Ok(())
    }

    fn encode_meta(&self, vol: u64, m: Meta, buf: &mut Vec<u8>) {
        self.encode(Kind::Meta, vol, [m.blocks, m.promised.0, m.promised.1, m.sealed, m.healthy, m.guard], &[], buf);
    }

    fn encode_block(&self, vol: u64, block: u64, key: Key, data: Option<&[u8]>, buf: &mut Vec<u8>) {
        let kind = match data {
            None => Kind::Lost,
            Some([]) => Kind::Zero,
            Some(_) => Kind::Data,
        };
        self.encode(kind, vol, [block, key.epoch, key.version, 0, 0, 0], data.unwrap_or(&[]), buf);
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
                            self.encode_block(vol, block, key, Some(&data), &mut buf);
                            (key, Some((self.active, start)))
                        }
                        Block::Lost(key) => {
                            self.encode_block(vol, block, key, None, &mut buf);
                            (key, None)
                        }
                        Block::Absent => continue,
                    };
                    slots.push((block, Slot { key, place, zero: self.vols[&vol].index[&block].zero }));
                }
                self.append(&buf)?;
                let v = self.vols.get_mut(&vol).expect("exists");
                slots.into_iter().for_each(|(b, s)| v.set(b, s));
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
        self.damaged = None;
        Ok(())
    }

    /// Copies what is still in use of the oldest segment to the end of the log, some `budget`
    /// bytes at a time, and deletes it when nothing is left. Returns the bytes gone through.
    pub fn clean(&mut self, budget: u64) -> Result<u64> {
        self.guard(|e| e.clean_some(budget))
    }

    fn clean_some(&mut self, budget: u64) -> Result<u64> {
        let (&id, &s) = self.segs.first_key_value().expect("there is always an active segment");
        if id == self.active {
            return self.roll().map(|()| 0);
        }
        let start = if self.clean_at.0 == id { self.clean_at.1 } else { 0 };
        let mut buf = vec![0; budget.max(DATA_SIZE).min(s.len - start) as usize];
        let whole = self.disk.read(&name(id), start, &mut buf).is_ok();
        let (mut at, mut found, mut bad) = (0, Vec::new(), !whole);
        while whole && at + HEAD <= buf.len() {
            let off = start + at as u64;
            let Some(r) = Record::decode(&buf[at..at + HEAD], s.salt, id, off) else {
                bad = true;
                at += HEAD;
                continue;
            };
            let end = at + r.size() as usize;
            if end > buf.len() {
                break;
            }
            let slot = self.vols.get(&r.vol).and_then(|v| v.index.get(&r.f[0])).copied();
            if let Some(slot) = slot.filter(|x| matches!(r.kind, Kind::Data | Kind::Zero) && x.place == Some((id, off))) {
                let ok = Record::payload_ok(&buf[at..at + HEAD], s.salt, &buf[at + HEAD..end]);
                bad |= !ok;
                if ok {
                    found.push((r.vol, r.f[0], slot, Some(at + HEAD..end)));
                }
            }
            at = end;
        }
        // Something that does not even fit in what is left of the segment is damage.
        let next = if whole && at > 0 { start + at as u64 } else { start + buf.len() as u64 };
        bad |= at == 0 && !buf.is_empty();
        self.save_from(&found, &buf)?;
        if bad {
            self.damaged = self.damaged.max(Some(id));
            // The index knows what should have been there. Reading it again tells good from lost.
            for (vol, block) in self.blocks_in(id) {
                let slot = self.vols[&vol].index[&block];
                if !slot.place.is_some_and(|p| (start..next).contains(&p.1)) {
                    continue;
                }
                match self.read(vol, block)? {
                    Block::Good(_, data) => self.save_from(&[(vol, block, slot, Some(0..data.len()))], &data)?,
                    _ => self.save_from(&[(vol, block, slot, None)], &[])?,
                }
            }
        }
        self.clean_at = (id, next);
        if next < s.len {
            return Ok(next - start);
        }
        // Whatever else is not in newer records is written again, and only then is it given up.
        let first = *self.segs.keys().nth(1).expect("the active one is another");
        let metas: Vec<(u64, Meta)> = self.vols.iter().map(|(id, v)| (*id, v.meta)).collect();
        let lost: Vec<(u64, u64, Key)> = self.vols.iter().flat_map(|(id, v)| v.lost.iter().map(|b| (*id, *b, v.index[b].key))).collect();
        self.commit((metas.len() + lost.len()) as u64 * HEAD64, |e, buf| {
            metas.iter().for_each(|(vol, m)| e.encode_meta(*vol, *m, buf));
            lost.iter().for_each(|(vol, b, key)| e.encode_block(*vol, *b, *key, None, buf));
        })?;
        self.commit(HEAD64, |e, buf| e.encode(Kind::Tail, 0, [first, 0, 0, 0, 0, 0], &[], buf))?;
        self.disk.remove(&name(id))?;
        self.disk.sync_dir()?;
        self.segs.remove(&id);
        self.damaged = self.damaged.filter(|d| *d > id);
        self.free_left = 0;
        Ok(next - start)
    }

    /// Writes blocks at the end of the log with the version they have. Without a range of `data`,
    /// as lost.
    fn save_from(&mut self, found: &[(u64, u64, Slot, Option<Range<usize>>)], data: &[u8]) -> Result<()> {
        let size = |d: &Option<Range<usize>>| HEAD64 + d.as_ref().map_or(0, |r| r.len() as u64);
        for batch in found.chunks(COMPACT_BATCH * 4) {
            let mut pos = self.commit(batch.iter().map(|f| size(&f.3)).sum(), |e, buf| {
                batch.iter().for_each(|(vol, block, slot, d)| e.encode_block(*vol, *block, slot.key, d.clone().map(|r| &data[r]), buf));
            })?;
            for (vol, block, slot, d) in batch {
                let place = d.as_ref().map(|_| (self.active, pos));
                self.vols.get_mut(vol).expect("exists").set(*block, Slot { place, zero: slot.zero && place.is_some(), ..*slot });
                pos += size(d);
            }
        }
        Ok(())
    }

    /// Whether there is enough garbage, or damage, to be worth cleaning.
    pub fn untidy(&self) -> bool {
        self.damaged.is_some() || self.used() > self.live() * 2 + self.cfg.segment
    }

    /// Goes on cleaning if it is worth it, in proportion to what was `written`.
    pub fn maintain(&mut self, written: u64) -> Result<()> {
        if self.untidy() { self.clean((written * 4).max(CLEAN_STEP)).map(|_| ()) } else { self.alive() }
    }

    fn live(&self) -> u64 {
        self.vols.values().map(Volume::live).sum()
    }

    // ---- Reading ----

    pub fn read(&mut self, vol: u64, block: u64) -> Result<Block> {
        self.alive()?;
        let Some(slot) = self.vols.get(&vol).and_then(|v| v.index.get(&block)).copied() else { return Ok(Block::Absent) };
        let Some((seg, off)) = slot.place else { return Ok(Block::Lost(slot.key)) };
        let salt = self.segs[&seg].salt;
        let mut buf = vec![0; if slot.zero { HEAD } else { HEAD + BLOCK }];
        // A read error may be transient: do not give the data up at the first one.
        let ok = (0..2).any(|_| self.disk.read(&name(seg), off, &mut buf).is_ok())
            && holds(&buf[..HEAD], &buf[HEAD..], salt, (seg, off), (vol, block, slot.key));
        if !ok {
            self.damaged = self.damaged.max(Some(seg));
            self.vols.get_mut(&vol).expect("exists").set(block, Slot { place: None, zero: false, ..slot });
            return Ok(Block::Lost(slot.key));
        }
        buf.drain(..HEAD);
        Ok(Block::Good(slot.key, buf))
    }

    /// Like `read` for each of them, with one access to the drive for those that are together in it.
    pub fn read_many(&mut self, vol: u64, blocks: &[u64]) -> Result<Vec<Block>> {
        self.alive()?;
        let place = |e: &Self, b: &u64| {
            let slot = e.vols.get(&vol)?.index.get(b)?;
            Some((slot.place?, slot.key, if slot.zero { HEAD } else { HEAD + BLOCK }))
        };
        let (mut out, mut buf) = (Vec::with_capacity(blocks.len()), Vec::new());
        while out.len() < blocks.len() {
            let left = &blocks[out.len()..];
            let mut run: Vec<((u64, u64), Key, usize)> = Vec::new();
            let mut len = 0;
            while let Some(((seg, off), key, size)) = left.get(run.len()).and_then(|b| place(self, b)) {
                if let Some(((s, o), ..)) = run.first()
                    && (seg != *s || off != *o + len as u64 || len + size > CHUNK)
                {
                    break;
                }
                run.push(((seg, off), key, size));
                len += size;
            }
            if run.len() < 2 {
                out.push(self.read(vol, left[0])?);
                continue;
            }
            let (seg, start) = run[0].0;
            let salt = self.segs[&seg].salt;
            buf.resize(len, 0);
            let there = self.disk.read(&name(seg), start, &mut buf).is_ok();
            for (((_, off), key, size), b) in run.into_iter().zip(left) {
                let at = (off - start) as usize;
                let (head, data) = buf[at..at + size].split_at(HEAD);
                let good = there && holds(head, data, salt, (seg, off), (vol, *b, key));
                // What is wrong is looked at again by itself, and that is where it is given up.
                out.push(if good { Block::Good(key, data.to_vec()) } else { self.read(vol, *b)? });
            }
        }
        Ok(out)
    }

    /// Rereads and checks about `budget` bytes of the log, resuming where it left off.
    /// Damaged data is recorded as lost.
    pub fn scrub(&mut self, budget: u64) -> Result<Scrubbed> {
        self.alive()?;
        let mut out = Scrubbed { read: 0, wrapped: false, damaged: 0 };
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
                out.damaged += 1;
                self.damaged = self.damaged.max(Some(id));
                out.read += self.verify_segment(id)?;
                self.scrub_at = (id + 1, 0);
            }
        }
        Ok(out)
    }

    /// Checks the current blocks of a segment where damage has been seen.
    fn verify_segment(&mut self, id: u64) -> Result<u64> {
        let found = self.blocks_in(id);
        for &(vol, block) in &found {
            self.read(vol, block)?;
        }
        Ok(found.len() as u64 * DATA_SIZE)
    }

    fn blocks_in(&self, id: u64) -> Vec<(u64, u64)> {
        let here = |s: &Slot| s.place.is_some_and(|p| p.0 == id);
        self.vols.iter().flat_map(|(vol, v)| v.index.iter().filter(|(_, s)| here(s)).map(|(b, _)| (*vol, *b))).collect()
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

    pub fn lost(&self, vol: u64) -> impl Iterator<Item = u64> {
        self.vols.get(&vol).into_iter().flat_map(|v| v.lost.iter().copied())
    }

    /// What the current contents of a volume take up.
    pub fn stored(&self, vol: u64) -> u64 {
        self.vols.get(&vol).map_or(0, Volume::live)
    }

    /// Room for writes, now or after cleaning, and in all.
    pub fn space(&self) -> (u64, u64) {
        let limit = self.cfg.capacity - self.reserve();
        (limit.saturating_sub(self.live()), limit)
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
