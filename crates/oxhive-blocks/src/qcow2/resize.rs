// From: block/qcow2.c of QEMU 10.0.16, under the licence that is written in check.rs
// Copyright (c) 2004-2006 Fabrice Bellard
//! A longer or a shorter disk.
//!
//! The size changes with one write of the header, at the end: what a longer disk needs is made before, where nobody sees it yet, and what a shorter one leaves
//! is let go after. So a power cut leaves the old disk whole, or the new one.

use super::format::*;
use super::snapshot::{count_down, runs_down, runs_up, switch, tree_down};
use super::tables::Tables;
use super::Image;
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::node::{Preallocation, Zeros};
use crate::{Error, Result};

impl Image {
    pub(crate) fn resize_to(&self, len: u64, how: Preallocation) -> Result<()> {
        self.may_write()?;
        if !len.is_multiple_of(512) {
            return Err(Error::invalid("The new size must be a multiple of 512"));
        }
        let old = {
            let t = self.lock();
            if !t.snapshots.is_empty() && t.header.version < 3 {
                return Err(Error::new(ENOTSUP, "Can't resize a v2 image which has snapshots"));
            }
            if t.header.bitmaps.is_some() && len < t.header.size {
                // What is cut off reads as zeros if the disk grows again, and no bitmap would say that it changed.
                return Err(Error::new(ENOTSUP, "Cannot shrink an image that keeps bitmaps"));
            }
            if t.header.l1_needed(len) > MAX_L1_BYTES / 8 {
                return Err(Error::code(EFBIG).at("Failed to grow the L1 table"));
            }
            t.header.size
        };
        if len < old && how != Preallocation::Off {
            return Err(Error::invalid("Preallocation can't be used for shrinking an image"));
        }
        let _quiet = self.quiet();
        let r = if len < old { self.shorter(len) } else { self.longer(old, len, how) };
        self.wrote_to(self.file.len()?);
        self.seen(r)
    }

    fn shorter(&self, len: u64) -> Result<()> {
        let mut t = self.lock();
        let r = shorten(&mut t, &*self.file, len).and_then(|()| t.fewer_blocks(&*self.file));
        self.resized(t.header.size);
        r?;
        if let Some(data) = &self.data {
            data.set_len(len)?;
        }
        // What is free at the end goes back. If it cannot, it is room and nothing else.
        let bits = t.header.cluster_bits;
        let mut end = self.file.len()?.div_ceil(1 << bits);
        let whole = end;
        while end > 1 && t.refs.get(&*self.file, end - 1)? == 0 {
            end -= 1;
        }
        if end < whole
            && let Err(e) = self.file.set_len(end << bits)
        {
            crate::error::warn(format!("Failed to truncate the tail of the image: {e}"));
        }
        Ok(())
    }

    fn longer(&self, old: u64, len: u64, how: Preallocation) -> Result<()> {
        let file = &*self.file;
        {
            let mut t = self.lock();
            self.live.begin_all(&t, file)?;
            longer_l1(&mut t, file, len)?;
            // From here on everything takes the new size, but the image does not say it yet.
            t.header.size = len;
        }
        self.resized(len);
        let r = self.fill_new(old, len, how).and_then(|()| {
            let mut t = self.lock();
            t.commit(file)?;
            file.write(24, &len.to_be_bytes())?;
            file.sync()
        });
        if r.is_ok() {
            self.live.longer(&self.header());
        } else {
            self.lock().header.size = old;
            self.resized(old);
        }
        r
    }

    /// What a guest will read between the old end and the new one is zeros, whatever there was.
    fn fill_new(&self, old: u64, len: u64, mut how: Preallocation) -> Result<()> {
        let (cluster, raw) = {
            let h = &self.lock().header;
            (h.cluster(), h.autoclear & autoclear::DATA_FILE_RAW != 0)
        };
        if let Some(data) = &self.data {
            data.set_len(len)?;
            if raw && how == Preallocation::Off {
                how = Preallocation::Metadata;
            }
        }
        let whole = old.next_multiple_of(cluster).min(len);
        if old < whole && !self.reads_as_zeros(old, whole - old)? {
            self.zero_inner(old, whole - old, Zeros::default())?;
        }
        if whole < len && self.behind().is_some_and(|b| b.len() > old) {
            self.zero_inner(whole, len - whole, Zeros::default())?;
        }
        if how != Preallocation::Off {
            self.set_apart(old - old % cluster, len, how)?;
        }
        Ok(())
    }

