// From: block/qcow2.c, block/qcow2-refcount.c, block/qcow2-cluster.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Changes how an image is kept, with what a guest reads as it was.

use super::Image;
use super::check::counts::{refcount, set_refcount};
use super::format::*;
use super::refs::Refs;
use super::snapshot::load_l1;
use super::tables::{Steps, Tables, bytes_of};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::node::{Node, Preallocation, Zeros};
use crate::{Error, Result};
use std::collections::{HashMap, HashSet};

/// None: as it is.
#[derive(Clone, Debug, Default)]
pub struct Change {
    pub version: Option<u32>,
    pub size: Option<u64>,
    pub backing_file: Option<String>,
    pub backing_format: Option<String>,
    pub lazy_refcounts: Option<bool>,
    pub refcount_bits: Option<u32>,
    /// Empty: the image does not say its name any more.
    pub data_file: Option<String>,
    pub data_file_raw: Option<bool>,
}

/// Told how much is done, of how much.
type Progress<'a> = &'a mut dyn FnMut(u64, u64);

impl Image {
    /// Another password, or one less.
    pub fn change_keys(&self, change: &crate::crypto::Change, force: bool, stop: &crate::crypto::Stop) -> Result<()> {
        self.may_write()?;
        let h = self.header();
        match (&self.crypt, h.crypto) {
            (Some(crypt), Some((at, len))) => crypt.change_keys(&*self.file, at, len, change, force, stop),
            _ if h.crypt_method == CRYPT_NONE => Err(Error::invalid("Can't amend encryption options - encryption not present")),
            _ => Err(Error::new(ENOTSUP, "Only LUKS encryption options can be amended")),
        }
    }

