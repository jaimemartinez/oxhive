// From: block/qcow2-refcount.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! Where each cluster of a new image goes. It chooses the same places as QEMU, so that the images are the same byte for byte, but it writes nothing: in a new
//! image every cluster is used once or not at all, and a few runs of clusters say it, however long the disk is.
//!
//! Everything here is in clusters, not in bytes.

use crate::error::code::*;
use crate::qcow2::check::counts::set_refcount;
use crate::qcow2::format::MAX_REFTABLE_BYTES;
use crate::qcow2::refs::blocks_for;
use crate::{Error, Result};

/// Why clusters could not be taken.
enum Stop {
    /// A block of refcounts was made on the way, maybe where they were going to be: they have to be looked for again.
    Again,
    Failed(Error),
}

pub(super) struct Plan {
    cluster_bits: u32,
    order: u32,
    /// The runs that are in use, (first, end), in order, never touching each other.
    used: Vec<(u64, u64)>,
    /// Where the search goes on.
    free: u64,
    /// Where each block of refcounts is. 0: there is none.
    pub reftable: Vec<u64>,
    pub reftable_at: u64,
}

impl Plan {
    /// The header is in cluster 0, the table of refcounts in 1 and its first block in 2.
    pub fn new(cluster_bits: u32, order: u32) -> Self {
        let mut reftable = vec![0; 1 << (cluster_bits - 3)];
        reftable[0] = 2;
        Self { cluster_bits, order, used: vec![(0, 3)], free: 3, reftable, reftable_at: 1 }
    }

    fn cluster(&self) -> u64 {
        1 << self.cluster_bits
    }

    fn per_block(&self) -> u64 {
        (self.cluster() * 8) >> self.order
    }

    /// The first after all that is in use.
    pub fn end(&self) -> u64 {
        self.used.last().map_or(0, |r| r.1)
    }

    /// The first run that ends after `at`.
    fn after(&self, at: u64) -> usize {
        self.used.partition_point(|r| r.1 <= at)
    }

    fn mark(&mut self, first: u64, end: u64) {
        let i = self.used.partition_point(|r| r.1 < first);
        let before = self.used.get(i).is_some_and(|r| r.1 == first);
        let next = i + usize::from(before);
        let after = self.used.get(next).is_some_and(|r| r.0 == end);
        debug_assert!(self.used.get(next).is_none_or(|r| r.0 >= end), "they are free");
        match (before, after) {
            (true, true) => {
                self.used[i].1 = self.used[next].1;
                self.used.remove(next);
            }
            (true, false) => self.used[i].1 = end,
            (false, true) => self.used[next].0 = first,
            (false, false) => self.used.insert(i, (first, end)),
        }
    }

    fn unmark(&mut self, first: u64, end: u64) {
        if first == end {
            return;
        }
        let i = self.after(first);
        let run = self.used[i];
        debug_assert!(run.0 <= first && end <= run.1, "they are in use");
        let left = [(run.0, first), (end, run.1)];
        self.used.splice(i..=i, left.into_iter().filter(|r| r.0 < r.1));
        self.free = self.free.min(first);
    }

    /// `n` free ones together, from where the search was. They are not taken yet.
    fn find(&mut self, n: u64, max: u64) -> Result<u64> {
        let mut at = self.free;
        for run in &self.used[self.after(at)..] {
            if run.0 >= at + n {
                break;
            }
            at = run.1;
        }
        self.free = at + n;
        if self.free - 1 > max >> self.cluster_bits {
            return Err(Error::code(EFBIG));
        }
        Ok(at)
    }

    fn take(&mut self, first: u64, n: u64) -> std::result::Result<(), Stop> {
        let (mut at, end) = (first, first + n);
        while at < end {
            if let Err(stop) = self.block(at) {
                self.unmark(first, at);
                if matches!(stop, Stop::Again) {
                    self.free = self.free.min(first);
                }
                return Err(stop);
            }
            let to = end.min((at / self.per_block() + 1) * self.per_block());
            self.mark(at, to);
            at = to;
        }
        Ok(())
    }

    /// Sees to it that the refcount of that cluster has a block. If one has to be made, whoever asked has to look for its clusters again.
    fn block(&mut self, cluster: u64) -> std::result::Result<(), Stop> {
        let index = cluster / self.per_block();
        if self.reftable.get(index as usize).is_some_and(|&b| b != 0) {
            return Ok(());
        }
        let new = self.find(1, i64::MAX as u64).map_err(Stop::Failed)?;
        if new / self.per_block() == index {
            self.mark(new, new + 1);
        } else {
            self.take(new, 1)?;
        }
        if let Some(b) = self.reftable.get_mut(index as usize) {
            *b = new;
            return Err(Stop::Again);
        }
        // The table is full: a longer one, with the blocks that it needs, goes where nothing is described yet.
        let first = (cluster.max(new) + 1).div_ceil(self.per_block()) * self.per_block();
        self.area(first, 0, false, Some((index as usize, new))).map_err(Stop::Failed)?;
        Err(Stop::Again)
    }

