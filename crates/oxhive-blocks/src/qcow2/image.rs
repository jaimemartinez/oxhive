// From: block/qcow2.c, block/qcow2-cluster.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! An image of qcow2 as a disk.
//!
//! The lock of the tables is held to look at them and to change them, never while data moves. A write to clusters that are not yet its own holds those clusters
//! (`Tables::busy`) until the tables point to what it wrote; the rest go on.

use super::bitmaps::Live;
use super::check::Fix;
use super::format::*;
use super::settings::Settings;
use super::tables::{Op, Tables};
use crate::bytes::{Bytes, Stretch};
use crate::crypto::{Crypt, widened};
use crate::door::{Alone, Door, In, Leave};
use crate::error::code::*;
use crate::file::Access;
use crate::node::{Node, Preallocation, Status, Zeros};
#[cfg(target_os = "linux")]
use crate::node::{Straight, Way};
use crate::options::{Flat, Object};
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, RwLock};

#[derive(Clone, Copy, Debug)]
pub struct Open {
    pub write: bool,
    /// To check it: it is not repaired when it is opened, and its snapshots are left to the check.
    pub check: bool,
    /// Bytes of tables in memory.
    pub cache: usize,
    /// Room that is no longer used is given back.
    pub unmap: bool,
}

#[derive(Default)]
pub struct Parts {
    pub backing: Option<Arc<dyn Node>>,
    pub data: Option<Arc<dyn Bytes>>,
    /// Of an image that is encrypted. Without it, only its tables can be looked at.
    pub crypt: Option<Arc<Crypt>>,
}

pub struct Image {
    pub(crate) file: Arc<dyn Bytes>,
    pub(crate) data: Option<Arc<dyn Bytes>>,
    /// The options without which it would not open again.
    pub(crate) asked: Object,
    /// Its clusters are encrypted.
    pub(super) crypt: Option<Arc<Crypt>>,
    /// Who writes a part of an encrypted sector reads and writes it, and nobody else writes meanwhile.
    sectors: RwLock<()>,
    behind: RwLock<Option<Arc<dyn Node>>>,
    pub(crate) tables: Mutex<Tables>,
    /// Told when a write lets its clusters go.
    let_go: Condvar,
    write: AtomicBool,
    unmap: AtomicBool,
    keeps: AtomicBool,
    /// How it is used, if it can change.
    used: Mutex<(Access, Settings)>,
    /// The header says of itself what is not so, and it has to be changed before the first write.
    stale: AtomicBool,
    size: AtomicU64,
    /// The batches that have begun, and the last one that ended well.
    begun: AtomicU64,
    ended: Mutex<u64>,
    /// The tables were found wrong, and it was said.
    said: AtomicBool,
    dead: AtomicBool,
    /// Whoever changes the whole image is alone here, and who lets go of it.
    door: Arc<Door>,
    /// Nothing was ever written in the file from there on, so it reads as zeros.
    virgin: AtomicU64,
    /// Up to where the file should go: the zeros after the last thing that was written were not. For now it reads the same.
    pub(super) owed: AtomicU64,
    /// The room of the file was set apart beforehand, so what the tables call data may be holes. None: not looked yet.
    sparse: Mutex<Option<bool>>,
    /// The bitmaps that note what changes. Only once something has changed.
    pub(super) live: Live,
}

/// Nothing reads or writes the image while it lives.
pub struct Quiet<'a>(#[allow(dead_code)] Alone<'a>);

/// The most that one step of a write takes.
const STEP: u64 = 64 << 20;
static ZEROS: [u8; 65536] = [0; 65536];

/// What a guest finds in a stretch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    /// This layer has nothing. `Found::host` may be a cluster that is already set apart.
    Hole,
    Zero,
    Data,
    /// The entry of L2.
    Compressed(u64),
}

#[derive(Clone, Copy, Debug)]
struct Found {
    len: u64,
    what: What,
    host: Option<u64>,
}

/// Bits `from..to` of the lower half of a bitmap: the parts that have data here. The upper half says which are zeros.
fn parts_mask(from: u64, to: u64) -> u64 {
    ((1 << to) - 1) & !((1 << from) - 1)
}

impl Tables {
    /// One part of a cluster (all of it, without extended L2). None: the entry cannot be.
    fn part(&self, entry: u64, bitmap: u64, part: u64) -> Option<What> {
        let k = kind(entry, self.data.is_some());
        if !self.header.extended_l2() {
            return Some(match k {
                Kind::Unallocated => What::Hole,
                Kind::Zero | Kind::ZeroAllocated => What::Zero,
                Kind::Normal => What::Data,
                Kind::Compressed => What::Compressed(entry),
            });
        }
        let (zeros, there) = (bitmap >> 32, bitmap & 0xffff_ffff);
        match k {
            Kind::Compressed => Some(What::Compressed(entry)),
            Kind::Zero | Kind::ZeroAllocated => None,
            Kind::Normal if zeros & there != 0 => None,
            Kind::Unallocated if there != 0 => None,
            _ if zeros >> part & 1 != 0 => Some(What::Zero),
            _ if there >> part & 1 != 0 => Some(What::Data),
            _ => Some(What::Hole),
        }
    }

    fn part_size(&self) -> u64 {
        self.header.cluster() / if self.header.extended_l2() { 32 } else { 1 }
    }

    /// What is at `at`, as far as it goes on being the same and together in the file, at most `len`, which is not 0.
    fn look(&mut self, file: &dyn Bytes, at: u64, len: u64) -> Result<Found> {
        let mut entries = std::mem::take(&mut self.room);
        let found = self.look_with(file, at, len, &mut entries);
        self.room = entries;
        found
    }

