// From: block/qcow2-cluster.c, block/qcow2-refcount.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! The tables of an image in memory, and the order in which they reach the drive.
//!
//! All changes are made in memory. [`Tables::take`] gathers them, [`Batch::write`] writes them in three steps with the drive waited for between them, and
//! [`Tables::written`] frees at last what nothing points to any more:
//!
//! 1. the data (whoever wrote it, before it was pointed to), the refcounts, and the tables that are new, which nothing points to yet;
//! 2. what makes those refcounts count: the entries of their table, or the header if that table is in a new place;
//! 3. the pointers: entries of L2 in tables that were there, and entries of L1.
//!
//! So a power cut leaves leaks at worst: clusters that are counted and that nobody uses.

use super::cache::{Pages, QuickMap};
use super::format::*;
use super::refs::{LAST, Refs};
use super::snapshot::Snapshot;
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::{Error, Result};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::*};

/// Somebody who may be reading or writing a cluster that the tables gave. While it lives, no cluster that was in use when it began is given to others.
pub(super) type Op = crate::door::Count;

/// Bytes of the file that are used once less, and whether the drive may forget them.
type Freed = (u64, u64, bool);

pub struct Tables {
    pub header: Header,
    /// The active one. Whoever changes an entry by hand says so with [`Tables::l1_changed`].
    pub l1: Vec<u64>,
    pub snapshots: Vec<Snapshot>,
    pub refs: Refs,
    pub(super) data: Option<Arc<dyn Bytes>>,
    pub(super) l2: Pages,
    /// Pieces of 512 bytes of L1 that are not in the file yet.
    l1_dirty: BTreeSet<usize>,
    /// Tables of L2 that nothing in the file points to yet.
    fresh: QuickMap<()>,
    /// The clusters of the active tables of L2.
    l2_clusters: QuickMap<()>,
    /// What was freed since the last batch; what goes with the one that is being written; what the file no longer points to; and the same, only waiting for those
    /// who began before.
    loose: Vec<Freed>,
    /// How many of those were looked at by [`Self::again`].
    looked: usize,
    /// The first of them that nobody else uses.
    first_loose: u64,
    going: Vec<Freed>,
    gone: Vec<Freed>,
    waiting: Vec<Freed>,
    under_way: [Arc<AtomicU64>; 2],
    /// It was said that something cannot be freed.
    unfreed: bool,
    turn: usize,
    batch: bool,
    /// The guest clusters that writes hold until the tables point to what they wrote: (first, end).
    pub(super) busy: Vec<(u64, u64)>,
    /// To look at entries without asking for memory each time.
    pub(super) room: Vec<(u64, u64)>,
    /// Whether refcounts may wait, if not as the header says.
    pub(super) lazy: Option<bool>,
    /// Before each write the tables of the snapshots are looked at too, which takes reading them.
    pub(super) deep: bool,
    /// Where those are, and of which list of snapshots.
    pub(super) kept: Option<((u64, usize), QuickMap<()>)>,
    /// Every cluster that was let go is before it, so what is there may be old bytes.
    pub(super) let_go_to: u64,
    /// Where the next compressed cluster can go on, inside of a cluster that has others.
    packed: u64,
}

/// Changes that go to the drive together.
#[derive(Default)]
pub(super) struct Batch {
    new: Vec<(u64, Arc<[u8]>)>,
    table: Option<(u64, Vec<u8>)>,
    hooks: Vec<(u64, Vec<u8>)>,
    hooked: BTreeSet<usize>,
    header: Option<[u8; 12]>,
    pointers: Vec<(u64, Arc<[u8]>)>,
    l1: Vec<(u64, Vec<u8>)>,
    l1_pieces: BTreeSet<usize>,
    fresh: QuickMap<()>,
}

/// Writes pieces that are in order, those that touch each other with one call.
fn write_together(file: &dyn Bytes, pieces: &[(u64, Arc<[u8]>)], what: &'static str) -> Result<()> {
    let mut from = 0;
    while from < pieces.len() {
        let mut to = from + 1;
        while to < pieces.len() && to - from < 1024 && pieces[to].0 == pieces[to - 1].0 + pieces[to - 1].1.len() as u64 {
            to += 1;
        }
        file.event(what)?;
        if to - from == 1 {
            file.write(pieces[from].0, &pieces[from].1)?;
        } else {
            let parts: Vec<&[u8]> = pieces[from..to].iter().map(|p| &p.1[..]).collect();
            file.write_all(pieces[from].0, &parts)?;
        }
        from = to;
    }
    Ok(())
}

