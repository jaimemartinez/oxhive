// From: block/qcow2-refcount.c
// Copyright (c) 2004-2006 Fabrice Bellard
// The whole notices are in NOTICES.md.
//! How many use each cluster of the file, and which are free. The places are chosen as QEMU does, so that both leave the same images. Everything here happens
//! in memory: `Tables::commit` writes it.

use super::cache::{Pages, QuickMap};
use super::check::counts::{refcount, set_refcount};
use super::format::{Header, MAX_REFTABLE_BYTES, REFTABLE_OFFSET, hex};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::{Error, Result};
use std::collections::BTreeSet;

/// The last place where a cluster can be.
pub(crate) const LAST: u64 = (1 << 56) - 1;

const REPEATED: &str = "The same refblock is in several places of the reftable";

pub struct Refs {
    cluster_bits: u32,
    order: u32,
    pub(crate) table: Vec<u64>,
    pub(crate) table_at: u64,
    pub(super) pages: Pages,
    /// Entries of the table that are not in the file yet.
    pub(super) hooks: BTreeSet<usize>,
    /// The whole table is in a new place, and the header does not say so yet.
    pub(super) moved: bool,
    /// Tables that are no longer used: (offset, length).
    pub(super) old: Vec<(u64, u64)>,
    /// No cluster before it is free.
    pub(super) free: u64,
    /// The clusters of the blocks.
    blocks: QuickMap<()>,
}

/// Blocks of refcounts that `clusters` need, counting those that the blocks and their table take.
pub(crate) fn blocks_for(mut clusters: u64, cluster: u64, order: u32, mut generous: bool) -> u64 {
    let per_table = cluster / 8;
    let per_block = (cluster * 8) >> order;
    let (mut table, mut blocks, mut n) = (0, 0u64, 0);
    loop {
        let last = n;
        blocks = (clusters + table + blocks).div_ceil(per_block);
        table = blocks.div_ceil(per_table);
        n = clusters + blocks + table;
        if n == last && generous {
            clusters += table.div_ceil(2);
            n = 0;
            generous = false;
        }
        if n == last {
            return blocks;
        }
    }
}

impl Refs {
    /// Reads the table. The header has been checked.
    pub(crate) fn load(header: &Header, file: &dyn Bytes, cache: usize) -> Result<Self> {
        let mut b = vec![0; header.reftable_clusters as usize * header.cluster() as usize];
        file.event("reftable_load")?;
        file.read(header.reftable_at, &mut b)?;
        let table = b.as_chunks::<8>().0.iter().map(|b| u64::from_be_bytes(*b)).collect();
        let mut r = Self {
            cluster_bits: header.cluster_bits,
            order: header.refcount_order,
            table,
            table_at: header.reftable_at,
            pages: Pages::new("refblock_load", header.cluster(), cache),
            hooks: BTreeSet::new(),
            moved: false,
            old: Vec::new(),
            free: 0,
            blocks: QuickMap::default(),
        };
        r.index_blocks();
        Ok(r)
    }

    pub(crate) fn index_blocks(&mut self) {
        self.blocks = self.table.iter().map(|b| b & REFTABLE_OFFSET).filter(|&b| b != 0).map(|b| (b >> self.cluster_bits, ())).collect();
    }

    fn cluster(&self) -> u64 {
        1 << self.cluster_bits
    }

    fn per_block(&self) -> u64 {
        (self.cluster() * 8) >> self.order
    }

    fn per_page(&self) -> u64 {
        (self.pages.size() * 8) >> self.order
    }

    fn max(&self) -> u64 {
        u64::MAX >> (64 - (1 << self.order))
    }

    pub fn table(&self) -> &[u64] {
        &self.table
    }

    pub(crate) fn is_block(&self, cluster: u64) -> bool {
        self.blocks.contains_key(&cluster)
    }

    /// Whether the table on the drive has no block at all.
    pub(super) fn is_bare(&self) -> bool {
        self.table.iter().enumerate().all(|(i, b)| b & REFTABLE_OFFSET == 0 || self.hooks.contains(&i))
    }