    fn look_with(&mut self, file: &dyn Bytes, at: u64, len: u64, entries: &mut Vec<(u64, u64)>) -> Result<Found> {
        let (bits, cluster, part_size) = (self.header.cluster_bits, self.header.cluster(), self.part_size());
        let mut found: Option<Found> = None;
        let mut done = 0;
        'all: while done < len {
            let first = (at + done) >> bits;
            let most = ((at + len - 1) >> bits) - first + 1;
            self.entries(file, first, most, entries)?;
            for (i, &(entry, bitmap)) in entries.iter().enumerate() {
                let c = first + i as u64;
                let k = kind(entry, self.data.is_some());
                if entry != 0 {
                    self.sane(c, entry, k)?;
                }
                let host = matches!(k, Kind::Normal | Kind::ZeroAllocated).then_some(entry & OFFSET);
                while done < len && (at + done) >> bits == c {
                    let skip = (at + done) % cluster;
                    let Some(what) = self.part(entry, bitmap, skip / part_size) else {
                        return Err(Error::corrupt(format!("Invalid cluster entry found  {}", self.place(c))));
                    };
                    let host = host.map(|h| h + skip);
                    match &found {
                        None => found = Some(Found { len: 0, what, host }),
                        // Each compressed cluster goes alone.
                        Some(f) if matches!(what, What::Compressed(_)) && f.what == what && skip != 0 => {}
                        Some(f) if !matches!(what, What::Compressed(_)) && f.what == what && f.host.map(|h| h + done) == host => {}
                        _ => break 'all,
                    }
                    done += (part_size - skip % part_size).min(len - done);
                }
            }
        }
        let f = found.ok_or(Error::code(EINVAL))?;
        Ok(Found { len: done, ..f })
    }

    /// Where data that has its place already is, all in one piece and with nothing to change in the tables, if they are at hand. None: the usual way, which also says
    /// what is wrong.
    #[cfg(target_os = "linux")]
    fn straight(&mut self, file: &dyn Bytes, at: u64, len: u64, write: bool) -> Result<Option<Found>> {
        let (bits, cluster) = (self.header.cluster_bits, self.header.cluster());
        let (first, last) = (at >> bits, (at + len - 1) >> bits);
        let table = self.table_of(first)?;
        let size = self.l2.size();
        let piece = |c: u64| c % self.header.l2_entries() * self.entry_size() / size;
        // All in one piece of one table.
        if first / self.header.l2_entries() != last / self.header.l2_entries() || piece(first) != piece(last) || (table != 0 && !self.l2.has(table + piece(first) * size)) {
            return Ok(None);
        }
        let f = self.look(file, at, len)?;
        if f.len < len {
            return Ok(None);
        }
        if write {
            // The tables of the snapshots would be read now, to see that nothing steps on them.
            if self.deep && self.kept.as_ref().is_none_or(|k| k.0 != (self.header.snapshots_at, self.snapshots.len())) {
                return Ok(None);
            }
            // The same as `plan` asks of a place that is written again.
            let Some(host) = f.host.filter(|_| f.what == What::Data) else { return Ok(None) };
            let shared = self.l1.get((first / self.header.l2_entries()) as usize).is_none_or(|e| e & COPIED == 0);
            if shared || self.busy.iter().any(|b| b.0 <= last && first < b.1) {
                return Ok(None);
            }
            for c in first..=last {
                if self.entry(file, c)?.0 & COPIED == 0 {
                    return Ok(None);
                }
            }
            if self.data.is_none() {
                self.overlap(file, host - at % cluster, (last - first + 1) * cluster)?;
            }
        }
        Ok(Some(f))
    }

    /// Whether an entry can be true.
    fn sane(&self, c: u64, entry: u64, k: Kind) -> Result<()> {
        let at = entry & OFFSET;
        let guest = c << self.header.cluster_bits;
        let wrong = match k {
            Kind::Zero | Kind::ZeroAllocated if self.header.version < 3 => format!("Zero cluster entry found in pre-v3 image {}", self.place(c)),
            Kind::Compressed if self.data.is_some() => format!("Compressed cluster entry found in image with external data file {}", self.place(c)),
            Kind::Normal | Kind::ZeroAllocated if !at.is_multiple_of(self.header.cluster()) => {
                format!("Cluster allocation offset {at:#x} unaligned {}", self.place(c))
            }
            Kind::Normal | Kind::ZeroAllocated if self.data.is_some() && at != guest => {
                let place = self.place(c);
                // That message has no bracket at its beginning.
                format!("External data file host cluster offset {at:#x} does not match guest cluster offset: {guest:#x}, {}", place.trim_start_matches('('))
            }
            _ => return Ok(()),
        };
        Err(Error::corrupt(wrong))
    }
}

/// How a step of a write is done.
struct Step {
    /// Bytes of the guest.
    len: u64,
    host: u64,
    /// What is before and after them in the clusters, and has to be written too.
    head: u64,
    tail: u64,
    /// The tables change after it. No: the clusters were its own already.
    link: bool,
    /// The clusters are new: their old entries are let go.
    new: bool,
    /// From there on, no cluster was ever used and let go.
    unused: u64,
}

impl Image {
    /// Reads the header and L1. `parts` gives what the header names: the backing disk and the data file. A dirty image that is opened to be written is repaired
    /// first.
    pub fn open(file: Arc<dyn Bytes>, how: Open, parts: &dyn Fn(&Header) -> Result<Parts>) -> Result<Self> {
        let len = file.len()?;
        // One that was cut short has zeros after its end, and what they say is wrong.
        let mut first = vec![0; len.clamp(112, 65536) as usize];
        file.read(0, &mut first).map_err(|e| e.at("Could not read qcow2 header"))?;
        if let Some(b) = first.get(20..24) {
            let bits = u32::from_be_bytes(b.try_into().expect("four bytes"));
            if (17..=MAX_CLUSTER_BITS).contains(&bits) {
                first.resize(1 << bits, 0);
                file.read(0, &mut first).map_err(|e| e.at("Could not read qcow2 header"))?;
            }
        }
        let mut lost_bitmaps = false;
        let mut header = Header::parse(&first, how.check, &mut |text| {
            crate::error::warn(text);
            lost_bitmaps = true;
        })?;
        drop(first);
        if header.incompatible & incompatible::CORRUPT != 0 && how.write && !how.check {
            return Err(Error::new(EACCES, "qcow2: Image is corrupt; cannot be opened read/write"));
        }
        let parts = parts(&header)?;
        if !header.has_data_file() && header.autoclear & autoclear::DATA_FILE_RAW != 0 {
            return Err(Error::invalid("data-file-raw requires a data file"));
        }
        let snapshots = if how.check { Vec::new() } else { super::snapshot::read(&header, &*file)? };
        if !how.check {
            super::bitmaps::all_fit(&header, &*file)?;
        }
        let stale = lost_bitmaps || header.autoclear & !autoclear::KNOWN != 0;
        let clear = how.write && stale;
        if clear {
            header.autoclear &= autoclear::KNOWN;
        }
        let mut tables = Tables::load(header, &*file, parts.data.clone(), snapshots, how.cache)?;
        if clear {
            tables.write_header(&*file).map_err(|e| e.at("Could not update qcow2 header"))?;
        }
        if how.write && !how.check {
            Self::repair(&mut tables, &*file)?;
        }
        Ok(Self {
            virgin: AtomicU64::new(file.len()?),
            owed: AtomicU64::new(0),
            size: AtomicU64::new(tables.header.size),
            file,
            data: parts.data,
            asked: Object::new(),
            crypt: parts.crypt,
            sectors: RwLock::new(()),
            behind: RwLock::new(parts.backing),
            tables: Mutex::new(tables),
            let_go: Condvar::new(),
            write: AtomicBool::new(how.write),
            unmap: AtomicBool::new(how.unmap),
            keeps: AtomicBool::new(false),
            used: Mutex::new((Access { write: how.write, unmap: how.unmap, ..Access::default() }, Settings::default())),
            stale: AtomicBool::new(stale && !clear),
            begun: AtomicU64::new(0),
            ended: Mutex::new(0),
            said: AtomicBool::new(false),
            dead: AtomicBool::new(false),
            door: Arc::default(),
            sparse: Mutex::new(None),
            live: Live::default(),
        })
    }

    fn repair(tables: &mut Tables, file: &dyn Bytes) -> Result<()> {
        if tables.header.incompatible & incompatible::DIRTY == 0 {
            return Ok(());
        }
        let r = super::check::check_tables(tables, file, Fix::All, &mut |line| eprintln!("{line}"));
        let r = r.and_then(|r| if r.check_errors == 0 { Ok(()) } else { Err(Error::code(EIO)) });
        r.map_err(|e| e.at("Could not repair dirty image"))
    }

    /// The first settings, and what the file was opened with.
    pub(crate) fn used_as(&self, access: Access, settings: Settings) -> Result<()> {
        *self.used.lock().unwrap_or_else(|e| e.into_inner()) = (access, Settings::default());
        self.set(settings)
    }