    pub fn amend(&self, c: &Change, progress: Progress) -> Result<()> {
        self.may_write()?;
        let h = self.header();
        let version = c.version.unwrap_or(h.version);
        let bits = c.refcount_bits.unwrap_or(h.refcount_bits());
        let was_raw = h.autoclear & autoclear::DATA_FILE_RAW != 0;
        let raw = c.data_file_raw.unwrap_or(was_raw);
        if bits > 64 || !bits.is_power_of_two() {
            return Err(Error::invalid("Refcount width must be a power of two and may not exceed 64 bits"));
        }
        if c.data_file.is_some() && !h.has_data_file() {
            return Err(Error::invalid("data-file can only be set for images that use an external data file"));
        }
        if raw && !was_raw {
            return Err(Error::invalid("data-file-raw cannot be set on existing images"));
        }
        let header = |e: Error| e.at("Failed to update the image header");
        let steps = u64::from(version != h.version) + u64::from(bits != h.refcount_bits());
        let mut step = 0;
        let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * WHOLE);
        if version > h.version {
            self.alone(|t, file| {
                t.commit(file)?;
                if !t.snapshots.is_empty() {
                    // Version 3 needs more in each of them.
                    let list = t.snapshots.clone();
                    super::snapshot::store(t, file, list).map_err(|(_, e)| e.at("Failed to update the snapshot table"))?;
                }
                change(t, file, |h| h.version = version).map_err(header)
            })?;
            tell(1, 1);
            step += 1;
        }
        let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * WHOLE);
        if bits != h.refcount_bits() {
            if version < 3 && bits != 16 {
                return Err(Error::invalid(
                    "Refcount widths other than 16 bits require compatibility level 1.1 or above (use compat=1.1 or greater)",
                ));
            }
            self.alone(|t, file| wider(t, file, bits.trailing_zeros(), &mut tell))?;
            step += 1;
        }
        if raw != was_raw || c.data_file.is_some() {
            self.alone(|t, file| {
                t.commit(file)?;
                change(t, file, |h| {
                    if !raw {
                        h.autoclear &= !autoclear::DATA_FILE_RAW;
                    }
                    if let Some(name) = &c.data_file {
                        h.data_file = Some(name.clone()).filter(|n| !n.is_empty());
                    }
                })
                .map_err(header)
            })?;
        }
        if (c.backing_file.is_some() || c.backing_format.is_some()) && (c.backing_file != h.backing_file || c.backing_format != h.backing_format) {
            return Err(Error::invalid("Cannot amend the backing file").hint("You can use 'qemu-img rebase' instead.\n"));
        }
        let was_lazy = h.compatible & compatible::LAZY_REFCOUNTS != 0;
        if let Some(lazy) = c.lazy_refcounts.filter(|&l| l != was_lazy) {
            if lazy && version < 3 {
                return Err(Error::invalid("Lazy refcounts only supported with compatibility level 1.1 and above (use compat=1.1 or greater)"));
            }
            self.alone(|t, file| {
                t.commit(file)?;
                if !lazy {
                    t.clean(file).map_err(|e| e.at("Failed to make the image clean"))?;
                }
                change(t, file, |h| h.compatible ^= compatible::LAZY_REFCOUNTS).map_err(header)?;
                t.lazy = None;
                Ok(())
            })?;
        }
        if let Some(size) = c.size.filter(|&s| s != 0) {
            self.resize(size, Preallocation::Off)?;
        }
        if version < h.version {
            let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * WHOLE);
            // What is damaged has been said already.
            self.older(&mut tell).map_err(|e| if e.corrupt { e.at(ZEROS) } else { e })?;
        }
        Ok(())
    }

    /// From version 3 to 2, which has no way of saying that something is zeros.
    fn older(&self, tell: Progress) -> Result<()> {
        let no = |text: &str| Err(Error::new(ENOTSUP, text));
        let h = self.header();
        if h.refcount_order != 4 {
            return no("compat=0.10 requires refcount_bits=16");
        }
        if h.has_data_file() {
            return no("Cannot downgrade an image with a data file");
        }
        if self.snapshots().iter().any(|s| s.state_size > u64::from(u32::MAX) || s.disk_size != h.size) {
            return no("Internal snapshots prevent downgrade of image");
        }
        self.alone(|t, file| t.commit(file).and_then(|()| t.clean(file)).map_err(|e| e.at("Failed to make the image clean")))?;
        let other = self.header().incompatible & !incompatible::COMPRESSION;
        if other != 0 {
            return Err(Error::new(ENOTSUP, format!("Cannot downgrade an image with incompatible features {other:#x} set")));
        }
        let backed = self.backing().is_some();
        let crypt = self.crypt.as_deref();
        // As a guest reads them: in an encrypted disk, others would be noise.
        let zeros = |file: &dyn Bytes, host: u64, guest: u64, len: u64| match crypt {
            None => file.zero(host, len, Zeros::default()),
            Some(c) => c.write(file, host, guest, &[&vec![0; len as usize]]),
        };
        // What costs nothing to write goes where it was.
        let how = Older { backed, stays: backed || crypt.is_none(), placed: crypt.is_some(), zeros: &zeros };
        self.alone(|t, file| {
            t.commit(file)?;
            // All of them are read once before anything changes.
            l1s_fit(t, file)?;
            let zstd = t.header.incompatible & incompatible::COMPRESSION != 0;
            let mut places = HashMap::new();
            each_table(t, file, crypt.is_some(), &mut |_, _| {}, &mut |t, (table, place)| {
                // The same zeros are encrypted in another way in each place.
                if crypt.is_some() && places.insert(table, place).is_some_and(|other| other != place) {
                    return Err(Error::invalid(format!("L2 table {table:#x} is in two places of the disk; the image has to be checked first")));
                }
                for i in 0..if zstd { t.header.l2_entries() } else { 0 } {
                    if kind(t.entry_in(file, table, i)?.0, false) == Kind::Compressed {
                        return Err(Error::new(ENOTSUP, "Cannot downgrade an image with zstd compression type and existing compressed clusters"));
                    }
                }
                Ok(())
            })?;
            zeros_out(t, file, &how, tell).map_err(|e| if e.message().is_empty() { e.at(ZEROS) } else { e })?;
            // With lazy refcounts, what took room may have left them behind once more.
            t.clean(file).map_err(|e| e.at("Failed to make the image clean"))?;
            change(t, file, |h| {
                (h.version, h.incompatible, h.compatible, h.autoclear, h.compression) = (2, 0, 0, 0, 0);
                h.unknown_fields.clear();
            })
            .map_err(|e| e.at("Failed to update the image header"))
        })
    }
}