    /// Whether the refcount of a cluster can be had, as far as the table says.
    pub(super) fn has_place(&self, cluster: u64) -> Result<()> {
        self.page(cluster).map(drop)
    }

    /// Where the piece of the block is that has the refcount of a cluster. None: there is no block.
    fn page(&self, cluster: u64) -> Result<Option<u64>> {
        let index = cluster / self.per_block();
        let at = self.table.get(index as usize).map_or(0, |b| b & REFTABLE_OFFSET);
        if at == 0 {
            return Ok(None);
        }
        if !at.is_multiple_of(self.cluster()) {
            return Err(Error::corrupt(format!("Refblock offset {at:#x} unaligned (reftable index: {})", hex(index))));
        }
        Ok(Some(at + cluster % self.per_block() / self.per_page() * self.pages.size()))
    }

    /// The piece of a block that has the refcount of a cluster. None: there is no block.
    pub(super) fn page_of(&mut self, file: &dyn Bytes, cluster: u64) -> Result<Option<&[u8]>> {
        match self.page(cluster)? {
            Some(at) => self.pages.get(file, at).map(Some),
            None => Ok(None),
        }
    }

    /// 0 where there is no block.
    pub fn get(&mut self, file: &dyn Bytes, cluster: u64) -> Result<u64> {
        let Some(at) = self.page(cluster)? else { return Ok(0) };
        let i = (cluster % self.per_page()) as usize;
        Ok(refcount(self.pages.get(file, at)?, self.order, i))
    }

    /// Pieces of blocks that there can be, if each block is in one place of the table.
    fn pieces(&self) -> u64 {
        self.blocks.len() as u64 * (self.cluster() / self.pages.size())
    }

    /// Whether as many as `n` of the clusters before `end` are in use. Yes too, if the table has the same block in several places.
    pub(super) fn at_least(&mut self, file: &dyn Bytes, end: u64, mut n: u64) -> Result<bool> {
        let per = self.per_block();
        let mut c = 0;
        let end = end.min(self.table.len() as u64 * per);
        let (order, per_page, mut left) = (self.order, self.per_page(), self.pieces());
        while c < end && n > 0 {
            let Some(b) = self.page_of(file, c)? else {
                c = (c / per + 1) * per;
                continue;
            };
            let to = end.min((c / per_page + 1) * per_page);
            if b.iter().any(|&b| b != 0) {
                n = n.saturating_sub((c..to).filter(|c| refcount(b, order, (c % per_page) as usize) != 0).count() as u64);
            }
            c = to;
            if left == 0 {
                return Ok(true);
            }
            left -= 1;
        }
        Ok(n == 0)
    }

    /// Where the last cluster in use before `end` ends. What has no block is stepped over whole: a damaged image can have made the file as long as it likes.
    /// If its table has the same block in several places, the answer can be a later one.
    pub(super) fn end_before(&mut self, file: &dyn Bytes, end: u64) -> Result<u64> {
        let per = self.per_block();
        let mut end = end.min(self.table.len() as u64 * per);
        let (order, per_page, mut left) = (self.order, self.per_page(), self.pieces());
        while end > 0 && left > 0 {
            let Some(b) = self.page_of(file, end - 1)? else {
                end = (end - 1) / per * per;
                continue;
            };
            let from = (end - 1) / per_page * per_page;
            if b.iter().any(|&b| b != 0)
                && let Some(c) = (from..end).rev().find(|c| refcount(b, order, (c % per_page) as usize) != 0)
            {
                return Ok(c + 1);
            }
            end = from;
            left -= 1;
        }
        Ok(end)
    }

    /// EINVAL below 0 or above the maximum. The blocks are made when needed.
    pub fn change(&mut self, file: &dyn Bytes, cluster: u64, by: i64) -> Result<()> {
        while !self.add(file, cluster, 1, by)? {}
        Ok(())
    }