    fn set(&self, settings: Settings) -> Result<()> {
        let mut t = self.lock();
        settings.check(&t.header)?;
        if settings.lazy == Some(false) && self.writes() {
            // From now on the refcounts are right on the drive.
            t.commit(&*self.file).and_then(|()| t.clean(&*self.file)).map_err(|e| e.at("Failed to disable lazy refcounts"))?;
        }
        t.lazy = settings.lazy;
        t.deep = settings.deep();
        t.l2.resize(settings.cache());
        t.refs.pages.resize(settings.cache());
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        self.unmap.store(settings.unmap.unwrap_or(used.0.unmap), Release);
        self.keeps.store(settings.keeps(), Release);
        used.1 = settings;
        Ok(())
    }

    fn writes(&self) -> bool {
        self.write.load(Acquire)
    }

    /// The header and the tables are made ready for whoever will write.
    fn begin_writing(&self) -> Result<()> {
        let mut t = self.lock();
        if t.header.incompatible & incompatible::CORRUPT != 0 {
            return Err(Error::new(EACCES, "qcow2: Image is corrupt; cannot be opened read/write"));
        }
        if self.stale.load(Acquire) {
            t.header.autoclear &= autoclear::KNOWN;
            t.write_header(&*self.file).map_err(|e| e.at("Could not update qcow2 header"))?;
            self.stale.store(false, Release);
        }
        Self::repair(&mut t, &*self.file)
    }

    /// For a file that makes faults on purpose: a flush of the whole disk begins.
    fn flushes(&self) -> Result<()> {
        self.file.event("flush_to_os")?;
        self.file.event("flush_to_disk")
    }