/// Puts zeros in a file: the place there, that in the disk, and how many.
type ZerosAt<'a> = &'a dyn Fn(&dyn Bytes, u64, u64, u64) -> Result<()>;

/// How the zeros of an image are written out.
struct Older<'a> {
    /// Something is behind it, and would show.
    backed: bool,
    /// They are written in the cluster that is set apart for them.
    stays: bool,
    /// It matters which place of the disk they are of.
    placed: bool,
    zeros: ZerosAt<'a>,
}

/// Gets where a table of L2 is, and its place in that of L1.
type OfTable<'a> = &'a mut dyn FnMut(&mut Tables, (u64, u64)) -> Result<()>;

/// Each table of L2 of the disk and of every snapshot, once; `placed`: once for each place that it has, and then `what` has to refuse the second one, as a
/// damaged table of L1 may name the same in all of its places. `tell` hears of each place in those of L1. No more than one of these is in memory.
fn each_table(t: &mut Tables, file: &dyn Bytes, placed: bool, tell: Progress, what: OfTable) -> Result<()> {
    let all = t.l1.len() as u64 + t.snapshots.iter().map(|s| u64::from(s.l1_size)).sum::<u64>();
    let (mut seen, mut done, mut steps) = (HashSet::new(), 0, Steps::of(file)?);
    for i in 0..=t.snapshots.len() {
        let l1 = if i == 0 {
            t.l1.clone()
        } else {
            let s = t.snapshots[i - 1].clone();
            steps.take(s.l1_size.into())?;
            load_l1(t, file, &s).map_err(|e| if e.message().is_empty() { e.at(ZEROS) } else { e.after(ZEROS) })?
        };
        for (place, entry) in (0..).zip(l1) {
            let table = entry & OFFSET;
            if !table.is_multiple_of(t.header.cluster()) {
                return Err(Error::corrupt(format!("L2 table offset {table:#x} unaligned (L1 index: {})", hex(place))));
            }
            if table != 0 && seen.insert((table, if placed { place } else { 0 })) {
                steps.take(t.header.l2_entries())?;
                what(t, (table, place))?;
            }
            done += 1;
            tell(done, all);
        }
    }
    Ok(())
}

/// Whether the tables of L1 fit in the file one beside the other. If they do not, they are on top of each other, and to read all of them could take for ever.
fn l1s_fit(t: &Tables, file: &dyn Bytes) -> Result<()> {
    let mut room = file.len()?.next_multiple_of(t.header.cluster());
    for s in &t.snapshots {
        s.l1_is_right(&t.header).map_err(|e| e.after(ZEROS))?;
        room = room.checked_sub(u64::from(s.l1_size) * 8).ok_or_else(|| Error::invalid("The L1 tables of the snapshots do not fit in the file").after(ZEROS))?;
    }
    Ok(())
}

const ZEROS: &str = "Failed to turn zero into data clusters";

/// Every cluster that says "zeros" has them written, or is let go if nothing is behind it. Each table is changed where it is: so whoever shares it sees it too.
fn zeros_out(t: &mut Tables, file: &dyn Bytes, how: &Older, tell: Progress) -> Result<()> {
    each_table(t, file, how.placed, tell, &mut |t, table| zeros_out_of(t, file, table, how))?;
    t.commit(file)
}