impl Batch {
    /// The error says whether anything may already point to what is new.
    pub(super) fn write(&self, file: &dyn Bytes, data: Option<&dyn Bytes>) -> std::result::Result<(), (bool, Error)> {
        let before = |e| (false, e);
        if self.table.is_some() {
            file.event("refblock_alloc_write_blocks").map_err(before)?;
        } else if !self.hooks.is_empty() {
            file.event("refblock_alloc_write").map_err(before)?;
        }
        write_together(file, &self.new, "refblock_update_part").map_err(before)?;
        if let Some((at, b)) = &self.table {
            file.event("refblock_alloc_write_table").and_then(|()| file.write(*at, b)).map_err(before)?;
        }
        if let Some(data) = data {
            data.sync().map_err(before)?;
        }
        file.sync().map_err(before)?;
        if !self.hooks.is_empty() || self.header.is_some() {
            for (at, b) in &self.hooks {
                file.event("refblock_alloc_hookup").and_then(|()| file.write(*at, b)).map_err(before)?;
            }
            if let Some(b) = &self.header {
                file.event("refblock_alloc_switch_table").and_then(|()| file.write(48, b)).map_err(before)?;
            }
            file.sync().map_err(before)?;
        }
        if self.pointers.is_empty() && self.l1.is_empty() {
            return Ok(());
        }
        let after = |e| (true, e);
        write_together(file, &self.pointers, "l2_update").map_err(after)?;
        for (at, b) in &self.l1 {
            file.event("l1_update").and_then(|()| file.write(*at, b)).map_err(after)?;
        }
        file.sync().map_err(after)
    }
}

/// Pieces of 64 numbers, those of `which`, as they go to a file.
fn pieces(numbers: &[u64], at: u64, which: impl Iterator<Item = usize>) -> Vec<(u64, Vec<u8>)> {
    let mut v: Vec<(u64, Vec<u8>)> = Vec::new();
    for p in which {
        let of = &numbers[p * 64..numbers.len().min(p * 64 + 64)];
        let place = at + p as u64 * 512;
        let bytes = of.iter().flat_map(|n| n.to_be_bytes());
        match v.last_mut() {
            Some((at, b)) if *at + b.len() as u64 == place => b.extend(bytes),
            _ => v.push((place, bytes.collect())),
        }
    }
    v
}

pub(crate) fn numbers(b: &[u8]) -> Vec<u64> {
    b.as_chunks::<8>().0.iter().map(|b| u64::from_be_bytes(*b)).collect()
}

pub(crate) fn bytes_of(numbers: &[u64]) -> Vec<u8> {
    numbers.iter().flat_map(|n| n.to_be_bytes()).collect()
}

/// Entries of tables that any image may make a walk read, however little its file has.
const ANY: u64 = if cfg!(test) { 1 << 26 } else { 1 << 32 };

/// How many entries of tables a walk may still read. An image can say that the same table is used in a thousand places by each of a thousand others, and that
/// its file is as long as it likes with nothing in it. A real one does not come near this, whatever its snapshots share.
pub(super) struct Steps {
    left: u64,
}

impl Steps {
    pub fn of(file: &dyn Bytes) -> Result<Self> {
        Ok(Self { left: held(file)?.saturating_mul(16).saturating_add(ANY) })
    }

    pub fn take(&mut self, entries: u64) -> Result<()> {
        self.left = self.left.checked_sub(entries).ok_or_else(|| {
            Error::new(EFBIG, "The tables of this image are on top of each other, and to follow them all would not end")
        })?;
        Ok(())
    }
}

/// Bytes that the file really has, and not how long it says that it is. A drive does not say it, and there it is its length.
pub(super) fn held(file: &dyn Bytes) -> Result<u64> {
    let len = file.len()?;
    Ok(file.stored().filter(|&n| n > 0).map_or(len, |n| n.min(len)))
}

impl Tables {
    /// `cache`: bytes of tables in memory. The header has been checked.
    pub(super) fn load(header: Header, file: &dyn Bytes, data: Option<Arc<dyn Bytes>>, snapshots: Vec<Snapshot>, cache: usize) -> Result<Self> {
        let mut b = vec![0; header.l1_size as usize * 8];
        if !b.is_empty() {
            file.read(header.l1_at, &mut b).map_err(|e| e.at("Could not read L1 table"))?;
        }
        let refs = Refs::load(&header, file, cache / 8).map_err(|e| e.at("Could not initialize refcount handling"))?;
        let mut t = Self {
            l1: numbers(&b),
            snapshots,
            refs,
            data,
            l2: Pages::new("l2_load", header.cluster(), cache),
            header,
            l1_dirty: BTreeSet::new(),
            fresh: QuickMap::default(),
            l2_clusters: QuickMap::default(),
            loose: Vec::new(),
            looked: 0,
            first_loose: u64::MAX,
            going: Vec::new(),
            gone: Vec::new(),
            waiting: Vec::new(),
            under_way: Default::default(),
            unfreed: false,
            turn: 0,
            batch: false,
            busy: Vec::new(),
            room: Vec::new(),
            let_go_to: 0,
            lazy: None,
            deep: false,
            kept: None,
            packed: 0,
        };
        t.index_l2();
        Ok(t)
    }