    /// Waits for what is under way, and holds back the rest while it lives.
    pub(crate) fn quiet_and_alive(&self) -> Result<Quiet<'_>> {
        let quiet = Quiet(self.door.alone()?);
        self.alive()?;
        Ok(quiet)
    }

    /// Whoever waited here while the image was let go of is told no: a change that is only in memory would be answered and lost.
    fn busy(&self) -> Result<In<'_>> {
        let busy = self.door.enter()?;
        self.alive()?;
        Ok(busy)
    }

    pub(crate) fn lock(&self) -> MutexGuard<'_, Tables> {
        self.tables.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// None: somebody has it for longer than it takes to look something up, so it may be waiting for the drive.
    #[cfg(target_os = "linux")]
    fn lock_soon(&self) -> Option<MutexGuard<'_, Tables>> {
        for _ in 0..200 {
            match self.tables.try_lock() {
                Ok(t) => return Some(t),
                Err(std::sync::TryLockError::Poisoned(e)) => return Some(e.into_inner()),
                Err(std::sync::TryLockError::WouldBlock) => std::hint::spin_loop(),
            }
        }
        None
    }

    pub(crate) fn behind(&self) -> Option<Arc<dyn Node>> {
        self.behind.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn header(&self) -> Header {
        self.lock().header.clone()
    }

    /// The disk has another size, and its header says so already.
    pub(crate) fn resized(&self, len: u64) {
        self.size.store(len, Release);
        *self.sparse.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// Something was written in the file by hand, up to `end`.
    pub(crate) fn wrote_to(&self, end: u64) {
        self.virgin.fetch_max(end, AcqRel);
    }

    /// All is on the drive, and the image says that it is right. Nobody else uses it meanwhile.
    fn finish(&self) -> Result<()> {
        let done = {
            let mut t = self.lock();
            // The last cluster goes whole, as anybody who measures the file expects. If it cannot, it reads the same.
            let owed = self.owed.swap(0, AcqRel);
            if owed > 0 && self.file.len().is_ok_and(|n| n < owed) {
                _ = self.file.set_len(owed);
            }
            self.flushes().and_then(|()| t.before_writing(&*self.file)).and_then(|()| t.commit(&*self.file)).and_then(|()| t.clean(&*self.file)).and_then(|()| {
                // Only now can they be trusted again.
                self.live.end(&mut t, &*self.file)?;
                // To write them takes room, and with lazy refcounts that is one more time in which they are behind.
                t.clean(&*self.file)
            })
        };
        self.seen(done)
    }

    pub(crate) fn alive(&self) -> Result<()> {
        if !self.dead.load(Acquire) {
            return Ok(());
        }
        Err(if self.door.is_gone() { crate::bytes::gone() } else { Error::code(ENOMEDIUM) })
    }

    /// Past the end of the disk there may be the states of a machine, and nobody who asks for the disk gets there: whoever is above checks it too, and this does
    /// not count on it. As in others, a disk ends with a whole sector.
    fn inside(&self, at: u64, len: u64, code: i32) -> Result<()> {
        let end = self.len().next_multiple_of(512);
        if at.checked_add(len).is_some_and(|e| e <= end) { Ok(()) } else { Err(Error::code(code)) }
    }

    pub(crate) fn may_write(&self) -> Result<()> {
        self.alive()?;
        if self.writes() { Ok(()) } else { Err(Error::code(EPERM)) }
    }

    /// If the image was found wrong, it is said, once, and if it could be written it is marked and not used any more. The tables are not locked.
    pub(crate) fn seen<T>(&self, r: Result<T>) -> Result<T> {
        if let Err(e) = &r
            && e.corrupt
        {
            if self.writes() {
                if !self.dead.swap(true, AcqRel) {
                    crate::error::warn(format!("qcow2: Marking image as corrupt: {e}; further corruption events will be suppressed"));
                    self.said.store(true, Release);
                    self.lock().mark_corrupt(&*self.file)?;
                }
            } else if !self.said.swap(true, AcqRel) {
                crate::error::warn(format!("qcow2: Image is corrupt: {e}; further non-fatal corruption events will be suppressed"));
            }
        }
        r
    }

    // ---- Reading

    fn read_behind(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let Some(b) = self.behind() else {
            into.fill(0);
            return Ok(());
        };
        let there = b.len().saturating_sub(at).min(into.len() as u64) as usize;
        let (some, none) = into.split_at_mut(there);
        none.fill(0);
        if some.is_empty() {
            return Ok(());
        }
        self.file.event("read_backing_aio")?;
        b.read(at, some)
    }

    /// Without a look at the size of the disk.
    fn read_inner(&self, mut at: u64, mut into: &mut [u8]) -> Result<()> {
        while !into.is_empty() {
            let (found, op) = {
                let mut t = self.lock();
                self.readable(&t)?;
                let f = t.look(&*self.file, at, into.len() as u64)?;
                (f, t.begin())
            };
            let (now, rest) = into.split_at_mut(found.len as usize);
            self.read_found(&found, op, at, now)?;
            at += found.len;
            into = rest;
        }
        Ok(())
    }

    fn read_found(&self, found: &Found, _op: Op, at: u64, into: &mut [u8]) -> Result<()> {
        match (found.what, found.host) {
            (What::Zero, _) => into.fill(0),
            (What::Hole, _) => self.read_behind(at, into)?,
            (What::Data, Some(host)) => {
                self.file.event("read_aio")?;
                match &self.crypt {
                    None => self.file().read(host, into)?,
                    Some(c) => c.read(&**self.file(), host, at, into)?,
                }
            }
            (What::Data, None) => return Err(Error::code(EIO)),
            (What::Compressed(entry), _) => {
                self.file.event("read_compressed")?;
                let (cluster, (from, len), compression) = {
                    let t = self.lock();
                    (t.header.cluster(), t.header.compressed(entry), t.header.compression)
                };
                let mut packed = vec![0; len as usize];
                self.file.read(from, &mut packed)?;
                if into.len() as u64 == cluster {
                    return unpack_as(&packed, into, compression);
                }
                let mut whole = vec![0; cluster as usize];
                unpack_as(&packed, &mut whole, compression)?;
                let skip = (at % cluster) as usize;
                into.copy_from_slice(&whole[skip..skip + into.len()]);
            }
        }
        Ok(())
    }

    // ---- Writing

    /// The bitmaps know that a part of the disk changes, before it does. The first time, the file says that they are in use.
    pub(super) fn note(&self, at: u64, len: u64) -> Result<()> {
        if !self.live.begun() {
            // With the tables locked, so that only one begins.
            self.live.begin(&self.lock(), &*self.file)?;
        }
        self.live.mark(at, len);
        Ok(())
    }

    /// Waits until nobody holds any of these clusters.
    fn wait_for<'a>(&'a self, mut t: MutexGuard<'a, Tables>, first: u64, end: u64) -> MutexGuard<'a, Tables> {
        while t.busy.iter().any(|b| b.0 < end && first < b.1) {
            t = self.let_go.wait(t).unwrap_or_else(|e| e.into_inner());
        }
        t
    }

    /// If there are many changes in memory, now is the time to write them, while nothing is held.
    fn make_room(&self) -> Result<()> {
        let full = self.lock().full();
        if full { self.batch() } else { Ok(()) }
    }

    /// Whether the key is there, if there has to be one.
    fn readable(&self, t: &Tables) -> Result<()> {
        if t.header.crypt_method == CRYPT_NONE || self.crypt.is_some() { Ok(()) } else { Err(Error::code(ENOTSUP)) }
    }

    fn write_inner(&self, at: u64, from: &[u8]) -> Result<()> {
        if self.crypt.is_none() {
            return self.write_whole(at, from);
        }
        if Crypt::is_whole(at, from.len()) {
            let _others = self.sectors.read().unwrap_or_else(|e| e.into_inner());
            return self.write_whole(at, from);
        }
        let _alone = self.sectors.write().unwrap_or_else(|e| e.into_inner());
        widened(at, from, &mut |at, b| self.read_inner(at, b), &mut |mut at, parts| {
            for part in parts {
                self.write_whole(at, part)?;
                at += part.len() as u64;
            }
            Ok(())
        })
    }

    /// Of an encrypted image, whole sectors.
    fn write_whole(&self, mut at: u64, mut from: &[u8]) -> Result<()> {
        let mut after = 0;
        while !from.is_empty() {
            self.make_room()?;
            let (step, _op, held) = {
                let mut t = self.lock();
                self.readable(&t)?;
                let c = at >> t.header.cluster_bits;
                t = self.wait_for(t, c, c + 1);
                t.own_table(&*self.file, c)?;
                if t.again(&*self.file, c, from.len() as u64)? {
                    drop(t);
                    self.batch()?;
                    continue;
                }
                // As far as nobody holds it.
                let bits = t.header.cluster_bits;
                let len = t.busy.iter().filter(|b| b.0 > c).map(|b| (b.0 << bits) - at).min().unwrap_or(u64::MAX).min(from.len() as u64).min(STEP);
                let mut entries = std::mem::take(&mut t.room);
                let step = plan(&mut t, &*self.file, at, len, after, &mut entries);
                t.room = entries;
                let step = step?;
                let held = step.link.then(|| (c, ((at + step.len - 1) >> bits) + 1));
                t.busy.extend(held);
                (step, t.begin(), held)
            };
            let (now, rest) = from.split_at(step.len as usize);
            let mut done = self.move_data(&step, at, now);
            if let Some(held) = held {
                let mut t = self.lock();
                let cluster = t.header.cluster();
                done = done.and_then(|()| link(&mut t, &*self.file, &step, at));
                if done.is_err() && step.new && t.data.is_none() {
                    t.undo(&*self.file, step.host - at % cluster, (held.1 - held.0) * cluster);
                }
                t.busy.retain(|b| *b != held);
                self.let_go.notify_all();
            }
            done?;
            after = step.host + step.len;
            at += step.len;
            from = rest;
        }
        Ok(())
    }

    fn move_data(&self, s: &Step, at: u64, from: &[u8]) -> Result<()> {
        let to = self.file();
        let inside = s.new && self.data.is_none();
        let begin = s.host - s.head;
        // Beyond all that was ever written, zeros are there already.
        let clean = inside && self.virgin.fetch_max(s.host + s.len + s.tail, AcqRel) <= begin && s.unused <= begin;
        // They would not be zeros once decrypted.
        let clean = clean && self.crypt.is_none();
        let head = self.old(at - s.head, s.head)?;
        let tail = self.old(at + s.len, s.tail)?;
        let mut parts: Vec<&[u8]> = Vec::new();
        let mut place = s.host;
        if head.is_some() || !clean {
            fill(&mut parts, &head, s.head);
            place = begin;
        }
        parts.push(from);
        if tail.is_some() || !clean {
            fill(&mut parts, &tail, s.tail);
        } else if s.tail > 0 {
            self.owed.fetch_max(s.host + s.len + s.tail, AcqRel);
        }
        self.file.event("write_aio")?;
        if let Some(c) = &self.crypt {
            return c.write(&**to, place, at - (s.host - place), &parts);
        }
        if let [one] = parts[..] { to.write(place, one) } else { to.write_all(place, &parts) }
    }

    /// What a guest reads there now. None: zeros.
    fn old(&self, at: u64, len: u64) -> Result<Option<Vec<u8>>> {
        if len == 0 || self.reads_as_zeros(at, len)? {
            return Ok(None);
        }
        self.file.event("cow_read")?;
        let mut b = vec![0; len as usize];
        self.read_inner(at, &mut b)?;
        Ok(Some(b))
    }

    /// Without reading it: only what the tables say, here and behind.
    pub(super) fn reads_as_zeros(&self, mut at: u64, len: u64) -> Result<bool> {
        let end = at + len;
        while at < end {
            let f = self.lock().look(&*self.file, at, end - at)?;
            match f.what {
                What::Zero => {}
                What::Hole => {
                    if let Some(b) = self.behind() {
                        let (mut a, end) = (at, (at + f.len).min(b.len()));
                        while a < end {
                            let (_, s, _) = crate::node::status_above(&b, None, a, end - a)?;
                            if s.allocated && !s.zero {
                                return Ok(false);
                            }
                            a += s.len;
                        }
                    }
                }
                _ => return Ok(false),
            }
            at += f.len;
        }
        Ok(true)
    }

    /// `packed`: what [`pack`] made of the whole cluster at `at`.
    pub fn write_packed(&self, at: u64, packed: &[u8]) -> Result<()> {
        self.may_write()?;
        let cluster = self.lock().header.cluster();
        let _busy = self.busy()?;
        // The last cluster goes whole, and the disk may end in it.
        self.inside(at, 1, ENOSPC)?;
        self.seen(self.note(at, cluster.min(self.len().saturating_sub(at))))?;
        self.seen(self.make_room().and_then(|()| self.write_packed_inner(at, packed)))
    }

    fn write_packed_inner(&self, at: u64, packed: &[u8]) -> Result<()> {
        let file = &*self.file;
        let len = packed.len() as u64;
        let (host, _op, c) = {
            let mut t = self.lock();
            if t.header.crypt_method != CRYPT_NONE {
                return Err(Error::code(ENOTSUP));
            }
            if t.data.is_some() || len == 0 || len >= t.header.cluster() {
                return Err(Error::code(if t.data.is_some() { ENOTSUP } else { EINVAL }));
            }
            let c = at >> t.header.cluster_bits;
            t = self.wait_for(t, c, c + 1);
            t.own_table(file, c)?;
            // Nothing that is there can be written again this way.
            if t.entry(file, c)?.0 & OFFSET != 0 {
                return Err(Error::code(EIO));
            }
            let host = t.allocate_bytes(file, len)?;
            if let Err(e) = t.overlap(file, host, len) {
                t.undo(file, host, len);
                return Err(e);
            }
            t.busy.push((c, c + 1));
            (host, t.begin(), c)
        };
        self.virgin.fetch_max(host + len, AcqRel);
        let written = file.event("write_compressed").and_then(|()| file.write(host, packed));
        let mut t = self.lock();
        t.busy.retain(|b| *b != (c, c + 1));
        self.let_go.notify_all();
        let linked = written.and_then(|()| {
            let entry = t.header.compressed_entry(host, len).ok_or(Error::code(EFBIG))?;
            t.set_entry(file, c, entry, 0)
        });
        if linked.is_err() {
            t.undo(file, host, len);
        }
        linked
    }

    // ---- Zeros and discards

    /// Whole parts, or up to the end of the disk. ENOTSUP if the tables cannot say it. `held`: who calls holds those clusters.
    fn say_zeros(&self, at: u64, len: u64, unmap: bool, held: bool) -> Result<()> {
        let file = &*self.file;
        let mut t = self.lock();
        let (bits, cluster, part) = (t.header.cluster_bits, t.header.cluster(), t.part_size());
        if !held {
            t = self.wait_for(t, at >> bits, ((at + len - 1) >> bits) + 1);
        }
        if t.header.version < 3 {
            if self.behind().is_some() {
                return Err(Error::code(ENOTSUP));
            }
            return self.drop_clusters(&mut t, at >> bits, (at + len).div_ceil(cluster), false);
        }
        if t.header.autoclear & autoclear::DATA_FILE_RAW != 0
            && let Some(data) = &self.data
        {
            data.zero(at, len, Zeros { unmap, fast: false })?;
        }
        // What is beyond the end of the disk goes with its last part.
        let end = if at + len >= t.header.size { (at + len).next_multiple_of(part) } else { at + len };
        for c in at >> bits..end.div_ceil(cluster) {
            let base = c << bits;
            let (from, to) = (at.max(base) - base, end.min(base + cluster) - base);
            t.own_table(file, c)?;
            let (old, bitmap) = t.entry(file, c)?;
            let k = kind(old, t.data.is_some());
            if to - from < cluster {
                if k == Kind::Compressed {
                    return Err(Error::code(ENOTSUP));
                }
                let bits = parts_mask(from / part, to / part);
                t.set_entry(file, c, old, (bitmap | bits << 32) & !bits)?;
                continue;
            }
            let away = k == Kind::Compressed || (unmap && matches!(k, Kind::Normal | Kind::ZeroAllocated));
            let kept = if away { 0 } else { old };
            let new = if t.header.extended_l2() { (kept, 0xffff_ffff << 32) } else { (kept | ZERO, 0) };
            if new != (old, bitmap) {
                t.set_entry(file, c, new.0, new.1)?;
                if away {
                    t.free_entry(old, self.unmap.load(Acquire))?;
                }
            }
        }
        Ok(())
    }

    /// Clusters `first..end` are let go. `whole`: what is behind them shows again; if not, they read as zeros.
    pub(crate) fn drop_clusters(&self, t: &mut Tables, first: u64, end: u64, whole: bool) -> Result<()> {
        let file = &*self.file;
        let (per, extended, version) = (t.header.l2_entries(), t.header.extended_l2(), t.header.version);
        let behind = self.behind().is_some();
        let mut c = first;
        while c < end {
            if (whole || !behind) && t.table_of(c)? == 0 {
                // Nothing is there, in any cluster of that table.
                c = (c / per + 1) * per;
                continue;
            }
            let (old, bitmap) = t.entry(file, c)?;
            let there = !matches!(kind(old, t.data.is_some()), Kind::Unallocated | Kind::Zero);
            let new = if whole {
                (0, 0)
            } else if !behind && !there {
                (old, bitmap)
            } else if extended {
                (0, 0xffff_ffff << 32)
            } else {
                (if version >= 3 { ZERO } else { 0 }, 0)
            };
            if new != (old, bitmap) {
                t.set_entry(file, c, new.0, new.1)?;
                t.free_entry(old, self.unmap.load(Acquire))?;
            }
            c += 1;
        }
        Ok(())
    }

    /// The same for `discard-no-unref`: they read as zeros, and those that are of this image alone stay its own, so that the file does not break into pieces.
    fn keep_clusters(&self, t: &mut Tables, first: u64, end: u64) -> Result<()> {
        let extended = t.header.extended_l2();
        for c in first..end {
            let (old, bitmap) = t.entry(&*self.file, c)?;
            if !matches!(kind(old, t.data.is_some()), Kind::Normal | Kind::ZeroAllocated) || old & COPIED == 0 {
                self.drop_clusters(t, c, c + 1, false)?;
                continue;
            }
            let new = if extended { (old, 0xffff_ffff << 32) } else { (old | ZERO, 0) };
            if new != (old, bitmap) {
                t.set_entry(&*self.file, c, new.0, new.1)?;
            }
        }
        Ok(())
    }

    /// Runs `f` while nobody else changes those clusters.
    fn holding<T>(&self, first: u64, end: u64, f: impl FnOnce() -> Result<T>) -> Result<T> {
        let mut t = self.wait_for(self.lock(), first, end);
        t.busy.push((first, end));
        drop(t);
        let done = f();
        let mut t = self.lock();
        if let Some(i) = t.busy.iter().position(|b| *b == (first, end)) {
            t.busy.swap_remove(i);
        }
        self.let_go.notify_all();
        done
    }

    pub(super) fn zero_inner(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        let part = self.lock().part_size();
        let (size, end) = (self.len(), at + len);
        // A part that is not whole can be said to be zeros if the rest of it is.
        let edge = |a: u64, b: u64| -> Result<bool> {
            let (from, to) = (a - a % part, b.next_multiple_of(part).min(size));
            let own = self.lock().look(&*self.file, from, 1)?;
            Ok(matches!(own.what, What::Zero | What::Hole)
                && (from == a || self.reads_as_zeros(from, a - from)?)
                && (to <= b || self.reads_as_zeros(b, to - b)?))
        };
        let mut pieces: Vec<(u64, u64, bool)> = Vec::with_capacity(3);
        let mut a = at;
        while a < end {
            let begins = a.is_multiple_of(part);
            let next = if begins && a + part <= end { end - end % part } else { (a - a % part + part).min(end) };
            let whole = begins && (next.is_multiple_of(part) || next == size);
            if how.fast && !whole && !edge(a, next)? {
                return Err(Error::code(ENOTSUP));
            }
            pieces.push((a, next, whole));
            a = next;
        }
        let bits = self.lock().header.cluster_bits;
        for (a, b, whole) in pieces {
            self.make_room()?;
            let from = a - a % part;
            let to = b.next_multiple_of(part).min(size.max(b));
            let say = |held| self.say_zeros(from, to - from, how.unmap && self.unmap.load(Acquire), held);
            let said = if whole {
                say(false)
            } else {
                // Nobody writes in the rest of it between the look and the change.
                self.holding(from >> bits, ((to - 1) >> bits) + 1, || if edge(a, b)? { say(true) } else { Err(Error::code(ENOTSUP)) })
            };
            match said {
                // Then they are written.
                Err(e) if e.code == ENOTSUP && !how.fast => {}
                done => {
                    done?;
                    continue;
                }
            }
            let zeros = vec![0; (b - a).min(2 << 20) as usize];
            let mut x = a;
            while x < b {
                let n = (b - x).min(zeros.len() as u64);
                self.write_inner(x, &zeros[..n as usize])?;
                x += n;
            }
        }
        Ok(())
    }

    /// Only whole clusters.
    fn discard_inner(&self, at: u64, end: u64) -> Result<()> {
        self.make_room()?;
        let mut t = self.lock();
        let cluster = t.header.cluster();
        // An old version cannot say "zeros", and what is behind must not show again.
        if t.header.version < 3 && self.behind().is_some() {
            return Ok(());
        }
        let first = at.div_ceil(cluster);
        let end = if end >= t.header.size { end.div_ceil(cluster) } else { end / cluster };
        if first < end {
            t = self.wait_for(t, first, end);
            if self.keeps.load(Acquire) {
                self.keep_clusters(&mut t, first, end)?;
            } else {
                self.drop_clusters(&mut t, first, end, false)?;
            }
        }
        Ok(())
    }

    // ---- Flushing

    /// Sees to it that all that was done before it was called is on the drive. Those that come together share one.
    fn batch(&self) -> Result<()> {
        let mine = self.begun.load(Acquire);
        let mut ended = self.ended.lock().unwrap_or_else(|e| e.into_inner());
        if *ended > mine {
            return Ok(());
        }
        let number = self.begun.fetch_add(1, AcqRel) + 1;
        let b = {
            let mut t = self.lock();
            t.before_writing(&*self.file)?;
            t.take()
        };
        let how = b.write(&*self.file, self.data.as_deref());
        self.lock().written(&*self.file, b, how)?;
        *ended = number;
        Ok(())
    }

    /// If the tables that changed are not written because of what they would step on: whether there are some of L2 and some of refcounts.
    pub(crate) fn held_back(&self) -> Option<(bool, bool)> {
        let mut t = self.lock();
        t.before_writing(&*self.file).is_err().then(|| (!t.l2.changes().is_empty(), !t.refs.pages.changes().is_empty()))
    }

    /// Whether what the tables call data has to be looked at in the file.
    fn sparse(&self) -> Result<bool> {
        let mut known = self.sparse.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(s) = *known {
            return Ok(s);
        }
        let mut sparse = false;
        if let Some(stored) = self.file.stored() {
            let end = self.file.len()?;
            let mut t = self.lock();
            let cluster = t.header.cluster();
            let real = stored / cluster;
            let many = (real * 10 / 9).max(real + 2);
            sparse = t.refs.at_least(&*self.file, end.div_ceil(cluster), many)?;
        }
        *known = Some(sparse);
        Ok(sparse)
    }
}

/// `b`, or as many zeros.
fn fill<'a>(parts: &mut Vec<&'a [u8]>, b: &'a Option<Vec<u8>>, mut len: u64) {
    if let Some(b) = b {
        parts.push(b);
        return;
    }
    while len > 0 {
        let n = len.min(ZEROS.len() as u64);
        parts.push(&ZEROS[..n as usize]);
        len -= n;
    }
}