fn zeros_out_of(t: &mut Tables, file: &dyn Bytes, (table, place): (u64, u64), how: &Older) -> Result<()> {
    let (bits, cluster) = (t.header.cluster_bits, t.header.cluster());
    // As many have the table, so many have each of its clusters.
    let users = t.refs.get(file, table >> bits)?;
    if users > t.snapshots.len() as u64 + 1 {
        return Err(Error::invalid("An L2 table says that it has more users than there are; the image has to be checked first").after(ZEROS));
    }
    for i in 0..t.header.l2_entries() {
        let old = t.entry_in(file, table, i)?.0;
        let what = kind(old, false);
        if !matches!(what, Kind::Zero | Kind::ZeroAllocated) {
            continue;
        }
        let host = old & OFFSET;
        if !host.is_multiple_of(cluster) {
            let index = i % (t.l2.size() / t.entry_size());
            return Err(Error::corrupt(format!("Cluster allocation offset {host:#x} unaligned (L2 offset: {table:#x}, L2 index: {})", hex(index))));
        }
        let guest = (place * t.header.l2_entries() + i) << bits;
        let new = if how.stays && what == Kind::ZeroAllocated && t.refs.get(file, host >> bits)? == users {
            t.overlap(file, host, cluster)?;
            (how.zeros)(file, host, guest, cluster)?;
            host
        } else if !how.backed {
            0
        } else {
            // There is none, or somebody else has data in it.
            let at = t.allocate(file, 1)?;
            let mut put = || {
                t.overlap(file, at, cluster)?;
                (how.zeros)(file, at, guest, cluster)?;
                t.refs.change(file, at >> bits, users as i64 - 1)
            };
            if let Err(e) = put() {
                t.undo(file, at, cluster);
                return Err(e);
            }
            at
        };
        t.set_entry_in(file, table, i, new | if new != 0 && users == 1 { COPIED } else { 0 }, 0)?;
        if host != 0 && new != host {
            for _ in 0..users {
                t.free(host, cluster, true);
            }
        }
        if t.full() {
            t.commit(file)?;
        }
    }
    Ok(())
}

/// The parts of a step: with a thousand, a sixteenth would not be exact.
const WHOLE: u64 = 1 << 20;

fn step_of(step: u64, done: u64, all: u64) -> u64 {
    step * WHOLE + if all == 0 { WHOLE } else { (u128::from(done) * u128::from(WHOLE) / u128::from(all)) as u64 }
}

/// Another header, on the drive when it returns.
fn change(t: &mut Tables, file: &dyn Bytes, what: impl FnOnce(&mut Header)) -> Result<()> {
    let was = t.header.clone();
    what(&mut t.header);
    t.write_header(file).inspect_err(|_| t.header = was)
}

/// Refcounts of another width, in new blocks beside the old ones. The header is what changes from one to the other.
fn wider(t: &mut Tables, file: &dyn Bytes, order: u32, tell: Progress) -> Result<()> {
    t.commit(file)?;
    t.refs.all_there(file)?;
    let mut new = Wider { order, blocks: Vec::new(), taken: 0, at: 0, len: 0 };
    if let Err(e) = new.make(t, file, tell) {
        let cluster = t.header.cluster();
        for b in new.blocks.into_iter().filter(|&b| b != 0) {
            t.undo(file, b, cluster);
        }
        if new.at != 0 {
            t.undo(file, new.at, new.len);
        }
        return Err(e);
    }
    t.commit(file)?;
    let old: Vec<u64> = t.refs.table().iter().map(|b| b & REFTABLE_OFFSET).filter(|&b| b != 0).collect();
    let (old_at, old_len) = (t.header.reftable_at, u64::from(t.header.reftable_clusters) * t.header.cluster());
    file.sync()?;
    change(t, file, |h| {
        (h.refcount_order, h.reftable_at, h.reftable_clusters) = (order, new.at, (new.len / h.cluster()) as u32);
    })
    .map_err(|e| e.at("Failed to update the qcow2 header"))?;
    t.refs = Refs::load(&t.header, file, 1 << 20)?;
    for b in old {
        t.release(b, t.header.cluster());
    }
    t.release(old_at, old_len);
    t.commit(file)
}

