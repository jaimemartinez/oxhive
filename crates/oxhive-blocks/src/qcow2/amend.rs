// From: block/qcow2.c, block/qcow2-refcount.c, block/qcow2-cluster.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Changes how an image is kept, with what a guest reads as it was.

use super::Image;
use super::check::counts::set_refcount;
use super::format::*;
use super::refs::Refs;
use super::snapshot::load_l1;
use super::tables::{Tables, bytes_of};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::node::{Node, Preallocation, Zeros};
use crate::{Error, Result};
use std::collections::HashSet;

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
    pub fn change_keys(&self, change: &crate::crypto::Change, force: bool) -> Result<()> {
        self.may_write()?;
        let h = self.header();
        match (&self.crypt, h.crypto) {
            (Some(crypt), Some((at, len))) => crypt.change_keys(&*self.file, at, len, change, force),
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
            self.older(&mut tell)?;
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
        let (backed, noise) = (self.backing().is_some(), self.crypt.is_some());
        self.alone(|t, file| {
            t.commit(file)?;
            // All of them are read once before anything changes.
            l1s_fit(t, file)?;
            let zstd = t.header.incompatible & incompatible::COMPRESSION != 0;
            each_table(t, file, &mut |_, _| {}, &mut |t, table| {
                for i in 0..if zstd || (noise && backed) { t.header.l2_entries() } else { 0 } {
                    match kind(t.entry_in(file, table, i)?.0, false) {
                        Kind::Compressed if zstd => {
                            return Err(Error::new(ENOTSUP, "Cannot downgrade an image with zstd compression type and existing compressed clusters"));
                        }
                        // Zeros written as they are would not be zeros once decrypted.
                        Kind::Zero | Kind::ZeroAllocated if noise && backed => {
                            return Err(Error::new(ENOTSUP, "Cannot downgrade an encrypted image with a backing file and zero clusters"));
                        }
                        _ => {}
                    }
                }
                Ok(())
            })?;
            zeros_out(t, file, (backed, noise), tell).map_err(|e| if e.message().is_empty() { e.at(ZEROS) } else { e })?;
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

/// Each table of L2 of the disk and of every snapshot, once. `tell` hears of each place in their tables of L1. No more than one of these is in memory.
fn each_table(t: &mut Tables, file: &dyn Bytes, tell: Progress, what: &mut dyn FnMut(&mut Tables, u64) -> Result<()>) -> Result<()> {
    let all = t.l1.len() as u64 + t.snapshots.iter().map(|s| u64::from(s.l1_size)).sum::<u64>();
    let (mut seen, mut done) = (HashSet::new(), 0);
    for i in 0..=t.snapshots.len() {
        let l1 = if i == 0 {
            t.l1.clone()
        } else {
            let s = t.snapshots[i - 1].clone();
            load_l1(t, file, &s).map_err(|e| if e.message().is_empty() { e.at(ZEROS) } else { e.after(ZEROS) })?
        };
        for entry in l1 {
            let table = entry & OFFSET;
            if !table.is_multiple_of(t.header.cluster()) {
                return Err(Error::corrupt(format!("L2 table offset {table:#x} unaligned")));
            }
            if table != 0 && seen.insert(table) {
                what(t, table)?;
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
fn zeros_out(t: &mut Tables, file: &dyn Bytes, how: (bool, bool), tell: Progress) -> Result<()> {
    each_table(t, file, tell, &mut |t, table| zeros_out_of(t, file, table, how))?;
    t.commit(file)
}

fn zeros_out_of(t: &mut Tables, file: &dyn Bytes, table: u64, (backed, noise): (bool, bool)) -> Result<()> {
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
        let new = if !noise && what == Kind::ZeroAllocated && host.is_multiple_of(cluster) && t.refs.get(file, host >> bits)? == users {
            t.overlap(file, host, cluster)?;
            file.zero(host, cluster, Zeros::default())?;
            host
        } else if !backed {
            0
        } else {
            // There is none, or somebody else has data in it.
            let at = t.allocate(file, 1)?;
            let mut put = || {
                t.overlap(file, at, cluster)?;
                file.zero(at, cluster, Zeros::default())?;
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
    let cluster = t.header.cluster();
    let per_block = (cluster * 8) >> order;
    let per_table = cluster / 8;
    let mut slack = 0;
    // The place of the new ones has to be counted by themselves too, and the old ones may grow on the way.
    let (at, blocks, table) = loop {
        let end = last_used(t, file)?;
        let blocks = super::refs::blocks_for(end + slack, cluster, order, false);
        let table = blocks.div_ceil(per_table);
        // Each one is written, also those that count nothing.
        if blocks.saturating_mul(cluster) > file.len()?.saturating_add(16 << 20) {
            return Err(Error::invalid("There are refcounts for much more than the file has; the image has to be checked first"));
        }
        let at = t.allocate(file, blocks + table).map_err(|e| e.at("Failed to allocate the new reftable"))?;
        if last_used(t, file)? <= blocks * per_block {
            break (at, blocks, table);
        }
        t.undo(file, at, (blocks + table) * cluster);
        slack = slack * 2 + 16;
    };
    let done = write_wider(t, file, order, (at, blocks, table), tell);
    if done.is_err() {
        t.undo(file, at, (blocks + table) * cluster);
        return done;
    }
    t.commit(file)?;
    let old: Vec<u64> = t.refs.table().iter().map(|b| b & REFTABLE_OFFSET).filter(|&b| b != 0).collect();
    let (old_at, old_len) = (t.header.reftable_at, u64::from(t.header.reftable_clusters) * cluster);
    file.sync()?;
    change(t, file, |h| {
        (h.refcount_order, h.reftable_at, h.reftable_clusters) = (order, at + blocks * cluster, table as u32);
    })
    .map_err(|e| e.at("Failed to update the qcow2 header"))?;
    t.refs = Refs::load(&t.header, file, 1 << 20)?;
    for b in old {
        t.release(b, cluster);
    }
    t.release(old_at, old_len);
    t.commit(file)
}

fn write_wider(t: &mut Tables, file: &dyn Bytes, order: u32, new: (u64, u64, u64), tell: Progress) -> Result<()> {
    let (at, blocks, table) = new;
    let cluster = t.header.cluster();
    let per_block = (cluster * 8) >> order;
    let max = u64::MAX >> (64 - (1u32 << order));
    let mut b = vec![0; cluster as usize];
    for i in 0..blocks {
        b.fill(0);
        for j in 0..per_block {
            let c = i * per_block + j;
            let n = t.refs.get(file, c)?;
            if n > max {
                return Err(Error::invalid(format!(
                    "Cannot decrease refcount entry width to {} bits: Cluster at offset {:#x} has a refcount of {n}",
                    1u32 << order,
                    c * cluster
                )));
            }
            if n != 0 {
                set_refcount(&mut b, order, j as usize, n);
            }
        }
        file.write(at + i * cluster, &b)?;
        tell(i + 1, blocks);
    }
    let mut entries: Vec<u64> = (0..blocks).map(|i| at + i * cluster).collect();
    entries.resize((table * cluster / 8) as usize, 0);
    file.write(at + blocks * cluster, &bytes_of(&entries)).map_err(|e| e.at("Failed to write the new reftable"))
}

/// The first cluster after all that are in use.
fn last_used(t: &mut Tables, file: &dyn Bytes) -> Result<u64> {
    let per = t.header.block_entries();
    let blocks: Vec<u64> = t.refs.table().iter().enumerate().filter(|(_, b)| **b & REFTABLE_OFFSET != 0).map(|(i, _)| i as u64).collect();
    for i in blocks.into_iter().rev() {
        for c in (i * per..(i + 1) * per).rev() {
            if t.refs.get(file, c)? != 0 {
                return Ok(c + 1);
            }
        }
    }
    Ok(0)
}