/// What to do with the first bytes of a write: as many as can go together. `after`: where the bytes before them ended in the file, or 0.
fn plan(t: &mut Tables, file: &dyn Bytes, at: u64, len: u64, after: u64, entries: &mut Vec<(u64, u64)>) -> Result<Step> {
    let (bits, cluster, part) = (t.header.cluster_bits, t.header.cluster(), t.part_size());
    let (first, skip) = (at >> bits, at % cluster);
    let external = t.data.is_some();
    t.own_table(file, first)?;
    t.entries(file, first, (skip + len).div_ceil(cluster), entries)?;
    let has_host = |e: u64| matches!(kind(e, external), Kind::Normal | Kind::ZeroAllocated);
    let mine = |e: u64| has_host(e) && e & COPIED != 0;
    let new = !mine(entries[0].0);
    let mut n = 0;
    for (i, &(e, bitmap)) in entries.iter().enumerate() {
        let c = first + i as u64;
        if mine(e) && !external && !(e & OFFSET).is_multiple_of(cluster) {
            let what = if e & ZERO != 0 && !t.header.extended_l2() { "Preallocated zero" } else { "Data" };
            return Err(Error::corrupt(format!("{what} cluster offset {:#x} unaligned (guest offset: {})", e & OFFSET, hex(at.max(c << bits)))));
        }
        t.sane(c, e, kind(e, external))?;
        if t.part(e, bitmap, 0).is_none() {
            return Err(Error::corrupt(format!("Invalid cluster entry found {}", t.place(c))));
        }
        if mine(e) == new || (!new && e & OFFSET != (entries[0].0 & OFFSET) + i as u64 * cluster) {
            break;
        }
        n += 1;
    }
    let host = if !new {
        entries[0].0 & OFFSET
    } else if external {
        first << bits
    } else {
        let host;
        (host, n) = t.allocate_after(file, after, n)?;
        if host == 0 {
            return Err(Error::corrupt("Preventing invalid write on metadata (overlaps with qcow2_header)"));
        }
        host
    };
    let len = (n * cluster - skip).min(len);
    let (from, to) = (skip, skip + len);
    let (head, tail, link);
    let last = entries[n as usize - 1];
    let last_part = (to - 1) % cluster / part;
    if new {
        // A copy needs all that the old cluster has, and nothing else.
        let begin = match kind(entries[0].0, external) {
            Kind::Compressed => 0,
            Kind::Normal | Kind::ZeroAllocated if part == cluster => 0,
            Kind::Normal | Kind::ZeroAllocated => u64::from((entries[0].1 as u32).trailing_zeros()).min(from / part) * part,
            _ => from - from % part,
        };
        let whole = to.next_multiple_of(cluster);
        let end = match kind(last.0, external) {
            Kind::Compressed => whole,
            Kind::Normal | Kind::ZeroAllocated if part == cluster => whole,
            Kind::Normal | Kind::ZeroAllocated => whole - u64::from((last.1 as u32).leading_zeros()).min(31 - last_part) * part,
            _ => to.next_multiple_of(part),
        };
        (head, tail, link) = (from - begin, end - to, true);
    } else {
        let is_data = |e: (u64, u64), p: u64| t.part(e.0, e.1, p) == Some(What::Data);
        head = if is_data(entries[0], from / part) { 0 } else { from % part };
        tail = if is_data(last, last_part) { 0 } else { to.next_multiple_of(part) - to };
        link = !(0..n).all(|i| {
            let base = i * cluster;
            let (a, b) = (from.max(base) - base, to.min(base + cluster) - base);
            (a / part..b.div_ceil(part)).all(|p| is_data(entries[i as usize], p))
        });
    }
    if !external && let Err(e) = t.overlap(file, host, n * cluster) {
        if new {
            t.undo(file, host, n * cluster);
        }
        return Err(e);
    }
    Ok(Step { len, host: host + skip, head, tail, link, new, unused: t.let_go_to })
}