const UNSOUND: &str = "The refcounts are not those of this file; the image has to be checked first";

struct Wider {
    order: u32,
    /// Where each new block goes. 0: it would count nothing.
    blocks: Vec<u64>,
    taken: u64,
    /// The table, and its bytes.
    at: u64,
    len: u64,
}

impl Wider {
    fn make(&mut self, t: &mut Tables, file: &dyn Bytes, tell: Progress) -> Result<()> {
        let cluster = t.header.cluster();
        // Each new block and the table are counted by the old ones, which may need one more for it, and that has to be counted by the new ones too: so all is
        // gone through again until nothing else is needed. At least once more, and once to write them.
        let mut walk = 0;
        loop {
            let mut more = false;
            let all = (walk + 2).max(3);
            self.walk(t, file, (walk, all), tell, &mut |new, t, _, nth, used| {
                let nth = nth as usize;
                if !used || new.blocks.get(nth).is_some_and(|&b| b != 0) {
                    return Ok(());
                }
                if new.blocks.len() <= nth {
                    let len = (nth + 1).next_multiple_of(cluster as usize / 8);
                    if len as u64 * 8 > MAX_REFTABLE_BYTES {
                        return Err(Error::new(ENOTSUP, "This operation would make the refcount table grow beyond the maximum size supported, aborting"));
                    }
                    new.blocks.resize(len, 0);
                }
                // With one old block for many places, there would be no end of new ones.
                if (new.taken + 1) * cluster > file.len()?.saturating_add(16 << 20) {
                    return Err(Error::invalid(UNSOUND));
                }
                new.blocks[nth] = t.allocate(file, 1).map_err(|e| e.at("Failed to allocate refblock"))?;
                new.taken += 1;
                more = true;
                Ok(())
            })?;
            walk += 1;
            if !more {
                break;
            }
            // Each time there is much less to add. If not, what counts one place counts others with it.
            if walk > 16 {
                return Err(Error::invalid(UNSOUND));
            }
            if self.at != 0 {
                t.undo(file, std::mem::take(&mut self.at), self.len);
            }
            self.len = self.blocks.len() as u64 * 8;
            self.at = t.allocate(file, self.len / cluster).map_err(|e| e.at("Failed to allocate the new reftable"))?;
        }
        if self.at == 0 {
            // Not even the header is in use.
            return Err(Error::invalid(UNSOUND));
        }
        let mut b = vec![0; cluster as usize];
        self.walk(t, file, (walk, walk + 1), tell, &mut |new, t, order, nth, _| {
            let Some(&at) = new.blocks.get(nth as usize).filter(|&&at| at != 0) else { return Ok(()) };
            let per = (cluster * 8) >> order;
            b.fill(0);
            each_used(t, file, nth * per, (nth + 1) * per, &mut |c, n| {
                set_refcount(&mut b, order, (c % per) as usize, n);
                Ok(())
            })?;
            t.overlap(file, at, cluster).map_err(|e| e.at("Overlap check failed"))?;
            file.write(at, &b).map_err(|e| e.at("Failed to write refblock"))
        })?;
        t.overlap(file, self.at, self.len).map_err(|e| e.at("Overlap check failed"))?;
        file.write(self.at, &bytes_of(&self.blocks)).map_err(|e| e.at("Failed to write the new reftable"))
    }