    /// After L1 was changed by hand.
    pub(crate) fn index_l2(&mut self) {
        self.l2_clusters = self.l1.iter().map(|e| e & OFFSET).filter(|&at| at != 0).map(|at| (at >> self.header.cluster_bits, ())).collect();
    }

    pub(super) fn entry_size(&self) -> u64 {
        if self.header.extended_l2() { 16 } else { 8 }
    }

    /// Where the table of L2 of a guest cluster is. 0: there is none.
    pub(crate) fn table_of(&self, cluster: u64) -> Result<u64> {
        let index = cluster / self.header.l2_entries();
        let at = self.l1.get(index as usize).map_or(0, |e| e & OFFSET);
        if !at.is_multiple_of(self.header.cluster()) {
            return Err(Error::corrupt(format!("L2 table offset {at:#x} unaligned (L1 index: {})", hex(index))));
        }
        Ok(at)
    }

    /// How a message says where an entry is.
    pub(super) fn place(&self, cluster: u64) -> String {
        let per_piece = self.l2.size() / self.entry_size();
        format!("(L2 offset: {:#x}, L2 index: {})", self.table_of(cluster).unwrap_or(0), hex(cluster % per_piece))
    }

    /// The entry of a guest cluster and, with extended L2, its bitmap (0 without it).
    pub fn entry(&mut self, file: &dyn Bytes, cluster: u64) -> Result<(u64, u64)> {
        let table = self.table_of(cluster)?;
        if table == 0 {
            return Ok((0, 0));
        }
        self.entry_in(file, table, cluster % self.header.l2_entries())
    }

    /// The entry number `index` of the table at `table`, which may be of a snapshot.
    pub(crate) fn entry_in(&mut self, file: &dyn Bytes, table: u64, index: u64) -> Result<(u64, u64)> {
        let (size, step) = (self.l2.size(), self.entry_size());
        let at = index * step;
        let b = self.l2.get(file, table + at / size * size)?;
        let i = (at % size) as usize;
        let number = |i: usize| u64::from_be_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        // With subclusters the bit of zeros says nothing: the map does.
        Ok(if step == 16 { (with_parts(number(i)), number(i + 8)) } else { (number(i), 0) })
    }

    /// The entries from that of `cluster` on, as far as they are at hand together: at most `most`, at least one. A cluster without a table has zeros.
    pub(super) fn entries(&mut self, file: &dyn Bytes, cluster: u64, most: u64, into: &mut Vec<(u64, u64)>) -> Result<()> {
        into.clear();
        let table = self.table_of(cluster)?;
        let index = cluster % self.header.l2_entries();
        if table == 0 {
            into.resize(most.min(self.header.l2_entries() - index).min(512) as usize, (0, 0));
            return Ok(());
        }
        let (size, step) = (self.l2.size(), self.entry_size() as usize);
        let at = index * step as u64;
        let b = self.l2.get(file, table + at / size * size)?;
        let b = &b[(at % size) as usize..];
        let number = |b: &[u8]| u64::from_be_bytes(b[..8].try_into().expect("eight bytes"));
        into.extend(b.chunks_exact(step).take(most as usize).map(|e| if step == 16 { (with_parts(number(e)), number(&e[8..])) } else { (number(e), 0) }));
        Ok(())
    }