/// What a step wrote counts from now on.
fn link(t: &mut Tables, file: &dyn Bytes, s: &Step, at: u64) -> Result<()> {
    let (bits, cluster, part) = (t.header.cluster_bits, t.header.cluster(), t.part_size());
    let skip = at % cluster;
    let (first, from, to) = (at >> bits, skip - s.head, skip + s.len + s.tail);
    let host = s.host - skip;
    for i in 0..to.div_ceil(cluster) {
        let (old, bitmap) = t.entry(file, first + i)?;
        let mut parts = 0;
        if t.header.extended_l2() {
            let base = i * cluster;
            let (a, b) = (from.max(base) - base, to.min(base + cluster) - base);
            let written = parts_mask(a / part, b.div_ceil(part));
            let before = if kind(old, false) == Kind::Compressed { 0 } else { bitmap };
            parts = (before | written) & !(written << 32);
        }
        t.set_entry(file, first + i, (host + i * cluster) | COPIED, parts)?;
        if s.new && t.data.is_none() {
            t.free_entry(old, false)?;
        }
    }
    Ok(())
}

/// The whole cluster compressed, if it takes less than one. Its window is the one that every program that reads it expects.
pub fn pack(cluster: &[u8]) -> Result<Option<Vec<u8>>> {
    let mut c = flate2::Compress::new_with_window_bits(flate2::Compression::default(), false, 12);
    let mut out = vec![0; cluster.len() - 1];
    match c.compress(cluster, &mut out, flate2::FlushCompress::Finish) {
        Ok(flate2::Status::StreamEnd) => {
            out.truncate(c.total_out() as usize);
            Ok(Some(out))
        }
        Ok(_) => Ok(None),
        Err(_) => Err(Error::code(EIO)),
    }
}