    /// A new table of refcounts at `first`, beyond all that is in use, with blocks for itself and for `more` clusters after it. Returns where those begin.
    pub fn area(&mut self, first: u64, more: u64, exact: bool, with: Option<(usize, u64)>) -> Result<u64> {
        let blocks = blocks_for(first + more, self.cluster(), self.order, !exact);
        let size = if exact { blocks } else { blocks + blocks.div_ceil(2) };
        let size = size.next_multiple_of(self.cluster() / 8);
        if size > MAX_REFTABLE_BYTES / 8 {
            return Err(Error::code(EFBIG));
        }
        let mut table = self.reftable.clone();
        table.resize(size as usize, 0);
        if let Some((index, block)) = with {
            table[index] = block;
        }
        let mut at = first;
        for b in &mut table[(first / self.per_block()) as usize..blocks as usize] {
            if *b == 0 {
                *b = at;
                at += 1;
            }
        }
        let end = at + size * 8 / self.cluster();
        self.mark(first, end);
        let old = (self.reftable_at, self.reftable_at + self.reftable_clusters());
        self.reftable = table;
        self.reftable_at = at;
        self.unmark(old.0, old.1);
        Ok(end)
    }

    pub fn reftable_clusters(&self) -> u64 {
        self.reftable.len() as u64 * 8 / self.cluster()
    }

    /// `n` clusters together.
    pub fn allocate(&mut self, n: u64) -> Result<u64> {
        loop {
            let at = self.find(n, (1 << 56) - 1)?;
            match self.take(at, n) {
                Ok(()) => return Ok(at),
                Err(Stop::Again) => {}
                Err(Stop::Failed(e)) => return Err(e),
            }
        }
    }

    /// As many as are free from `at` on, at most `n`.
    pub fn allocate_at(&mut self, at: u64, n: u64) -> Result<u64> {
        loop {
            let free = match self.used.get(self.after(at)) {
                Some(run) => n.min(run.0.saturating_sub(at)),
                None => n,
            };
            match self.take(at, free) {
                Ok(()) => return Ok(free),
                Err(Stop::Again) => {}
                Err(Stop::Failed(e)) => return Err(e),
            }
        }
    }

    /// The refcounts of the block number `index`.
    pub fn fill(&self, index: u64, block: &mut [u8]) {
        block.fill(0);
        let (first, end) = (index * self.per_block(), (index + 1) * self.per_block());
        for run in &self.used[self.after(first)..] {
            if run.0 >= end {
                break;
            }
            ones(block, self.order, (run.0.max(first) - first) as usize, (run.1.min(end) - first) as usize);
        }
    }
}

/// Refcounts of 1.
fn ones(block: &mut [u8], order: u32, mut from: usize, to: usize) {
    if order < 3 {
        let per = 8 >> order;
        while from < to {
            if from.is_multiple_of(per) && to - from >= per {
                let bytes = (to - from) / per;
                block[from / per..][..bytes].fill([0xff, 0x55, 0x11][order as usize]);
                from += bytes * per;
            } else {
                set_refcount(block, order, from, 1);
                from += 1;
            }
        }
        return;
    }
    let width = 1 << (order - 3);
    for b in block[from * width..to * width].chunks_exact_mut(width) {
        b[width - 1] = 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qcow2::check::counts::refcount;

    #[test]
    fn every_cluster_in_use_has_a_block() {
        for order in 0..=6 {
            let mut p = Plan::new(9, order);
            let mut mine = vec![(0, 1)];
            for i in 0..3000u64 {
                let n = 1 + i * i % 300;
                mine.push((p.allocate(n).unwrap(), n));
            }
            let (at, n) = (p.end() + 5, 700);
            assert_eq!(p.allocate_at(at, n).unwrap(), n);
            mine.push((at, n));
            mine.push((p.reftable_at, p.reftable_clusters()));
            mine.extend(p.reftable.iter().filter(|&&b| b != 0).map(|&b| (b, 1)));
            mine.sort();
            let mut end = 0;
            let mut total = 0;
            for &(at, n) in &mine {
                assert!(at >= end, "two in the same place");
                end = at + n;
                total += n;
            }
            assert_eq!(p.used.iter().map(|r| r.1 - r.0).sum::<u64>(), total);
            let mut block = vec![0; 512];
            let mut counted = 0;
            for (i, _) in p.reftable.iter().enumerate().filter(|(_, b)| **b != 0) {
                p.fill(i as u64, &mut block);
                counted += (0..p.per_block() as usize).map(|j| refcount(&block, order, j)).sum::<u64>();
            }
            assert_eq!(counted, total);
        }
    }
}