    /// Sees to it that the table of a guest cluster is there and is of nobody else, so that it can be changed.
    pub(super) fn own_table(&mut self, file: &dyn Bytes, cluster: u64) -> Result<u64> {
        let index = (cluster / self.header.l2_entries()) as usize;
        let old = self.table_of(cluster)?;
        let entry = *self.l1.get(index).ok_or(Error::code(EINVAL))?;
        if entry & COPIED != 0 {
            return Ok(old);
        }
        let new = self.allocate(file, 1)?;
        if new == 0 {
            // Without any refcount the first one that is made would go over the table of them.
            return Err(Error::corrupt(if self.refs.is_bare() {
                "Preventing invalid write on metadata (overlaps with refcount table)"
            } else {
                "Preventing invalid allocation of L2 table at offset 0"
            }));
        }
        let (size, whole) = (self.l2.size(), self.header.cluster());
        if let Err(e) = self.overlap(file, new, whole) {
            self.undo(file, new, whole);
            return Err(e);
        }
        let mut fill = || {
            for i in (0..whole).step_by(size as usize) {
                if old == 0 {
                    file.event("l2_alloc_write")?;
                    self.l2.fresh(new + i);
                } else {
                    file.event("l2_alloc_cow_read")?;
                    let b: Arc<[u8]> = self.l2.get(file, old + i)?.into();
                    file.event("l2_alloc_write")?;
                    self.l2.fresh(new + i).copy_from_slice(&b);
                }
            }
            Ok(())
        };
        if let Err(e) = fill() {
            self.l2.drop_range(new, whole);
            self.refs.change(file, new >> self.header.cluster_bits, -1)?;
            return Err(e);
        }
        if self.lazy() {
            // Many entries hang from it, so its own refcount does not wait.
            self.refs.out(file, new >> self.header.cluster_bits)?;
        }
        self.fresh.insert(new, ());
        self.l2_clusters.insert(new >> self.header.cluster_bits, ());
        self.l1[index] = new | COPIED;
        self.l1_changed(index);
        if old != 0 {
            self.l2_clusters.remove(&(old >> self.header.cluster_bits));
            self.free(old, whole, false);
        }
        Ok(new)
    }

    /// The entry `index` of L1 has to be written.
    pub(crate) fn l1_changed(&mut self, index: usize) {
        self.l1_dirty.insert(index / 64);
    }

    /// Changes an entry. The table is made (or copied, if a snapshot shares it) when needed. What the old one pointed to is of who calls.
    pub fn set_entry(&mut self, file: &dyn Bytes, cluster: u64, entry: u64, bitmap: u64) -> Result<()> {
        let table = self.own_table(file, cluster)?;
        self.set_entry_in(file, table, cluster % self.header.l2_entries(), entry, bitmap)
    }

    /// The same in the table at `table`, whoever shares it.
    pub(crate) fn set_entry_in(&mut self, file: &dyn Bytes, table: u64, index: u64, entry: u64, bitmap: u64) -> Result<()> {
        let (size, step) = (self.l2.size(), self.entry_size());
        let at = index * step;
        let b = self.l2.change(file, table + at / size * size)?;
        let i = (at % size) as usize;
        b[i..i + 8].copy_from_slice(&entry.to_be_bytes());
        if step == 16 {
            b[i + 8..i + 16].copy_from_slice(&bitmap.to_be_bytes());
        }
        Ok(())
    }

    /// `count` clusters together with refcount 1, the first that are free. Returns the offset in the file.
    pub fn allocate(&mut self, file: &dyn Bytes, count: u64) -> Result<u64> {
        self.settle(file)?;
        self.for_lazy(file)?;
        let first = self.refs.allocate(file, count, LAST);
        self.after_refs();
        Ok(first? << self.header.cluster_bits)
    }

    /// The same for what goes after something that ends at `after`: from there on, as many as there are, or else `count` where [`Self::allocate`] finds them.
    /// Returns how many too.
    pub(super) fn allocate_after(&mut self, file: &dyn Bytes, after: u64, count: u64) -> Result<(u64, u64)> {
        let bits = self.header.cluster_bits;
        if after != 0 && after.is_multiple_of(self.header.cluster()) && after.saturating_add(count << bits) <= LAST {
            self.settle(file)?;
            self.for_lazy(file)?;
            let n = self.refs.allocate_at(file, after >> bits, count);
            self.after_refs();
            let n = n?;
            if n > 0 {
                return Ok((after, n));
            }
        }
        Ok((self.allocate(file, count)?, count))
    }

    /// Room for `len` bytes, less than a cluster, that may share a cluster with others.
    pub(super) fn allocate_bytes(&mut self, file: &dyn Bytes, len: u64) -> Result<u64> {
        file.event("cluster_alloc_bytes")?;
        self.settle(file)?;
        self.for_lazy(file)?;
        let (bits, cluster) = (self.header.cluster_bits, self.header.cluster());
        let mut at = self.packed;
        if at != 0 && self.refs.get(file, at >> bits)? >= self.header.refcount_max() {
            at = 0;
        }
        let max = LAST.min((1 << (62 - (bits - 8))) - 1);
        let done = (|| {
            let left = if at == 0 { 0 } else { cluster - at % cluster };
            let mut new = None;
            if left < len {
                let c = match self.refs.allocate(file, 1, max) {
                    Ok(0) => return Err(Error::corrupt("Preventing invalid allocation of compressed cluster at offset 0")),
                    Ok(c) => c,
                    Err(e) => return Err(e),
                };
                new = Some(c);
                if at == 0 || at.next_multiple_of(cluster) != c << bits {
                    at = c << bits;
                }
            }
            // The new one is counted already. The one before it, if this goes on from there, is used once more.
            if new.is_none_or(|c| at >> bits != c) {
                match self.refs.change(file, at >> bits, 1) {
                    Ok(()) => {}
                    Err(e) => {
                        if let Some(c) = new {
                            self.refs.change(file, c, -1)?;
                        }
                        return Err(e);
                    }
                }
            }
            Ok(at)
        })();
        self.after_refs();
        let at = done?;
        let end = at + len;
        self.packed = if end.is_multiple_of(cluster) { 0 } else { end };
        Ok(at)
    }