/// The same as the header of an image says: 0 is zlib, and 1 is zstd.
fn pack_as(cluster: &[u8], compression: u8) -> Result<Option<Vec<u8>>> {
    if compression == 0 {
        return pack(cluster);
    }
    let out = ruzstd::encoding::compress_to_vec(cluster, ruzstd::encoding::CompressionLevel::Fastest);
    Ok((out.len() < cluster.len()).then_some(out))
}

fn unpack_as(packed: &[u8], into: &mut [u8], compression: u8) -> Result<()> {
    use std::io::Read;
    if compression == 0 {
        return unpack(packed, into);
    }
    let mut d = ruzstd::decoding::StreamingDecoder::new(packed).map_err(|_| Error::code(EIO))?;
    d.read_exact(into).map_err(|_| Error::code(EIO))
}

/// All of `into` comes from `packed`, which may have other things after it.
fn unpack(packed: &[u8], into: &mut [u8]) -> Result<()> {
    let mut d = flate2::Decompress::new_with_window_bits(false, 12);
    match d.decompress(packed, into, flate2::FlushDecompress::Finish) {
        Ok(_) if d.total_out() == into.len() as u64 => Ok(()),
        _ => Err(Error::code(EIO)),
    }
}

impl Node for Image {
    fn format(&self) -> &'static str {
        "qcow2"
    }

    fn again(&self) -> crate::again::Again {
        crate::again::Again::of_format("qcow2", self.asked.clone(), &self.file.again())
    }

    fn len(&self) -> u64 {
        self.size.load(Acquire)
    }

    fn writable(&self) -> bool {
        self.writes()
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.alive()?;
        let _busy = self.busy()?;
        self.inside(at, into.len() as u64, EINVAL)?;
        self.seen(self.read_inner(at, into))
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write()?;
        let _busy = self.busy()?;
        self.inside(at, from.len() as u64, ENOSPC)?;
        self.seen(self.note(at, from.len() as u64))?;
        self.seen(self.write_inner(at, from))
    }

    fn pass(&self) -> Option<crate::door::Pass> {
        self.door.pass()
    }
    #[cfg(target_os = "linux")]
    fn goes_straight(&self) -> bool {
        self.crypt.is_none() && self.file().descriptor().is_some_and(|d| d.1 > 1)
    }

    #[cfg(target_os = "linux")]
    fn straight(&self, at: u64, len: u64, write: bool) -> Way {
        // The first write tells the bitmaps, and that goes to the drive.
        let usual = len == 0 || self.crypt.is_some() || (write && !(self.writes() && self.live.begun()));
        if usual || at.checked_add(len).is_none_or(|end| end > self.len()) || !self.door.try_begin(1) {
            return Way::Usual;
        }
        let found = {
            // Who asks may be the one that hears the ends of others.
            self.lock_soon().and_then(|mut t| match (self.alive().and_then(|()| self.readable(&t)), t.full() && write) {
                (Ok(()), false) => t.straight(&*self.file, at, len, write).ok().flatten().map(|f| (f, t.begin())),
                _ => None,
            })
        };
        match found {
            Some((Found { what: What::Data, host: Some(host), .. }, op)) => {
                if write {
                    // Before it changes. If it does not in the end, they say too much and nothing is lost.
                    self.live.mark(at, len);
                }
                Straight::begin(self.file(), &self.door, Some(op), host, write)
            }
            Some((f, _)) if !write && (f.what == What::Zero || (f.what == What::Hole && self.behind().is_none())) => {
                self.door.end(1);
                Way::Zeros
            }
            _ => {
                self.door.end(1);
                Way::Usual
            }
        }
    }

    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write()?;
        let (cluster, compression) = {
            let t = self.lock();
            (t.header.cluster(), t.header.compression)
        };
        if self.data.is_some() {
            return Err(Error::code(ENOTSUP));
        }
        let len = from.len() as u64;
        self.inside(at, len.min(1), ENOSPC)?;
        if !at.is_multiple_of(cluster) || len > cluster || (len < cluster && at + len != self.len()) {
            return Err(Error::code(EINVAL));
        }
        let packed = if len == cluster {
            pack_as(from, compression)?
        } else {
            let mut whole = from.to_vec();
            whole.resize(cluster as usize, 0);
            pack_as(&whole, compression)?
        };
        match packed {
            Some(p) => self.write_packed(at, &p),
            // The last cluster may come whole, although the disk ends in it.
            None => self.write(at, &from[..len.min(self.len().next_multiple_of(512) - at) as usize]),
        }
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.may_write()?;
        if len == 0 {
            return Ok(());
        }
        let _busy = self.busy()?;
        self.inside(at, len, ENOSPC)?;
        self.seen(self.note(at, len))?;
        self.seen(self.zero_inner(at, len, how))
    }

    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.may_write()?;
        let _busy = self.busy()?;
        self.inside(at, len, ENOSPC)?;
        self.seen(self.note(at, len))?;
        self.seen(self.discard_inner(at, at + len))
    }

    fn flush(&self) -> Result<()> {
        self.alive()?;
        if !self.writes() {
            return Ok(());
        }
        let _busy = self.busy()?;
        self.seen(self.flushes().and_then(|()| self.batch()))
    }

    /// Commits, and says that all is right.
    fn close(&self) -> Result<()> {
        if !self.writes() {
            return Ok(());
        }
        if let Err(e) = self.alive() {
            // Why it is not used any more was said then, but not that something was lost with it.
            return if self.lock().pending() { Err(e) } else { Ok(()) };
        }
        let _quiet = self.quiet_and_alive()?;
        self.finish()
    }

    fn let_go(&self, how: Leave) -> Result<()> {
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        match how {
            Leave::Wait(_) if self.writes() => match self.alive() {
                // Somebody may have written after it was closed, and was told that it was done.
                Ok(()) => self.finish()?,
                Err(e) if !self.door.is_gone() && self.lock().pending() => return Err(e),
                Err(_) => {}
            },
            Leave::Go => self.dead.store(true, Release),
            _ => {}
        }
        let data = self.data.as_ref().map_or(Ok(()), |d| d.let_go(how));
        self.file.let_go(how).and(data).and(self.behind().map_or(Ok(()), |b| b.let_go(how)))
    }

    fn resize(&self, len: u64, preallocation: Preallocation) -> Result<()> {
        self.may_write()?;
        self.seen(self.resize_to(len, preallocation))
    }

    fn reopen(&self, how: Access) -> Result<()> {
        let was = self.used.lock().unwrap_or_else(|e| e.into_inner()).0;
        if was.write && !how.write {
            self.close()?;
        }
        let _quiet = self.quiet_and_alive()?;
        let data = |how| self.data.as_ref().map_or(Ok(()), |d| d.reopen(Access { still: false, resize: true, ..how }, false));
        let back = |e| -> Result<()> {
            // It was like that a moment ago, so nothing more is said if it cannot be.
            let _ = self.file.reopen(was, true).and(data(was));
            Err(e)
        };
        self.file.reopen(how, true)?;
        if let Err(e) = data(how) {
            return back(e);
        }
        if how.write
            && !was.write
            && let Err(e) = self.begin_writing()
        {
            return back(e);
        }
        let mut used = self.used.lock().unwrap_or_else(|e| e.into_inner());
        used.0 = how;
        self.unmap.store(used.1.unmap.unwrap_or(how.unmap), Release);
        self.write.store(how.write, Release);
        Ok(())
    }

    fn change(&self, o: &mut Flat) -> Result<()> {
        let new = Settings::take(o)?;
        if !o.is_empty() {
            return Ok(());
        }
        // What is not said goes back to what is best.
        let _quiet = self.quiet_and_alive()?;
        self.set(new)
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        self.alive()?;
        let _busy = self.busy()?;
        self.inside(at, len, EINVAL)?;
        let sparse = self.seen(self.sparse())?;
        let found = {
            let mut t = self.lock();
            t.look(&*self.file, at, len).map(|f| (f, t.header.crypt_method != CRYPT_NONE))
        };
        let (f, crypt) = self.seen(found)?;
        let mut s = Status {
            len: f.len,
            allocated: f.what != What::Hole,
            data: matches!(f.what, What::Data | What::Compressed(_)),
            zero: f.what == What::Zero,
            compressed: matches!(f.what, What::Compressed(_)),
            at: f.host.filter(|_| !crypt),
        };
        // A hole of an encrypted file reads as noise.
        if sparse
            && !crypt
            && let (What::Data, Some(host)) = (f.what, f.host)
        {
            let (stretch, n) = self.file().stretch(host, f.len)?;
            s.len = n;
            if stretch == Stretch::Hole {
                s.zero = true;
            }
        }
        Ok(s)
    }

    fn backing(&self) -> Option<Arc<dyn Node>> {
        self.behind()
    }

    fn set_behind(&self, backing: Option<Arc<dyn Node>>) -> Result<()> {
        let _quiet = self.quiet_and_alive()?;
        *self.behind.write().unwrap_or_else(|e| e.into_inner()) = backing;
        Ok(())
    }

    fn set_backing(&self, name: Option<&str>, format: Option<&str>) -> Result<()> {
        self.may_write()?;
        if name.is_some_and(|n| n.len() > 1023) {
            return Err(Error::code(EINVAL));
        }
        let _quiet = self.quiet_and_alive()?;
        let done = {
            let mut t = self.lock();
            t.commit(&*self.file).and_then(|()| {
                let was = t.header.clone();
                t.header.backing_file = name.map(str::to_string);
                t.header.backing_format = format.filter(|_| name.is_some()).map(str::to_string);
                t.write_header(&*self.file).inspect_err(|_| t.header = was)
            })
        };
        self.seen(done)
    }

    fn state_at(&self) -> Option<u64> {
        Some(self.state_begins())
    }

    fn read_state(&self, at: u64, into: &mut [u8]) -> Result<()> {
        self.alive()?;
        self.file.event("vmstate_load")?;
        let place = self.state_place(at, into.len() as u64)?;
        let _busy = self.busy()?;
        // What was never written reads as zeros.
        let there = {
            let t = self.lock();
            (t.l1.len() as u64).saturating_mul(t.header.l2_entries() * t.header.cluster()).saturating_sub(place).min(into.len() as u64)
        };
        let (some, none) = into.split_at_mut(there as usize);
        none.fill(0);
        self.seen(self.read_inner(place, some))
    }

    fn write_state(&self, at: u64, from: &[u8]) -> Result<()> {
        self.may_write()?;
        self.file.event("vmstate_save")?;
        let place = self.state_place(at, from.len() as u64)?;
        self.state_room(place + from.len() as u64)?;
        let _busy = self.busy()?;
        self.seen(self.write_inner(place, from))
    }

    fn empty(&self) -> Result<()> {
        self.may_write()?;
        let (per, end) = {
            let t = self.lock();
            // What is behind cannot show through a file that is read as it is.
            if t.header.autoclear & autoclear::DATA_FILE_RAW != 0 {
                return Err(Error::code(ENOTSUP));
            }
            (t.header.l2_entries(), t.header.size.div_ceil(t.header.cluster()))
        };
        let _busy = self.busy()?;
        self.seen(self.note(0, self.len()))?;
        // The original does it in these steps. Here it is always the slow way, that a power cut does not break.
        if let Some(debug) = self.file.debug() {
            // It has written in the header before the first of them, so from here on a flush has something to fail for.
            debug.wrote();
        }
        for moment in ["l1_update", "empty_image_prepare", "reftable_update", "refblock_alloc"] {
            self.file.event(moment)?;
        }
        let mut c = 0;
        while c < end {
            let next = (c + 16 * per).min(end);
            let done = self.make_room().and_then(|()| {
                let mut t = self.wait_for(self.lock(), c, next);
                self.drop_clusters(&mut t, c, next, true)
            });
            self.seen(done)?;
            c = next;
        }
        self.seen(self.batch())
    }

    fn debug(&self) -> Option<&crate::debug::Debug> {
        self.file.debug().or_else(|| self.data.as_ref().and_then(|d| d.debug()))
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        self.data.as_ref().unwrap_or(&self.file)
    }

    fn other_file(&self) -> Option<&Arc<dyn Bytes>> {
        self.data.as_ref().map(|_| &self.file)
    }

    fn cluster_size(&self) -> Option<u64> {
        Some(self.lock().header.cluster())
    }

    fn check(&self, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<super::Report> {
        Self::check(self, fix, say)
    }
    fn qcow2(&self) -> Option<&Image> {
        Some(self)
    }
}
