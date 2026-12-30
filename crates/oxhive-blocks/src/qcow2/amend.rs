// From: block/qcow2.c, block/qcow2-refcount.c, block/qcow2-cluster.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Changes how an image is kept, with what a guest reads as it was.

use super::Image;
use super::check::counts::set_refcount;
use super::format::*;
use super::refs::Refs;
use super::tables::{Tables, bytes_of};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::node::{Node, Preallocation};
use crate::{Error, Result};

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
        let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * 1000);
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
        let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * 1000);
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
            let mut tell = |done: u64, all: u64| progress(step_of(step, done, all), steps.max(1) * 1000);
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
        // The tables of the snapshots are not changed here, so none may have zeros of its own.
        self.alone(|t, file| {
            for s in t.snapshots.clone() {
                let mut l1 = vec![0; s.l1_size as usize * 8];
                file.read(s.l1_at, &mut l1)?;
                for table in super::tables::numbers(&l1) {
                    let table = table & OFFSET;
                    if table == 0 || t.l1.iter().any(|e| e & OFFSET == table) {
                        continue;
                    }
                    for i in 0..t.header.l2_entries() {
                        if matches!(kind(t.entry_in(file, table, i)?.0, false), Kind::Zero | Kind::ZeroAllocated) {
                            return Err(Error::new(ENOTSUP, "An image with zero clusters in its snapshots cannot be downgraded yet"));
                        }
                    }
                }
            }
            Ok(())
        })?;
        self.write_zeros_out(tell).map_err(|e| e.at("Failed to turn zero into data clusters"))?;
        self.alone(|t, file| {
            t.commit(file)?;
            if t.header.incompatible & incompatible::COMPRESSION != 0 {
                let clusters = t.l1.len() as u64 * t.header.l2_entries();
                let mut c = 0;
                while c < clusters {
                    if t.table_of(c)? == 0 {
                        c += t.header.l2_entries();
                        continue;
                    }
                    if kind(t.entry(file, c)?.0, false) == Kind::Compressed {
                        return Err(Error::new(ENOTSUP, "Cannot downgrade an image with zstd compression type and existing compressed clusters"));
                    }
                    c += 1;
                }
            }
            change(t, file, |h| {
                (h.version, h.incompatible, h.compatible, h.autoclear, h.compression) = (2, 0, 0, 0, 0);
                h.unknown_fields.clear();
            })
            .map_err(|e| e.at("Failed to update the image header"))
        })
    }

    /// Every cluster that says "zeros" has them written, or is let go if nothing is behind it.
    fn write_zeros_out(&self, tell: Progress) -> Result<()> {
        let (cluster, per, clusters) = {
            let t = self.lock();
            (t.header.cluster(), t.header.l2_entries(), t.l1.len() as u64 * t.header.l2_entries())
        };
        let zeros = vec![0; cluster as usize];
        let mut c = 0;
        while c < clusters {
            let what = {
                let mut t = self.lock();
                if t.table_of(c)? == 0 { None } else { Some(kind(t.entry(&*self.file, c)?.0, false)) }
            };
            match what {
                None => {
                    c = (c / per + 1) * per;
                    tell(c.min(clusters), clusters);
                    continue;
                }
                Some(Kind::Zero) if self.backing().is_none() => self.alone(|t, file| t.set_entry(file, c, 0, 0))?,
                Some(Kind::Zero | Kind::ZeroAllocated) => self.write(c * cluster, &zeros)?,
                Some(_) => {}
            }
            c += 1;
        }
        self.flush()
    }
}

fn step_of(step: u64, done: u64, all: u64) -> u64 {
    step * 1000 + if all == 0 { 1000 } else { (u128::from(done) * 1000 / u128::from(all)) as u64 }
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