    /// Clusters that were allocated and never pointed to.
    pub(super) fn undo(&mut self, file: &dyn Bytes, at: u64, len: u64) {
        let bits = self.header.cluster_bits;
        for c in at >> bits..=(at + len - 1) >> bits {
            // It is a leak at worst.
            let _ = self.refs.change(file, c, -1);
            self.let_go_to = self.let_go_to.max((c + 1) << bits);
        }
        self.packed = 0;
    }

    fn after_refs(&mut self) {
        for (at, len) in std::mem::take(&mut self.refs.old) {
            self.free(at, len, false);
        }
    }

    /// One use less of each cluster of those bytes, once what pointed to them is gone from the drive.
    pub fn release(&mut self, at: u64, len: u64) {
        self.free(at, len, true);
    }

    /// `discard`: the drive may forget them, if nobody else uses them.
    pub(super) fn free(&mut self, at: u64, len: u64, discard: bool) {
        if len == 0 {
            return;
        }
        match self.loose.last_mut() {
            Some((a, l, d)) if *a + *l == at && *d == discard && at.is_multiple_of(self.header.cluster()) => *l += len,
            _ => self.loose.push((at, len, discard)),
        }
    }

    /// The same for what an entry of L2 points to.
    pub(super) fn free_entry(&mut self, entry: u64, discard: bool) -> Result<()> {
        let at = entry & OFFSET;
        match kind(entry, self.data.is_some()) {
            Kind::Unallocated | Kind::Zero => {}
            Kind::Compressed => {
                let (at, len) = self.header.compressed(entry);
                self.free(at, len, discard);
            }
            Kind::Normal | Kind::ZeroAllocated => {
                if let Some(data) = &self.data {
                    if discard {
                        data.discard(at, self.header.cluster())?;
                    }
                } else if at.is_multiple_of(self.header.cluster()) {
                    self.refs.has_place(at >> self.header.cluster_bits)?;
                    self.free(at, self.header.cluster(), discard);
                } else if !std::mem::replace(&mut self.unfreed, true) {
                    // Nothing points to it any more. What is there stays for the next check, and nobody loses anything.
                    crate::error::warn(format!("qcow2: Image is corrupt: Cannot free unaligned cluster {at:#x}; further non-fatal corruption events will be suppressed"));
                }
            }
        }
        Ok(())
    }

    /// Somebody begins to use what the tables say now.
    pub(super) fn begin(&self) -> Op {
        Op::of(&self.under_way[self.turn])
    }

    /// Counts down what the drive no longer points to, once nobody can be using it.
    fn settle(&mut self, file: &dyn Bytes) -> Result<()> {
        loop {
            if !self.waiting.is_empty() {
                if self.under_way[1 - self.turn].load(Acquire) != 0 {
                    return Ok(());
                }
                for (at, len, discard) in std::mem::take(&mut self.waiting) {
                    // It is a leak at worst, and what was asked for is done.
                    if let Err(e) = self.count_down(file, at, len, discard) {
                        crate::error::warn(format!("qcow2_free_clusters failed: {e}"));
                    }
                }
            }
            if self.gone.is_empty() {
                return Ok(());
            }
            self.waiting = std::mem::take(&mut self.gone);
            self.turn = 1 - self.turn;
        }
    }

    pub(super) fn count_down(&mut self, file: &dyn Bytes, at: u64, len: u64, discard: bool) -> Result<()> {
        let (bits, cluster) = (self.header.cluster_bits, self.header.cluster());
        self.let_go_to = self.let_go_to.max(((at + len - 1) >> bits << bits) + cluster);
        let mut together: Option<(u64, u64)> = None;
        for c in at >> bits..=(at + len - 1) >> bits {
            let n = self.refs.get(file, c)?;
            if n == 0 {
                // The refcounts were wrong before. To count further down would make it worse.
                return Err(Error::code(EINVAL));
            }
            if n == 1 {
                self.l2.drop_range(c << bits, cluster);
                if self.packed != 0 && self.packed >> bits == c {
                    self.packed = 0;
                }
                if discard {
                    together = match together {
                        Some((from, to)) if to == c => Some((from, c + 1)),
                        other => {
                            if let Some((from, to)) = other {
                                file.discard(from << bits, (to - from) << bits)?;
                            }
                            Some((c, c + 1))
                        }
                    };
                }
            }
            self.refs.change(file, c, -1)?;
        }
        if let Some((from, to)) = together {
            file.discard(from << bits, (to - from) << bits)?;
        }
        Ok(())
    }

