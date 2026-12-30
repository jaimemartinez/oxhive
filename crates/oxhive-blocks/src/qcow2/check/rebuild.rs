// From: block/qcow2-refcount.c of QEMU 10.0.16, under the licence that is written in check.rs
// Copyright (c) 2004-2006 Fabrice Bellard
//! New refcounts from what was counted, when those of the image cannot be mended. The places are chosen as QEMU does. The old ones stay as they are, and count
//! until one write of the header changes to the new ones.

use super::counts::{Counts, set_refcount};
use super::{Check, Fix, MOST, Report};
use crate::error::{code::*, strerror};
use crate::qcow2::format::MAX_REFTABLE_BYTES;
use crate::{Error, Result};

/// `n` free clusters together, from `from` on, that are used from now on. `from` stays at the first gap, however small.
fn take(counts: &mut Counts, n: u64, from: &mut u64) -> Result<u64> {
    let (mut at, mut free) = (*from, 0);
    let mut gap = false;
    while at < counts.len() && free < n {
        if counts.get(at) == 0 {
            free += 1;
            if !gap {
                *from = at;
                gap = true;
            }
        } else {
            free = 0;
        }
        at += 1;
    }
    let first = at - free;
    if first + n > MOST {
        return Err(Error::code(EFBIG));
    }
    counts.grow(first + n);
    for c in first..first + n {
        counts.set(c, 1);
    }
    Ok(first)
}

/// Sees to it that the refcounts of the clusters `first..end` have a block. Returns whether the table is longer than before.
fn blocks(counts: &mut Counts, per_block: u64, per_cluster: u64, first: u64, mut end: u64, table: &mut Vec<u64>) -> Result<bool> {
    let (mut at, mut from, mut longer) = (first, 0, false);
    while let Some(used) = counts.next(at, end) {
        let index = (used / per_block) as usize;
        let start = index as u64 * per_block;
        if table.get(index).is_none_or(|&b| b == 0) {
            // One that is before it would change what an earlier block says.
            from = from.max(start);
            let block = take(counts, 1, &mut from)?;
            end = end.max(block + 1);
            if table.len() <= index {
                table.resize((index as u64 + 1).next_multiple_of(per_cluster) as usize, 0);
                if table.len() as u64 > MAX_REFTABLE_BYTES / 8 {
                    return Err(Error::code(EFBIG));
                }
                longer = true;
            }
            table[index] = block;
        }
        at = start + per_block;
    }
    Ok(longer)
}

impl Check<'_> {
    pub(super) fn rebuild(&mut self) -> Result<()> {
        let old = self.report.clone();
        (self.say)("Rebuilding refcount structure");
        if !self.added.is_empty() {
            // The file is longer than when it was gone through, so it has places now that were after its end, and nothing new may go there.
            let fix = std::mem::replace(&mut self.fix, Fix::No);
            // It was all said the first time. What this keeps has no size, so nothing stays in memory.
            let say = std::mem::replace(&mut self.say, Box::leak(Box::new(|_: &str| {})));
            self.counts.clear();
            self.counts.grow(self.len.div_ceil(self.h.cluster()));
            let done = self.one_by_one();
            (self.fix, self.say, self.report) = (fix, say, old.clone());
            done?;
        }
        let first = match self.new_refcounts() {
            // Blocks that are far beyond everything else need a table larger than one may be. Without them the rest can be mended.
            Err(e) if e.code == EFBIG && !self.added.is_empty() => {
                for c in std::mem::take(&mut self.added) {
                    self.counts.set(c, self.counts.get(c).saturating_sub(1));
                }
                self.new_refcounts()
            }
            how => how,
        };
        first.inspect_err(|e| (self.say)(&format!("ERROR writing the new refcounts: {}", strerror(e.code))))?;
        // They are counted again: the old ones are used by nobody now.
        let fix = std::mem::replace(&mut self.fix, Fix::No);
        (self.report.corruptions, self.report.leaks) = (0, 0);
        (self.quiet, self.odd, self.rebuild) = (false, true, false);
        self.len = self.file.len()?;
        self.counts.clear();
        self.counts.grow(self.len.div_ceil(self.h.cluster()));
        self.one_by_one()?;
        self.fix = fix;
        let saved = std::mem::take(&mut self.report);
        self.highest = self.compare(Fix::Leaks)?;
        if self.rebuild {
            (self.say)("ERROR rebuilt refcount structure is still broken");
        }
        self.t.commit(self.file)?;
        let fresh: Report = std::mem::replace(&mut self.report, saved);
        let r = &mut self.report;
        r.corruptions_fixed += old.corruptions.saturating_sub(r.corruptions);
        r.leaks_fixed += old.leaks.saturating_sub(r.leaks);
        r.leaks += fresh.leaks;
        // The original forgets these, and says that all is right.
        r.corruptions += fresh.corruptions;
        Ok(())
    }

    fn new_refcounts(&mut self) -> Result<()> {
        let (order, cluster) = (self.h.refcount_order, self.h.cluster());
        let (per_block, per_cluster) = (self.h.block_entries(), cluster / 8);
        let mut table = Vec::new();
        let all = self.counts.len();
        blocks(&mut self.counts, per_block, per_cluster, 0, all, &mut table)?;
        let table_at = loop {
            let n = table.len() as u64 / per_cluster;
            let at = take(&mut self.counts, n, &mut 0)?;
            // What was taken for a table that was too short is a leak, and it is mended with the others.
            if !blocks(&mut self.counts, per_block, per_cluster, at, at + n, &mut table)? {
                break at;
            }
        };
        let mut b = vec![0; cluster as usize];
        for (i, &at) in table.iter().enumerate().filter(|(_, at)| **at != 0) {
            b.fill(0);
            let first = i as u64 * per_block;
            for from in (first..first + per_block).step_by(64) {
                for (j, &n) in self.counts.group(from).iter().flatten().enumerate() {
                    if n != 0 {
                        set_refcount(&mut b, order, (from - first) as usize + j, n);
                    }
                }
            }
            self.file.write(at * cluster, &b)?;
        }
        for at in &mut table {
            *at *= cluster;
        }
        let bytes: Vec<u8> = table.iter().flat_map(|n| n.to_be_bytes()).collect();
        self.file.write(table_at * cluster, &bytes)?;
        self.file.sync()?;
        let clusters = (table.len() as u64 / per_cluster) as u32;
        let mut h = [0; 12];
        h[..8].copy_from_slice(&(table_at * cluster).to_be_bytes());
        h[8..].copy_from_slice(&clusters.to_be_bytes());
        self.file.write(48, &h)?;
        self.file.sync()?;
        (self.h.reftable_at, self.h.reftable_clusters) = (table_at * cluster, clusters);
        (self.t.header.reftable_at, self.t.header.reftable_clusters) = (table_at * cluster, clusters);
        (self.t.refs.table, self.t.refs.table_at) = (table, table_at * cluster);
        self.t.forget();
        Ok(())
    }
}