    /// The same for `n` of them together, or for none. No: a block had to be made, maybe in the place of these, and nothing was changed.
    pub(super) fn add(&mut self, file: &dyn Bytes, first: u64, n: u64, by: i64) -> Result<bool> {
        let mut at = first;
        let end = first.checked_add(n).ok_or(Error::code(EINVAL))?;
        let stopped = loop {
            if at == end {
                return Ok(true);
            }
            match self.ensure(file, at) {
                Ok(false) => {}
                Ok(true) => {
                    self.free = self.free.min(first);
                    break Ok(false);
                }
                Err(e) => break Err(e),
            }
            let to = end.min((at / self.per_page() + 1) * self.per_page());
            if let Err(e) = self.add_in_page(file, &mut at, to, by) {
                break Err(e);
            }
        };
        let mut back = first;
        while back < at {
            let to = at.min((back / self.per_page() + 1) * self.per_page());
            self.add_in_page(file, &mut back, to, -by)?;
        }
        stopped
    }

    /// Writes what is known of that cluster now, if its block is one that the drive knows already. It still goes with the next batch. Nothing in it is less than
    /// what the drive needs, so at most it leaves clusters without an owner if the power goes.
    pub(super) fn out(&mut self, file: &dyn Bytes, cluster: u64) -> Result<()> {
        let index = (cluster / self.per_block()) as usize;
        match self.page(cluster)? {
            Some(at) if !self.hooks.contains(&index) => file.write(at, self.pages.get(file, at)?),
            _ => Ok(()),
        }
    }

    fn add_in_page(&mut self, file: &dyn Bytes, at: &mut u64, to: u64, by: i64) -> Result<()> {
        let page = self.page(*at)?.ok_or(Error::code(EINVAL))?;
        let (order, max, per) = (self.order, self.max(), self.per_page());
        let b = self.pages.change(file, page)?;
        while *at < to {
            let i = (*at % per) as usize;
            let n = refcount(b, order, i).checked_add_signed(by).filter(|&n| n <= max).ok_or(Error::code(EINVAL))?;
            set_refcount(b, order, i, n);
            if n == 0 {
                self.free = self.free.min(*at);
            }
            *at += 1;
        }
        Ok(())
    }

    /// Where the next search for `n` together ends up. They are not taken yet.
    fn find(&mut self, file: &dyn Bytes, n: u64, max: u64) -> Result<u64> {
        let (mut first, mut at) = (self.free, self.free);
        let (per, order) = (self.per_page(), self.order);
        // The first piece may be gone through from its middle.
        let mut left = self.pieces() + 1;
        while at < first + n {
            let Some(page) = self.page(at)? else {
                // Nothing is described there, so nothing is used, up to the end of the block that it would have.
                at = (at / self.per_block() + 1) * self.per_block();
                continue;
            };
            // With one full block in every place of the table, one write would read thousands of times what the file has.
            left = left.checked_sub(1).ok_or_else(|| Error::corrupt(REPEATED))?;
            let b = self.pages.get(file, page)?;
            let end = (at / per + 1) * per;
            while at < end && at < first + n {
                if refcount(b, order, (at % per) as usize) != 0 {
                    first = at + 1;
                }
                at += 1;
            }
        }
        self.free = first + n;
        if self.free.saturating_sub(1) > max >> self.cluster_bits {
            return Err(Error::code(EFBIG));
        }
        Ok(first)
    }

    /// The first one that nobody uses. It stays so.
    pub(super) fn next(&mut self, file: &dyn Bytes) -> Result<u64> {
        let next = self.find(file, 1, i64::MAX as u64)?;
        self.free = next;
        Ok(next)
    }

    /// Where the first `n` together that nobody uses begin. They stay so.
    pub(super) fn together(&mut self, file: &dyn Bytes, n: u64) -> Result<u64> {
        let free = self.free;
        let first = self.find(file, n, i64::MAX as u64);
        self.free = free;
        first
    }