    /// Goes once through all the refcounts, and calls `done` with the number of each new block and whether it counts anything.
    fn walk(&mut self, t: &mut Tables, file: &dyn Bytes, (walk, all): (u64, u64), tell: Progress, done: Finished) -> Result<()> {
        let per = t.header.block_entries();
        let new = (t.header.cluster() * 8) >> self.order;
        let max = u64::MAX >> (64 - (1u32 << self.order));
        let (cluster, order) = (t.header.cluster(), self.order);
        let (mut nth, mut used) = (0, false);
        let mut i = 0;
        // The table may grow meanwhile.
        while i < t.refs.table().len() as u64 {
            let table = t.refs.table().len() as u64;
            tell(walk * table + i, all * table);
            let (mut c, end) = (i * per, (i + 1) * per);
            while c < end {
                if c / new != nth {
                    done(self, t, order, nth, used)?;
                    (nth, used) = (c / new, false);
                }
                let to = end.min((nth + 1) * new);
                each_used(t, file, c, to, &mut |c, n| {
                    used = true;
                    if n <= max {
                        return Ok(());
                    }
                    let (bits, at) = (1u32 << order, c * cluster);
                    Err(Error::invalid(format!("Cannot decrease refcount entry width to {bits} bits: Cluster at offset {at:#x} has a refcount of {n}")))
                })?;
                c = to;
            }
            i += 1;
        }
        done(self, t, order, nth, used)?;
        let table = t.refs.table().len() as u64;
        tell((walk + 1) * table, all * table);
        Ok(())
    }
}

type Finished<'a> = &'a mut dyn FnMut(&mut Wider, &mut Tables, u32, u64, bool) -> Result<()>;

/// Tells `each` of the clusters between those two whose refcount is not 0.
fn each_used(t: &mut Tables, file: &dyn Bytes, mut c: u64, to: u64, each: &mut dyn FnMut(u64, u64) -> Result<()>) -> Result<()> {
    let (order, per_block) = (t.header.refcount_order, t.header.block_entries());
    while c < to {
        let Some(b) = t.refs.page_of(file, c)? else {
            c = (c / per_block + 1) * per_block;
            continue;
        };
        let per = (b.len() as u64 * 8) >> order;
        let end = to.min((c / per + 1) * per);
        if b.iter().any(|&b| b != 0) {
            for c in c..end {
                let n = refcount(b, order, (c % per) as usize);
                if n != 0 {
                    each(c, n)?;
                }
            }
        }
        c = end;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::tests::{Shape, blank, open};
    use super::*;
    use crate::memory::Memory;
    use std::sync::Arc;

    /// A table of L1 as long as the format allows, that names the same table of L2 in all of its places.
    #[test]
    fn a_table_with_many_places_is_looked_at_once() {
        const PLACES: u64 = (32 << 20) / 8;
        let small = Shape { version: 3, cluster_bits: 9, order: 4, extended: false, lazy: false, size: 1 << 20 };
        let m = Arc::new(Memory::from_vec(&blank(small)));
        let i = open(&m, true, false).unwrap();
        i.zero(0, 512, Zeros::default()).unwrap();
        i.close().unwrap();
        let i = open(&m, true, false).unwrap();
        i.alone(|t, file| {
            let table = t.l1[0];
            assert!(table & OFFSET != 0);
            t.l1 = vec![table; PLACES as usize];
            let (mut looked, mut told) = (0, 0);
            each_table(t, file, false, &mut |_, _| told += 1, &mut |_, (_, place)| {
                looked += 1;
                assert_eq!(place, 0);
                Ok(())
            })?;
            assert_eq!((looked, told), (1, PLACES));
            // Where the place matters, the second one ends it.
            looked = 0;
            let ended = each_table(t, file, true, &mut |_, _| {}, &mut |_, (_, place)| {
                looked += 1;
                if place == 0 { Ok(()) } else { Err(Error::code(EINVAL)) }
            });
            assert!(ended.is_err() && looked == 2);
            t.l1 = vec![table; 1];
            Ok(())
        })
        .unwrap();
    }
}