    /// Gives back the blocks of refcounts that count nothing any more, after a disk became shorter.
    pub(super) fn fewer_blocks(&mut self, file: &dyn Bytes) -> Result<()> {
        // With the refcounts behind, the next repair does it all.
        while !self.refs_wait() {
            let idle = self.refs.idle(file)?;
            if idle.is_empty() {
                break;
            }
            for &(i, _) in &idle {
                self.refs.point(i, 0);
            }
            if let Err(e) = self.commit(file) {
                // The table of the drive may still point to them, so nobody may take them.
                for &(i, at) in &idle {
                    self.refs.point(i, at);
                }
                return Err(e);
            }
            let cluster = self.header.cluster();
            for (i, at) in idle {
                if self.refs.dropped(i, at) {
                    self.let_go_to = self.let_go_to.max(at + cluster);
                    file.discard(at, cluster)?;
                } else {
                    self.count_down(file, at, cluster, true)?;
                }
            }
            self.commit(file)?;
        }
        Ok(())
    }

    /// Whether a write there needs a new place while there is one before all others that was let go and that the drive may still point to. Once the drive
    /// has been waited for, it can be used again, and the file does not grow.
    pub(super) fn again(&mut self, file: &dyn Bytes, cluster: u64, len: u64) -> Result<bool> {
        if self.data.is_some() {
            return Ok(false);
        }
        let old = self.entry(file, cluster)?.0;
        if matches!(kind(old, false), Kind::Normal | Kind::ZeroAllocated) && old & COPIED != 0 {
            return Ok(false);
        }
        let next = self.refs.next(file)?;
        // What is after the end of this L2 table is asked for later, on its own.
        let per = self.header.cluster() / self.entry_size();
        let n = len.div_ceil(self.header.cluster()).clamp(1, per - cluster % per);
        // If the table of refcounts has to grow for it, the place of the old one is the first free one.
        if self.refs.grow_for(file, next, n)? {
            return Ok(true);
        }
        // The last one may have grown since.
        let from = self.looked.saturating_sub(1);
        self.looked = self.loose.len();
        for i in from..self.loose.len() {
            let c = self.loose[i].0 >> self.header.cluster_bits;
            if c < self.first_loose && self.refs.get(file, c)? == 1 {
                self.first_loose = c;
            }
        }
        // It may have been after the next free one when it was looked at, and not any more.
        // And it may be after the first free one, but before the first `n` together.
        Ok(self.first_loose < next || (self.first_loose != u64::MAX && self.first_loose < self.refs.together(file, n)? + n))
    }

    /// Something has changed that the drive does not have.
    pub(super) fn pending(&self) -> bool {
        self.l2.changed() || self.refs.pages.changed() || !self.l1_dirty.is_empty() || !self.refs.hooks.is_empty() || self.refs.moved
    }

    /// There are so many changes in memory that they should be written before there are more.
    pub(super) fn full(&self) -> bool {
        self.l2.many() || self.refs.pages.many() || self.loose.len() > 4096
    }

    fn lazy(&self) -> bool {
        self.header.version >= 3 && self.lazy.unwrap_or(self.header.compatible & compatible::LAZY_REFCOUNTS != 0)
    }

    /// The flag says that nobody can count on the refcounts, so they stay in memory until there are many.
    pub(super) fn refs_wait(&self) -> bool {
        self.lazy() && self.header.incompatible & incompatible::DIRTY != 0 && !self.refs.pages.many()
    }

    /// With lazy refcounts, an image says that they may be wrong before the first of them is not written.
    fn for_lazy(&mut self, file: &dyn Bytes) -> Result<()> {
        if self.lazy() && self.header.incompatible & incompatible::DIRTY == 0 { self.dirty(file) } else { Ok(()) }
    }

