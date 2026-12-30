//! Local engine: an append-only, segmented log. Invariants M1 to M8 are in the README.

use crate::disk::{Disk, Files};
use crate::record::{HEAD, Kind, Record, sums};
use crate::{BLOCK, Key};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::{fmt, io};

const HEAD64: u64 = HEAD as u64;
const DATA_SIZE: u64 = (HEAD + BLOCK) as u64;
/// Read size when walking segments.
const CHUNK: usize = 1 << 20;
/// Blocks per write while compacting.
const COMPACT_BATCH: usize = 64;
/// Says how far the log is confirmed, apart from the log: see `vouch`.
const MARKS: &str = "marks";
/// Its two copies are here and at twice this, so that no sector of a drive has both.
const MARK_AT: u64 = 4096;
/// Number of the last one written there when a folder is created.
const CREATED: u64 = 2;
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
    /// It is from before `MARKS`, when nothing used this yet. Nothing in it is touched.
    Before,
    /// `Config::capacity` was reached. Nothing was written.
    NoSpace,
    /// The engine is out of service until reopened.
    Down(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Self::NoFormat => write!(f, "the data directory is not formatted"),
            Self::Before => write!(f, "the data directory was written by an experimental version, from before replicated disks could be used, and this one cannot read it; nothing in it has been changed"),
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

/// What is stored and where. Only the engine changes it, and never while it waits for the drive, so whoever reads with a
/// `View` does not wait for what is being written. The thread of the engine may read it twice at once: nobody else writes.
#[derive(Default)]
struct Known {
    vols: BTreeMap<u64, Volume>,
    /// Key of each segment.
    salts: BTreeMap<u64, u64>,
    /// As in `Engine::failed`.
    down: bool,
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
    known: Arc<RwLock<Known>>,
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
    /// The newest segment when this look at everything began, where it ends.
    scrub_end: Option<u64>,
    /// Whole looks, and damaged places found, whoever asked for them.
    looks: (u64, u64),
    report: Report,
    /// Number of the last one written in `MARKS`.
    vouched: u64,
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

    /// Nothing was ever written in it.
    fn idle(&self) -> bool {
        self.records.iter().all(|(r, _)| matches!(r.kind, Kind::Mark | Kind::Seal))
    }

    fn prev(&self) -> u64 {
        self.head.map_or(0, |h| h.f[3])
    }

    /// A just-created file that was never used.
    fn unborn(&self) -> bool {
        self.head.is_none() && self.len <= HEAD64
    }
}

/// What `MARKS` says.
struct Vouched {
    /// The newest one that can be read, and up to where that segment was confirmed.
    last: u64,
    seg: u64,
    synced: u64,
    /// How many of the two cannot be read.
    bad: usize,
    /// The file is not as long as it should be.
    short: bool,
}

impl Vouched {
    /// `None` if there is no such file.
    fn read(disk: &mut dyn Disk) -> io::Result<Option<Self>> {
        if !disk.list()?.iter().any(|n| n == MARKS) {
            return Ok(None);
        }
        let len = disk.len(MARKS)?;
        let mut v = Self { last: 0, seg: 0, synced: 0, bad: 0, short: len < 3 * MARK_AT };
        for at in [MARK_AT, MARK_AT * 2] {
            let mut head = [0; HEAD];
            if at + HEAD64 <= len {
                disk.read(MARKS, at, &mut head)?;
            }
            match Record::decode(&head, 0, 0, at) {
                Some(r) if r.f[0] > v.last => (v.last, v.seg, v.synced) = (r.f[0], r.f[1], r.f[2]),
                Some(_) => {}
                None => v.bad += 1,
            }
        }
        Ok(Some(v))
    }
}

/// Segments in use, newest to oldest, and whether the chain is complete.
/// `tail` is the first one: whatever came before was copied further on and deleted.
fn chain(scans: &BTreeMap<u64, Scan>, start: u64, tail: u64) -> (Vec<u64>, bool) {
    let (mut live, mut cur, mut used) = (Vec::new(), start, false);
    while cur != 0 && cur >= tail {
        let Some(s) = scans.get(&cur).filter(|s| s.head.is_some()) else { return (live, false) };
        // Nothing is written after a copy until it has settled. From then on it is a link like any other, even
        // if all that it copied is back because the system never got to delete it.
        if s.compact() && !used {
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
        if s.compact() {
            return (live, s.sealed);
        }
        used |= !s.idle();
        cur = s.prev();
    }
    (live, true)
}

/// Whether a record is the one that was written there, whole.
fn holds(head: &[u8], data: &[u8], salt: u64, (seg, off): (u64, u64), (vol, block, key): (u64, u64, Key)) -> bool {
    names(head, data, salt, (seg, off), (vol, block, key)) && Record::payload_ok(head, salt, data)
}

/// The same without the data itself, which is still to be checked.
fn names(head: &[u8], data: &[u8], salt: u64, (seg, off): (u64, u64), (vol, block, key): (u64, u64, Key)) -> bool {
    let kind = if data.is_empty() { Kind::Zero } else { Kind::Data };
    Record::decode(head, salt, seg, off).is_some_and(|r| r.kind == kind && r.vol == vol && r.f[..3] == [block, key.epoch, key.version])
}

impl Engine {
    pub fn format(mut disk: Box<dyn Disk>, mode: Format) -> Result<()> {
        let (ids, marks) = (segment_ids(&mut *disk)?, Vouched::read(&mut *disk)?);
        // What was created and never opened, whole or halfway, is made again. Anything else may have been in
        // use, also if there is no log left.
        let created = marks.as_ref().is_some_and(|m| (1..=CREATED).contains(&m.last) && m.seg == 0);
        let mut used = marks.is_some_and(|m| m.last > CREATED);
        for &id in &ids {
            let s = Scan::read(&mut *disk, id)?;
            let blank = s.records.is_empty() && s.unreadable.is_empty() && s.head.is_some_and(|h| h.f[2] == (mode == Format::Replacement) as u64);
            used |= !s.unborn() && !(created && blank);
        }
        if used {
            return Err(Error::AlreadyFormatted);
        }
        for &id in &ids {
            disk.remove(&name(id))?;
        }
        // Without this a power cut could bring them back with no `MARKS`, as if that had been lost.
        disk.sync_dir()?;
        let mut e = Self::empty(disk, Config::default());
        e.suspicion = (mode == Format::Replacement) as u64;
        e.create_marks()?;
        e.vouch_twice(0, 0)?;
        e.create_segment(ids.last().map_or(1, |i| i + 1), false, 0)?;
        e.disk.sync_dir()?;
        Ok(())
    }

    fn empty(disk: Box<dyn Disk>, cfg: Config) -> Self {
        Self {
            disk,
            cfg,
            known: Arc::default(),
            segs: BTreeMap::new(),
            active: 0,
            suspicion: 0,
            failed: None,
            damaged: None,
            clean_at: (0, 0),
            free_left: 0,
            scrub_at: (0, 0),
            scrub_end: None,
            looks: (0, 0),
            report: Report::default(),
            vouched: 0,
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
        let marks = Vouched::read(&mut *e.disk)?;
        e.vouched = marks.as_ref().map_or(0, |m| m.last);
        // Every segment says that there is such a file: one that is missing has been lost.
        if scans.get(&start).and_then(|s| s.head).is_some_and(|h| h.f[4] == 0) {
            return Err(Error::Before);
        }
        if let Some(s) = scans.get_mut(&start) {
            let wrong = match &marks {
                None => Some("the file that says what was confirmed is missing"),
                Some(m) if m.bad == 2 => Some("what says how much was confirmed is unreadable"),
                Some(m) if m.seg > start || (m.seg == start && m.synced > s.len) => Some("the log ends before what was confirmed"),
                Some(m) => {
                    if m.seg == start {
                        s.synced = s.synced.max(m.synced);
                    }
                    // It is only written with the batch before it on disk and nothing after it, so the
                    // one that is missing did not coincide with a batch cut short. A copy that was not finished is
                    // torn as well, but nothing is ever confirmed in one, and it is still there while this is written.
                    (m.bad > 0 && !s.compact() && s.valid_end() < s.len).then_some("the end of the log is damaged, and so is what says how much was confirmed")
                }
            };
            if let Some(w) = wrong {
                problems.push(w.into());
                unknown_loss = true;
            }
        }
        // Not one that is going to be trimmed: nothing was deleted because of it yet, and if it was now, the next
        // opening would miss what it said that was not needed.
        let kept = |id: u64, s: &Scan| if id == start { s.valid_end() } else { s.len };
        let tail = scans.iter().flat_map(|(id, s)| s.records.iter().filter(|(r, _)| r.kind == Kind::Tail && r.off < kept(*id, s))).map(|(r, _)| r.f[0]).max().unwrap_or(0);
        let (live, complete) = chain(&scans, start, tail);
        // Before anything is deleted, a compacted segment is always followed by another one.
        let headless = live.first() == Some(&start) && scans[&start].compact();
        if start == 0 || !complete || headless {
            problems.push("a log segment is missing or incomplete".into());
            unknown_loss = true;
        }

        for &id in live.iter().rev() {
            let s = &scans[&id];
            let end = kept(id, s);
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
            e.add_segment(id, Segment { salt, len: end, synced: end });
        }

        // Whatever follows the last known fsync may live only in the cache. If something unknown is
        // missing nothing is touched: opening may end halfway, and what is wrong has to be seen again
        // the next time. All of it is copied below, to where it already says that this one is suspect.
        if marks.as_ref().is_none_or(|m| m.short) {
            e.create_marks()?;
        }
        if let Some(m) = marks.as_ref().filter(|m| !unknown_loss && m.last > 0) {
            // After an error the newest copy may be only in the cache, and torn on disk. The other one, which is
            // on disk, cannot be replaced until this one is: a power cut would leave both torn. That the log is
            // trimmed first does not help. See the test `the_newest_copy_is_made_good_before_the_other_one`.
            e.write_mark(m.last, m.seg, m.synced)?;
        }
        if live.first() == Some(&start) {
            let s = &scans[&start];
            e.report.torn_tail = s.len + s.beyond - s.valid_end();
            if !unknown_loss {
                // After an error, a segment that holds nothing yet may have its name only in the cache, and
                // what is vouched for has to be there after a power cut.
                let last = marks.as_ref().filter(|_| s.idle()).map(|m| (m.seg, m.synced));
                e.settle_tail(start, s, last)?;
            }
        } else if let Some(&id) = live.first().filter(|_| !unknown_loss) {
            e.vouch_twice(id, scans[&id].len)?;
        }
        for v in e.known_mut().vols.values_mut().filter(|v| v.meta.blocks == DROPPED) {
            *v = Volume { meta: v.meta, ..Volume::default() };
        }
        e.active = max_id;
        trash.extend(scans.keys().filter(|id| !live.contains(id)));
        if unknown_loss {
            // We cannot tell what is missing: this replica stops voting until rebuilt.
            e.suspicion += 1;
            e.rewrite(start)?;
            e.vouch_twice(e.active, HEAD64)?;
        } else {
            let useless: Vec<u64> = live.iter().copied().filter(|id| scans[id].idle()).collect();
            let prev = live.iter().copied().find(|id| !useless.contains(id)).unwrap_or(0);
            // Only trailing empty segments are removed: those in the middle are links of the chain.
            let tail: Vec<u64> = useless.into_iter().filter(|&id| id > prev).collect();
            e.create_segment(max_id + 1, false, prev)?;
            e.disk.sync_dir()?;
            for id in tail {
                e.forget_segment(id);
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
                self.known_mut().vols.entry(r.vol).or_default().merge(a, Slot { key, place, zero: place.is_some() && r.kind == Kind::Zero });
            }
            Kind::Meta => self.known_mut().vols.entry(r.vol).or_default().meta.merge(Meta { blocks: a, promised: (b, c), sealed: d, healthy: h, guard }),
            Kind::Segment | Kind::Mark | Kind::Seal | Kind::Tail => {}
        }
    }

    /// Rewrites in place whatever follows the last known fsync, trims what is left, writes down how far it
    /// goes and seals the segment there. Rewriting the same bytes is harmless even if interrupted.
    /// `last`: what was vouched for, if this one does not change it.
    fn settle_tail(&mut self, id: u64, s: &Scan, last: Option<(u64, u64)>) -> Result<()> {
        let (file, end) = (name(id), s.valid_end());
        let mut buf = vec![0; (end - s.synced) as usize];
        self.disk.read(&file, s.synced, &mut buf)?;
        self.disk.write(&file, s.synced, &buf)?;
        self.disk.sync(&file)?;
        if s.len + s.beyond > end {
            // Both copies are good, so what follows was never confirmed. It cannot be there while they are
            // written: a power cut would leave one of them bad as well, as if it were damage.
            self.disk.truncate(&file, end)?;
            self.disk.sync(&file)?;
        }
        let (seg, synced) = last.unwrap_or((id, end));
        self.vouch_twice(seg, synced)?;
        if !s.sealed || end < s.len {
            self.active = id;
            self.seal_active()?;
        }
        Ok(())
    }

    /// Without anything readable in it, which is noticed for as long as nothing is vouched for.
    fn create_marks(&mut self) -> Result<()> {
        // One that is left from an attempt that failed may have its name only in the cache for ever.
        if self.disk.list()?.iter().any(|n| n == MARKS) {
            self.disk.remove(MARKS)?;
        }
        self.disk.create(MARKS)?;
        self.disk.write(MARKS, 0, &[0; 3 * MARK_AT as usize])?;
        self.disk.sync(MARKS)?;
        Ok(self.disk.sync_dir()?)
    }

    /// Writes down that a segment is on disk up to there. The two copies take turns, so a power cut
    /// spoils one at most, and only when what it was going to vouch for was already on disk.
    fn vouch(&mut self, seg: u64, synced: u64) -> Result<()> {
        self.vouched += 1;
        self.write_mark(self.vouched, seg, synced)
    }

    fn write_mark(&mut self, number: u64, seg: u64, synced: u64) -> Result<()> {
        let at = MARK_AT * (1 + number % 2);
        let mut buf = Vec::with_capacity(HEAD);
        Record { kind: Kind::Mark, vol: 0, f: [number, seg, synced, 0, 0, 0], synced: 0, off: at, seg: 0 }.encode(0, &[], &mut buf);
        self.disk.write(MARKS, at, &buf)?;
        Ok(self.disk.sync(MARKS)?)
    }

    /// Both copies: one that is torn has to be made good before the log is touched.
    fn vouch_twice(&mut self, seg: u64, synced: u64) -> Result<()> {
        self.vouch(seg, synced)?;
        self.vouch(seg, synced)
    }

    fn known(&self) -> RwLockReadGuard<'_, Known> {
        self.known.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Never with what `known` gives still in use.
    fn known_mut(&self) -> RwLockWriteGuard<'_, Known> {
        self.known.write().unwrap_or_else(PoisonError::into_inner)
    }

    fn add_segment(&mut self, id: u64, s: Segment) {
        self.known_mut().salts.insert(id, s.salt);
        self.segs.insert(id, s);
    }

    fn forget_segment(&mut self, id: u64) {
        self.known_mut().salts.remove(&id);
        self.segs.remove(&id);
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
            self.known_mut().down = true;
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
        self.add_segment(id, Segment { salt, len: 0, synced: 0 });
        self.active = id;
        let mut buf = Vec::new();
        self.encode(Kind::Segment, 0, [salt, compact as u64, self.suspicion, prev, 1, 0], &[], &mut buf);
        self.append(&buf)?;
        self.sync_active()
    }

    fn roll(&mut self) -> Result<()> {
        self.seal_active()?;
        self.create_segment(self.active + 1, false, self.active)?;
        Ok(self.disk.sync_dir()?)
    }

    /// Writes a batch and fsyncs it, then vouches for it in another file, with another fsync.
    /// Without the second one, damage to the last confirmed batch would look like a torn one after a
    /// power cut. It is in another file because what is written next to the batch gets damaged with
    /// it, and what is written after it hides that it was the last one. The log has a mark as well,
    /// which reaches the disk with the next batch. The index only changes at the end.
    fn commit(&mut self, size: u64, fill: impl Fn(&Self, &mut Vec<u8>)) -> Result<u64> {
        let s = self.segs[&self.active];
        if s.len > HEAD64 && s.len + size > self.cfg.segment {
            self.roll()?;
        }
        let start = self.segs[&self.active].len;
        let mut buf = Vec::with_capacity(size as usize + HEAD);
        fill(self, &mut buf);
        self.append(&buf)?;
        self.sync_active()?;
        self.vouch(self.active, self.segs[&self.active].synced)?;
        // Not before: what is torn here cannot coincide with a copy that is torn there.
        buf.clear();
        self.encode(Kind::Mark, 0, [0; 6], &[], &mut buf);
        self.append(&buf)?;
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
            let stored = self.known().vols.get(vol).and_then(|v| v.index.get(&w.block)).copied();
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
                e.encode_blocks(newest.iter().map(|((vol, _), w)| (*vol, w.block, w.key, w.data)), buf);
            })
        })? + new.len() as u64 * HEAD64;
        // What is deleted may take long to free, and others read meanwhile.
        let mut deleted = Vec::new();
        let mut known = self.known_mut();
        for (vol, meta) in new {
            let v = known.vols.entry(vol).or_default();
            v.meta = meta;
            if meta.blocks == DROPPED {
                deleted.push(std::mem::replace(v, Volume { meta, ..Volume::default() }));
            }
        }
        for ((vol, block), w) in &newest {
            let place = w.data.map(|_| (self.active, pos));
            known.vols.entry(*vol).or_default().merge(*block, Slot { key: w.key, place, zero: w.data.is_some_and(<[u8]>::is_empty) });
            pos += size_of(w);
        }
        drop(known);
        drop(deleted);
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

    /// Many of them, whose sums are done together.
    fn encode_blocks<'a>(&self, blocks: impl Iterator<Item = (u64, u64, Key, Option<&'a [u8]>)> + Clone, buf: &mut Vec<u8>) {
        let s = &self.segs[&self.active];
        let full: Vec<&[u8; BLOCK]> = blocks.clone().filter_map(|b| b.3?.try_into().ok()).collect();
        let mut sums = sums(s.salt, &full).into_iter();
        for (vol, block, key, data) in blocks {
            let Some(data) = data.filter(|d| d.len() == BLOCK) else {
                self.encode_block(vol, block, key, data, buf);
                continue;
            };
            let r = Record { kind: Kind::Data, vol, f: [block, key.epoch, key.version, 0, 0, 0], synced: s.synced, off: s.len + buf.len() as u64, seg: self.active };
            r.encode_with(s.salt, data, sums.next().expect("one for each"), buf);
        }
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
        let vols = self.volumes();
        for (vol, meta) in vols {
            let mut buf = Vec::new();
            self.encode_meta(vol, meta, &mut buf);
            self.append(&buf)?;
            let blocks: Vec<u64> = self.known().vols[&vol].index.keys().copied().collect();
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
                    slots.push((block, Slot { key, place, zero: self.known().vols[&vol].index[&block].zero }));
                }
                self.append(&buf)?;
                let mut known = self.known_mut();
                let v = known.vols.get_mut(&vol).expect("exists");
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
            self.forget_segment(id);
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
            let slot = self.known().vols.get(&r.vol).and_then(|v| v.index.get(&r.f[0])).copied();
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
                let slot = self.known().vols[&vol].index[&block];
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
        let metas = self.volumes();
        let lost: Vec<(u64, u64, Key)> = self.known().vols.iter().flat_map(|(id, v)| v.lost.iter().map(|b| (*id, *b, v.index[b].key))).collect();
        self.commit((metas.len() + lost.len()) as u64 * HEAD64, |e, buf| {
            metas.iter().for_each(|(vol, m)| e.encode_meta(*vol, *m, buf));
            lost.iter().for_each(|(vol, b, key)| e.encode_block(*vol, *b, *key, None, buf));
        })?;
        self.commit(HEAD64, |e, buf| e.encode(Kind::Tail, 0, [first, 0, 0, 0, 0, 0], &[], buf))?;
        self.disk.remove(&name(id))?;
        self.disk.sync_dir()?;
        self.forget_segment(id);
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
                e.encode_blocks(batch.iter().map(|(vol, block, slot, d)| (*vol, *block, slot.key, d.clone().map(|r| &data[r]))), buf);
            })?;
            for (vol, block, slot, d) in batch {
                let place = d.as_ref().map(|_| (self.active, pos));
                self.known_mut().vols.get_mut(vol).expect("exists").set(*block, Slot { place, zero: slot.zero && place.is_some(), ..*slot });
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
        self.known().vols.values().map(Volume::live).sum()
    }

    // ---- Reading ----

    pub fn read(&mut self, vol: u64, block: u64) -> Result<Block> {
        self.alive()?;
        let Some(slot) = self.known().vols.get(&vol).and_then(|v| v.index.get(&block)).copied() else { return Ok(Block::Absent) };
        let Some((seg, off)) = slot.place else { return Ok(Block::Lost(slot.key)) };
        let salt = self.segs[&seg].salt;
        let mut buf = vec![0; if slot.zero { HEAD } else { HEAD + BLOCK }];
        // A read error may be transient: do not give the data up at the first one.
        let ok = (0..2).any(|_| self.disk.read(&name(seg), off, &mut buf).is_ok())
            && holds(&buf[..HEAD], &buf[HEAD..], salt, (seg, off), (vol, block, slot.key));
        if !ok {
            self.damaged = self.damaged.max(Some(seg));
            self.known_mut().vols.get_mut(&vol).expect("exists").set(block, Slot { place: None, zero: false, ..slot });
            return Ok(Block::Lost(slot.key));
        }
        buf.drain(..HEAD);
        Ok(Block::Good(slot.key, buf))
    }

    /// Like `read` for each of them, with one access to the drive for those that are together in it.
    pub fn read_many(&mut self, vol: u64, blocks: &[u64]) -> Result<Vec<Block>> {
        self.alive()?;
        let there = self.known().plan(vol, blocks);
        let found = there.read(&*self.disk.files(), true).expect("it waits for the drive");
        // What is wrong is looked at again by itself, and that is where it is given up.
        found.into_iter().zip(blocks).map(|(f, b)| f.map_or_else(|| self.read(vol, *b), Ok)).collect()
    }

    /// To read from other threads.
    pub fn view(&self) -> View {
        View { known: self.known.clone(), files: self.disk.files(), suspicion: self.suspicion }
    }

    /// Rereads and checks about `budget` bytes of the log, resuming where it left off.
    /// Damaged data is recorded as lost. What is written meanwhile is for the next time: a disk where more is written than
    /// what is looked at would never be looked at again from the beginning.
    pub fn scrub(&mut self, budget: u64) -> Result<Scrubbed> {
        self.alive()?;
        let mut out = Scrubbed { read: 0, wrapped: false, damaged: 0 };
        while out.read < budget {
            let (seg, off) = self.scrub_at;
            let end = *self.scrub_end.get_or_insert(self.active);
            let Some((&id, &s)) = self.segs.range(seg..).next().filter(|(id, _)| **id <= end) else {
                (self.scrub_at, self.scrub_end) = ((0, 0), None);
                self.looks.0 += 1;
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
                self.looks.1 += 1;
                self.damaged = self.damaged.max(Some(id));
                out.read += self.verify_segment(id)?;
                self.scrub_at = (id + 1, 0);
            }
        }
        Ok(out)
    }

    /// Whole looks at everything since it was opened, and damaged places found in them.
    pub fn looks(&self) -> (u64, u64) {
        self.looks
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
        self.known().vols.iter().flat_map(|(vol, v)| v.index.iter().filter(|(_, s)| here(s)).map(|(b, _)| (*vol, *b))).collect()
    }

    // ---- Queries ----

    pub fn meta(&self, vol: u64) -> Option<Meta> {
        self.known().vols.get(&vol).map(|v| v.meta)
    }

    pub fn volumes(&self) -> Vec<(u64, Meta)> {
        self.known().vols.iter().map(|(id, v)| (*id, v.meta)).collect()
    }

    /// Up to `limit` blocks starting at `from`: number, version and whether the data is intact.
    pub fn inventory(&self, vol: u64, from: u64, limit: usize) -> Vec<(u64, Key, bool)> {
        let known = self.known();
        let index = known.vols.get(&vol).map(|v| &v.index);
        index.into_iter().flat_map(|i| i.range(from..)).take(limit).map(|(b, s)| (*b, s.key, s.place.is_some())).collect()
    }

    pub fn block_count(&self, vol: u64) -> usize {
        self.known().vols.get(&vol).map_or(0, |v| v.index.len())
    }

    /// Blocks without data here, the first `limit`.
    pub fn lost(&self, vol: u64, limit: usize) -> Vec<u64> {
        self.known().vols.get(&vol).into_iter().flat_map(|v| v.lost.iter().copied()).take(limit).collect()
    }

    pub fn lost_count(&self, vol: u64) -> usize {
        self.known().vols.get(&vol).map_or(0, |v| v.lost.len())
    }

    /// What the current contents of a volume take up.
    pub fn stored(&self, vol: u64) -> u64 {
        self.known().vols.get(&vol).map_or(0, Volume::live)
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

// ---- Reading from other threads ----

/// Where a block that is going to be read was, all of it in the same moment.
enum Spot {
    /// Nothing to read, or nothing left.
    Known(Block),
    At { seg: u64, off: u64, size: usize, salt: u64, block: u64, key: Key },
}

/// What has to be read for some blocks. Nothing is written twice in the same place, nor in a file with the same name, so
/// it can be read later: it is what there was then, or it is no longer there.
pub struct Plan {
    vol: u64,
    spots: Vec<Spot>,
}

impl Known {
    fn plan(&self, vol: u64, blocks: &[u64]) -> Plan {
        let index = self.vols.get(&vol).map(|v| &v.index);
        let spot = |b: &u64| match index.and_then(|i| i.get(b)) {
            None => Spot::Known(Block::Absent),
            Some(Slot { place: None, key, .. }) => Spot::Known(Block::Lost(*key)),
            Some(Slot { place: Some((seg, off)), key, zero }) => Spot::At { seg: *seg, off: *off, size: if *zero { HEAD } else { HEAD + BLOCK }, salt: self.salts[seg], block: *b, key: *key },
        };
        Plan { vol, spots: blocks.iter().map(spot).collect() }
    }
}

impl Plan {
    /// Whether all the blocks were there.
    pub fn whole(&self) -> bool {
        self.spots.iter().all(|s| matches!(s, Spot::At { .. }))
    }

    /// The blocks, with nothing instead of those that could not be read well: that says nothing of them, as their file may
    /// have been cleaned meanwhile. Those that are together in the drive are read at once. Without `wait`, `None` if the
    /// drive is needed.
    pub fn read(&self, files: &dyn Files, wait: bool) -> Option<Vec<Option<Block>>> {
        let (mut out, mut buf) = (Vec::with_capacity(self.spots.len()), Vec::new());
        while let Some(first) = self.spots.get(out.len()) {
            let (seg, start, salt) = match first {
                Spot::Known(b) => {
                    out.push(Some(b.clone()));
                    continue;
                }
                Spot::At { seg, off, salt, .. } => (*seg, *off, *salt),
            };
            let (mut run, mut len) = (Vec::new(), 0);
            for s in &self.spots[out.len()..] {
                match s {
                    Spot::At { seg: g, off, size, block, key, .. } if *g == seg && *off == start + len as u64 && (len == 0 || len + size <= CHUNK) => {
                        run.push((*block, *key, len..len + size));
                        len += size;
                    }
                    _ => break,
                }
            }
            buf.resize(len, 0);
            let there = match files.read(&name(seg), start, &mut buf, wait) {
                Err(e) if !wait && e.kind() == io::ErrorKind::WouldBlock => return None,
                r => r.is_ok(),
            };
            let full: Vec<&[u8; BLOCK]> = if there { run.iter().filter_map(|(_, _, at)| buf[at.start + HEAD..at.end].try_into().ok()).collect() } else { Vec::new() };
            let mut sums = sums(salt, &full).into_iter();
            for (block, key, at) in run {
                let off = start + at.start as u64;
                let (head, data) = buf[at].split_at(HEAD);
                let good = there && {
                    // Taken from the list whatever the header says, or the next one would be compared with it.
                    let whole = if data.is_empty() { Record::payload_ok(head, salt, data) } else { Record::payload_is(head, sums.next().expect("one for each")) };
                    whole && names(head, data, salt, (seg, off), (self.vol, block, key))
                };
                out.push(good.then(|| Block::Good(key, data.to_vec())));
            }
        }
        Some(out)
    }
}

/// Reads what an engine has, from any thread and without waiting for what it is writing. It corrects nothing: what is not
/// as it should be is for the engine.
#[derive(Clone)]
pub struct View {
    known: Arc<RwLock<Known>>,
    files: Arc<dyn Files>,
    /// It only changes when opening.
    suspicion: u64,
}

impl View {
    /// What is known of a volume and, of the same moment, where these blocks are. Nothing if the engine is out of service.
    pub fn look(&self, vol: u64, blocks: &[u64]) -> Option<(Meta, Plan)> {
        let known = self.known.read().unwrap_or_else(PoisonError::into_inner);
        let meta = known.vols.get(&vol)?.meta;
        (!known.down).then(|| (meta, known.plan(vol, blocks)))
    }

    pub fn suspicion(&self) -> u64 {
        self.suspicion
    }

    pub fn files(&self) -> &dyn Files {
        &*self.files
    }
}