    /// Makes a longer table now if `n` clusters from `first` on do not fit in this one. Yes: it was made.
    pub(super) fn grow_for(&mut self, file: &dyn Bytes, first: u64, n: u64) -> Result<bool> {
        let end = self.table.len() as u64 * self.per_block();
        if first.saturating_add(n) <= end {
            return Ok(false);
        }
        // The new block goes after what is asked for, so that this stays together.
        self.free = first + n;
        let made = self.ensure(file, first.max(end));
        self.free = self.free.min(first);
        made
    }

    /// Sees to it that the refcount of a cluster has a block. Yes: it was made now.
    fn ensure(&mut self, file: &dyn Bytes, cluster: u64) -> Result<bool> {
        if self.page(cluster)?.is_some() {
            return Ok(false);
        }
        file.event("refblock_alloc")?;
        let index = cluster / self.per_block();
        let new = self.find(file, 1, i64::MAX as u64)?;
        if new == 0 {
            return Err(Error::corrupt("Preventing invalid allocation of refcount block at offset 0"));
        }
        let itself = new / self.per_block() == index;
        if !itself && !self.add(file, new, 1, 1)? {
            return Ok(true);
        }
        self.new_block(new);
        if itself {
            let (order, size, i) = (self.order, self.pages.size(), new % self.per_block());
            let at = (new << self.cluster_bits) + i / self.per_page() * size;
            let i = (i % self.per_page()) as usize;
            set_refcount(self.pages.change(file, at)?, order, i, 1);
        }
        if let Some(b) = self.table.get_mut(index as usize) {
            *b = new << self.cluster_bits;
            self.hooks.insert(index as usize);
            return Ok(true);
        }
        // The table is full: a longer one, with the blocks that it needs, goes where nothing is described yet.
        let first = (cluster.max(new) + 1).div_ceil(self.per_block()) * self.per_block();
        self.area(file, first, 0, false, Some((index as usize, new)))?;
        Ok(true)
    }

    fn new_block(&mut self, cluster: u64) {
        let at = cluster << self.cluster_bits;
        for at in (at..at + self.cluster()).step_by(self.pages.size() as usize) {
            self.pages.fresh(at);
        }
        self.blocks.insert(cluster, ());
    }

    /// A new table of refcounts at the cluster `first`, beyond all that is in use, with blocks for itself and for `more` clusters after it. Returns where those
    /// begin.
    pub(crate) fn area(&mut self, file: &dyn Bytes, first: u64, more: u64, exact: bool, with: Option<(usize, u64)>) -> Result<u64> {
        file.event("reftable_grow")?;
        let blocks = blocks_for(first + more, self.cluster(), self.order, !exact);
        let size = if exact { blocks } else { blocks + blocks.div_ceil(2) };
        let size = size.next_multiple_of(self.cluster() / 8);
        if size > MAX_REFTABLE_BYTES / 8 {
            return Err(Error::code(EFBIG));
        }
        let mut table = self.table.clone();
        table.resize(size as usize, 0);
        if let Some((index, block)) = with {
            table[index] = block << self.cluster_bits;
        }
        let mut at = first;
        let mut new = Vec::new();
        for b in &mut table[(first / self.per_block()) as usize..blocks as usize] {
            if *b & REFTABLE_OFFSET == 0 {
                *b = at << self.cluster_bits;
                new.push(at);
                at += 1;
            }
        }
        for b in new {
            self.new_block(b);
        }
        let end = at + size * 8 / self.cluster();
        self.old.push((self.table_at, self.table.len() as u64 * 8));
        self.table = table;
        self.table_at = at << self.cluster_bits;
        self.moved = true;
        self.hooks.clear();
        if !self.add(file, first, end - first, 1)? {
            return Err(Error::code(EIO));
        }
        Ok(end)
    }