    /// A place for each cluster between those that has none. What was in that place before is not seen.
    fn set_apart(&self, from: u64, to: u64, how: Preallocation) -> Result<()> {
        let file = &*self.file;
        let mut t = self.lock();
        let (bits, per) = (t.header.cluster_bits, t.header.l2_entries());
        let end = to.div_ceil(1 << bits);
        let mut c = from >> bits;
        let map = if t.header.extended_l2() { 0xffff_ffff } else { 0 };
        while c < end {
            let old = t.entry(file, c)?.0;
            if let Some(data) = &self.data {
                if kind(old, true) == Kind::Unallocated {
                    t.set_entry(file, c, c << bits | COPIED, map)?;
                    if how != Preallocation::Metadata {
                        data.zero(c << bits, 1 << bits, Zeros::default())?;
                    }
                }
                c += 1;
            } else if matches!(kind(old, false), Kind::Unallocated | Kind::Zero) {
                let most = (per - c % per).min(end - c).min(1 + ((16 << 20) >> bits));
                let mut n = 1;
                while n < most && matches!(kind(t.entry(file, c + n)?.0, false), Kind::Unallocated | Kind::Zero) {
                    n += 1;
                }
                let at = t.allocate(file, n)?;
                if how == Preallocation::Full {
                    file.write(at, &vec![0; (n << bits) as usize])?;
                } else {
                    file.zero(at, n << bits, Zeros { unmap: how == Preallocation::Metadata, fast: false })?;
                }
                for i in 0..n {
                    t.set_entry(file, c + i, (at + (i << bits)) | COPIED, map)?;
                }
                c += n;
            } else {
                c += 1;
            }
            if t.full() {
                t.commit(file)?;
            }
        }
        Ok(())
    }
}

/// An L1 for that size. What the old one has beyond the end of the disk (the state of a machine) is let go: it would be seen in the new part.
fn longer_l1(t: &mut Tables, file: &dyn Bytes, len: u64) -> Result<()> {
    let (needed, now) = (t.header.l1_needed(len) as usize, t.header.l1_needed(t.header.size) as usize);
    t.commit(file)?;
    if t.l1.len() >= needed && t.l1[now.min(t.l1.len())..].iter().all(|&e| e == 0) {
        return Ok(());
    }
    let mut l1 = t.l1.clone();
    l1.truncate(now);
    l1.resize(needed.max(now), 0);
    let size = t.header.size;
    for moment in ["l1_grow_alloc_table", "l1_grow_write_table", "l1_grow_activate_table"] {
        file.event(moment)?;
    }
    let (old, at) = switch(t, file, &l1, size).map_err(|(_, e)| e.at("Failed to grow the L1 table"))?;
    let tail = old.get(now..).unwrap_or_default();
    for &entry in tail {
        tree_down(t, file, entry)?;
    }
    t.release(at, old.len() as u64 * 8);
    t.commit(file)
}

fn shorten(t: &mut Tables, file: &dyn Bytes, len: u64) -> Result<()> {
    t.commit(file)?;
    let h = t.header.clone();
    let (bits, per) = (h.cluster_bits, h.l2_entries());
    let keep = h.l1_needed(len) as usize;
    let mut l1 = t.l1[..keep.min(t.l1.len())].to_vec();
    let last = l1.last().copied().unwrap_or(0) & OFFSET;
    // Entries of the last table that stay.
    let stay = (len.div_ceil(1 << bits) - (keep as u64).saturating_sub(1) * per) as usize * (h.cluster() / per) as usize;
    // The old table, and the entries of it that do not stay if nobody else has it.
    let mut copy: Option<(u64, Option<Vec<u8>>)> = None;
    if last != 0 && stay < h.cluster() as usize {
        // The last table goes on without what is beyond the end, in another place: the old one has to be whole until the header changes.
        let mut b = vec![0; h.cluster() as usize];
        file.read(last, &mut b)?;
        if b[stay..].iter().any(|&x| x != 0) {
            let mut tail = b.clone();
            tail[..stay].fill(0);
            b[stay..].fill(0);
            let shared = t.refs.get(file, last >> bits)? > 1;
            let at = t.allocate(file, 1)?;
            // If nobody else has the old one, what stays is used by the new one instead, and it is counted already.
            let how = file.write(at, &b).and_then(|()| if shared { runs_up(t, file, &b) } else { Ok(()) });
            if let Err(e) = how {
                t.undo(file, at, 1 << bits);
                return Err(e);
            }
            copy = Some((last, (!shared).then_some(tail)));
            // Who else had the old table has it still, but this one is new.
            *l1.last_mut().expect("there is a last one") = at | COPIED;
        }
    }
    file.event("l1_shrink_write_table")?;
    file.event("l1_shrink_free_l2_clusters")?;
    let (old, at) = switch(t, file, &l1, len).map_err(|(_, e)| e.at("Failed to reduce the number of L2 tables"))?;
    match copy {
        Some((_, Some(tail))) => {
            runs_down(t, file, &tail)?;
            t.count_down(file, last, h.cluster(), true)?;
        }
        Some((table, None)) => tree_down(t, file, table)?,
        None => {}
    }
    count_down(t, file, &old[keep.min(old.len())..], 0)?;
    t.release(at, old.len() as u64 * 8);
    t.commit(file)
}