    /// All that has changed. Only one at a time: [`Self::written`] ends it.
    pub(super) fn take(&mut self) -> Batch {
        debug_assert!(!self.batch, "one at a time");
        self.batch = true;
        self.going = std::mem::take(&mut self.loose);
        (self.looked, self.first_loose) = (0, u64::MAX);
        let mut b = Batch { fresh: std::mem::take(&mut self.fresh), ..Batch::default() };
        if !self.refs_wait() {
            b.new = self.refs.pages.take();
            if std::mem::take(&mut self.refs.moved) {
                self.refs.hooks.clear();
                b.table = Some((self.refs.table_at, bytes_of(&self.refs.table)));
                let mut h = [0; 12];
                h[..8].copy_from_slice(&self.refs.table_at.to_be_bytes());
                h[8..].copy_from_slice(&self.reftable_clusters().to_be_bytes());
                b.header = Some(h);
            } else if !self.refs.hooks.is_empty() {
                b.hooked = std::mem::take(&mut self.refs.hooks);
                let which: BTreeSet<usize> = b.hooked.iter().map(|i| i / 64).collect();
                b.hooks = pieces(&self.refs.table, self.refs.table_at, which.into_iter());
            }
        }
        let mask = !(self.header.cluster() - 1);
        let (new, pointers): (Vec<_>, Vec<_>) = self.l2.take().into_iter().partition(|p| b.fresh.contains_key(&(p.0 & mask)));
        b.pointers = pointers;
        if !new.is_empty() {
            b.new.extend(new);
            b.new.sort_unstable_by_key(|p| p.0);
        }
        b.l1_pieces = std::mem::take(&mut self.l1_dirty);
        b.l1 = pieces(&self.l1, self.header.l1_at, b.l1_pieces.iter().copied());
        b
    }

    fn reftable_clusters(&self) -> u32 {
        (self.refs.table.len() as u64 * 8 / self.header.cluster()) as u32
    }

    /// How writing a batch went. If it did not go well, nothing was freed, and its changes go again with the next one.
    pub(super) fn written(&mut self, file: &dyn Bytes, b: Batch, how: std::result::Result<(), (bool, Error)>) -> Result<()> {
        self.batch = false;
        self.l2.written(how.is_ok());
        self.refs.pages.written(how.is_ok());
        match how {
            Ok(()) => {
                if let Some((at, table)) = &b.table {
                    self.header.reftable_at = *at;
                    self.header.reftable_clusters = (table.len() as u64 / self.header.cluster()) as u32;
                }
                let going = std::mem::take(&mut self.going);
                self.gone.extend(going);
                self.settle(file)
            }
            Err((pointed, e)) => {
                if let Some((at, _)) = b.table {
                    // Unless it has moved again meanwhile, and then that one goes whole too.
                    self.refs.moved = true;
                    debug_assert!(at != 0);
                }
                self.refs.hooks.extend(b.hooked);
                self.l1_dirty.extend(b.l1_pieces);
                if !pointed {
                    self.fresh.extend(b.fresh);
                }
                let mut freed = std::mem::take(&mut self.going);
                freed.append(&mut self.loose);
                self.loose = freed;
                (self.looked, self.first_loose) = (0, u64::MAX);
                Err(e)
            }
        }
    }

    /// Writes all that is pending in the order that a power cut needs, and waits for the drive. Nobody else may be writing a batch.
    pub fn commit(&mut self, file: &dyn Bytes) -> Result<()> {
        loop {
            let b = self.take();
            let how = b.write(file, self.data.as_deref());
            self.written(file, b, how)?;
            // What was freed has changed the refcounts.
            if !self.refs.pages.changed() || self.refs_wait() {
                return Ok(());
            }
        }
    }

    /// Writes the header now, by itself, and waits for the drive. What it points to has to be on the drive already.
    pub fn write_header(&mut self, file: &dyn Bytes) -> Result<()> {
        let b = self.header.encode()?;
        file.write(0, &b)?;
        file.sync()
    }

    pub(super) fn write_flags(&mut self, file: &dyn Bytes, flags: u64) -> Result<()> {
        file.write(72, &flags.to_be_bytes())?;
        file.sync()?;
        self.header.incompatible = flags;
        Ok(())
    }

    /// Version 3: the image says that its refcounts may be wrong, until `clean`. Waits for the drive.
    pub fn dirty(&mut self, file: &dyn Bytes) -> Result<()> {
        if self.header.version < 3 || self.header.incompatible & incompatible::DIRTY != 0 {
            return Ok(());
        }
        self.write_flags(file, self.header.incompatible | incompatible::DIRTY)
    }

    /// The refcounts are right, and all of them are on the drive before it is said.
    pub fn clean(&mut self, file: &dyn Bytes) -> Result<()> {
        if self.header.incompatible & incompatible::DIRTY == 0 {
            return Ok(());
        }
        self.commit_whole(file)?;
        self.write_flags(file, self.header.incompatible & !incompatible::DIRTY)
    }