    /// `n` clusters together that nobody uses, no byte of them beyond `max`. Returns the first.
    pub(super) fn allocate(&mut self, file: &dyn Bytes, n: u64, max: u64) -> Result<u64> {
        file.event("cluster_alloc")?;
        loop {
            let at = self.find(file, n, max)?;
            if self.add(file, at, n, 1)? {
                return Ok(at);
            }
        }
    }

    /// Those from `first` on that nobody uses, as far as they are together and at most `n`. Returns how many, which may be none.
    pub(super) fn allocate_at(&mut self, file: &dyn Bytes, first: u64, n: u64) -> Result<u64> {
        loop {
            let mut free = 0;
            while free < n && self.get(file, first + free)? == 0 {
                free += 1;
            }
            // A block that had to be made may be in the way now.
            if free == 0 || self.add(file, first, free, 1)? {
                return Ok(free);
            }
        }
    }

    /// Before going through all the blocks: each one is a cluster of the file, and of no other place in the table. Only so there are no more of them to read
    /// than what the file has, whatever its table says.
    pub(super) fn all_there(&self, file: &dyn Bytes) -> Result<()> {
        let len = file.len()?;
        let mut n = 0;
        for (index, at) in self.table.iter().map(|b| b & REFTABLE_OFFSET).enumerate().filter(|&(_, at)| at != 0) {
            let wrong = if !at.is_multiple_of(self.cluster()) {
                "unaligned"
            } else if at >= len && !self.hooks.contains(&index) {
                "beyond the end of the file"
            } else {
                n += 1;
                continue;
            };
            // As the original finds them when it lets one go: by the block that has the refcount of that one.
            let covering = self.table.get((at >> self.cluster().trailing_zeros()) as usize / self.per_block() as usize).map_or(0, |b| b & REFTABLE_OFFSET);
            return Err(Error::corrupt(if wrong == "unaligned" {
                format!("Refblock offset {at:#x} unaligned (reftable index: {})", hex(index as u64))
            } else if covering == 0 {
                format!("Refblock at {at:#x} is not covered by the refcount structures")
            } else if !covering.is_multiple_of(self.cluster()) {
                format!("Cannot get entry from refcount block cache: Offset {covering:#x} is unaligned")
            } else {
                format!("Refblock offset {at:#x} {wrong} (reftable index: {})", hex(index as u64))
            }));
        }
        if n > self.blocks.len() { Err(Error::corrupt(REPEATED)) } else { Ok(()) }
    }

    /// The blocks that say nothing but of themselves: (index in the table, offset).
    pub(super) fn idle(&mut self, file: &dyn Bytes) -> Result<Vec<(usize, u64)>> {
        let (per, per_block, size, order) = (self.per_page(), self.per_block(), self.pages.size(), self.order);
        self.all_there(file)?;
        let mut found = Vec::new();
        for i in 0..self.table.len() {
            let at = self.table[i] & REFTABLE_OFFSET;
            if at == 0 {
                continue;
            }
            let itself = at >> self.cluster_bits;
            let mut used = false;
            for p in 0..per_block / per {
                let b = self.pages.get(file, at + p * size)?;
                let first = i as u64 * per_block + p * per;
                if (0..per).any(|k| refcount(b, order, k as usize) != 0 && first + k != itself) {
                    used = true;
                    break;
                }
            }
            if !used {
                found.push((i, at));
            }
        }
        Ok(found)
    }

    pub(super) fn point(&mut self, index: usize, at: u64) {
        self.table[index] = at;
        self.hooks.insert(index);
    }

    /// The table no longer points to it, on the drive either. Yes: it was the one that counted itself.
    pub(super) fn dropped(&mut self, index: usize, at: u64) -> bool {
        self.pages.drop_range(at, self.cluster());
        self.blocks.remove(&(at >> self.cluster_bits));
        self.free = self.free.min(index as u64 * self.per_block());
        (at >> self.cluster_bits) / self.per_block() == index as u64
    }

    pub(super) fn forget(&mut self) {
        self.pages.forget();
        self.hooks.clear();
        self.moved = false;
        self.free = 0;
        self.index_blocks();
    }
}