    /// A `commit` with the refcounts too, also while the image says that they may be wrong. It still says so after it.
    pub(super) fn commit_whole(&mut self, file: &dyn Bytes) -> Result<()> {
        // Without the flag in memory, the next batch has them.
        let flags = self.header.incompatible;
        self.header.incompatible = flags & !incompatible::DIRTY;
        let done = self.commit(file);
        self.header.incompatible = flags;
        done
    }

    /// The image is wrong, and nobody is to write it before it is repaired.
    pub(super) fn mark_corrupt(&mut self, file: &dyn Bytes) -> Result<()> {
        if self.header.version < 3 {
            return Ok(());
        }
        self.write_flags(file, self.header.incompatible | incompatible::CORRUPT)
    }

    /// Forgets the tables that are in memory, after a `commit`: for who wrote in the file by itself.
    pub fn forget(&mut self) {
        self.l2.forget();
        self.refs.forget();
        self.kept = None;
        self.packed = 0;
        self.index_l2();
    }

    /// The table that some bytes of the file would step on.
    pub(super) fn overlap(&mut self, file: &dyn Bytes, at: u64, len: u64) -> Result<()> {
        self.overlap_but(file, at, len, "")
    }

    /// The same, but for the tables of one kind.
    fn overlap_but(&mut self, file: &dyn Bytes, at: u64, len: u64, but: &str) -> Result<()> {
        if self.deep {
            // If they cannot be read, it cannot be said of any place that nothing is there.
            self.kept_l2(file)?;
        }
        let h = &self.header;
        let hits = |from: u64, size: u64| size != 0 && at < from.saturating_add(size) && from < at + len;
        let clusters = at >> h.cluster_bits..=(at + len - 1) >> h.cluster_bits;
        let of_snapshots = |s: &Snapshot| hits(s.l1_at, u64::from(s.l1_size) * 8);
        let what = if hits(0, h.cluster()) {
            "qcow2_header"
        } else if hits(h.l1_at, self.l1.len() as u64 * 8) {
            "active L1 table"
        } else if hits(self.refs.table_at, self.refs.table.len() as u64 * 8) || hits(h.reftable_at, u64::from(h.reftable_clusters) << h.cluster_bits) {
            "refcount table"
        } else if hits(h.snapshots_at, super::snapshot::table_len(&self.snapshots)) {
            "snapshot table"
        } else if self.snapshots.iter().any(of_snapshots) {
            "inactive L1 table"
        } else if but != "active L2 table" && clusters.clone().any(|c| self.l2_clusters.contains_key(&c)) {
            "active L2 table"
        } else if but != "refcount block" && clusters.clone().any(|c| self.refs.is_block(c)) {
            "refcount block"
        } else if self.deep && self.kept_l2(file)?.is_some_and(|kept| clusters.clone().any(|c| kept.contains_key(&c))) {
            "inactive L2 table"
        } else if self.header.bitmaps.as_ref().is_some_and(|b| self.header.autoclear & super::format::autoclear::BITMAPS != 0 && hits(b.directory_at, b.directory_size)) {
            "bitmap directory"
        } else {
            return Ok(());
        };
        Err(Error::corrupt(format!("Preventing invalid write on metadata (overlaps with {what})")))
    }

    /// The clusters with the L2 of the snapshots. They are read once for each list of snapshots.
    fn kept_l2(&mut self, file: &dyn Bytes) -> Result<Option<&QuickMap<()>>> {
        let list = (self.header.snapshots_at, self.snapshots.len());
        if self.kept.as_ref().is_none_or(|k| k.0 != list) {
            // No more is read than what the file has: tables on top of each other are not right.
            let mut room = file.len()?.next_multiple_of(self.header.cluster());
            let mut all = QuickMap::default();
            for s in &self.snapshots {
                room = room.checked_sub(u64::from(s.l1_size) * 8).ok_or(Error::code(EFBIG))?;
                let l1 = super::snapshot::load_l1(self, file, s)?;
                all.extend(l1.iter().map(|e| e & OFFSET).filter(|&at| at != 0).map(|at| (at >> self.header.cluster_bits, ())));
            }
            self.kept = Some((list, all));
        }
        Ok(self.kept.as_ref().map(|k| &k.1))
    }

    /// If all is looked at before each write, also what the tables that changed would step on where they go.
    pub(super) fn before_writing(&mut self, file: &dyn Bytes) -> Result<()> {
        if !self.deep {
            return Ok(());
        }
        for (at, len, own) in [(self.l2.changes(), self.l2.size(), "active L2 table"), (self.refs.pages.changes(), self.refs.pages.size(), "refcount block")] {
            for at in at {
                self.overlap_but(file, at, len, own)?;
            }
        }
        Ok(())
    }
}
