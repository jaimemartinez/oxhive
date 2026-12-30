// From: block/qcow2.c of QEMU 10.0.16, under the licence that is written in check.rs
// Copyright (c) 2004-2006 Fabrice Bellard
//! A longer or a shorter disk.
//!
//! The size changes with one write of the header, at the end: what a longer disk needs is made before, where nobody sees it yet, and what a shorter one leaves
//! is let go after. So a power cut leaves the old disk whole, or the new one.

use super::format::*;
use super::snapshot::{all_fit, count_down, switch, tree_down};
use super::tables::Tables;
use super::Image;
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::node::{Preallocation, Zeros};
use crate::{Error, Result};

/// Sets apart all from the end of the file up to the end of those bytes, at once: also the room of the tables that go before the data and are written later, which would be
/// somewhere else on the drive. A file in many pieces is slower, and its file system needs more room to remember them. No: some of them are in
/// the file already, with whatever was there before, or it is one that cannot do it.
fn longer(file: &dyn Bytes, at: u64, bytes: u64) -> Result<bool> {
    let len = file.len()?;
    if at < len {
        return Ok(false);
    }
    match file.reserve(len, at + bytes, false) {
        Err(e) if e.code == ENOTSUP => Ok(false),
        r => r.map(|()| true),
    }
}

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
            if t.header.l1_needed(len) > MAX_L1_BYTES / 8 {
                return Err(Error::code(EFBIG).at("Failed to grow the L1 table"));
            }
            t.header.size
        };
        if len < old && how != Preallocation::Off {
            return Err(Error::invalid("Preallocation can't be used for shrinking an image"));
        }
        let _quiet = self.quiet_and_alive()?;
        let r = if len < old { self.shorter(len) } else { self.longer(old, len, how) };
        self.wrote_to(self.file.len()?);
        self.seen(r).map_err(|e| if e.corrupt && len < old { e.at("Failed to discard unused refblocks") } else { e })
    }

    fn shorter(&self, len: u64) -> Result<()> {
        let mut t = self.lock();
        // Before anything changes: in the end the blocks that are of no use are let go of.
        if !t.refs_wait() {
            t.refs.all_there(&*self.file)?;
        }
        self.live.begin_all(&t, &*self.file)?;
        let old = t.header.size;
        let r = shorten(&mut t, &*self.file, len).and_then(|()| t.fewer_blocks(&*self.file));
        self.live.resized(&t.header, old);
        self.resized(t.header.size);
        r?;
        if let Some(data) = &self.data {
            data.set_len(len)?;
        }
        // What is free at the end goes back. If it cannot, it is room and nothing else.
        let bits = t.header.cluster_bits;
        let whole = self.file.len()?.div_ceil(1 << bits);
        let end = t.refs.end_before(&*self.file, whole)?.max(1);
        if end < whole
            && let Err(e) = {
                self.owed.store(0, std::sync::atomic::Ordering::Release);
                self.file.set_len(end << bits)
            }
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
            nothing_after(&mut t, file, old)?;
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
            self.live.resized(&self.header(), old);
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
        let hides = self.behind().is_some_and(|b| b.len() > old);
        if whole < len && hides {
            self.zero_inner(whole, len - whole, Zeros::default())?;
        }
        if how != Preallocation::Off {
            self.set_apart(old - old % cluster, len, how, hides)?;
        }
        Ok(())
    }

    /// A place for each cluster between those that has none. What was in that place before is not seen.
    /// `hides`: the disk behind has something there, so the tables go on saying that it is zeros.
    fn set_apart(&self, from: u64, to: u64, how: Preallocation, hides: bool) -> Result<()> {
        let file = &*self.file;
        let mut t = self.lock();
        let (bits, per) = (t.header.cluster_bits, t.header.l2_entries());
        let end = to.div_ceil(1 << bits);
        let mut c = from >> bits;
        // What there is there would not be zeros once decrypted, so the tables say that it is. Version 2 cannot.
        let noise = self.crypt.is_some() || hides;
        let says = if noise && t.header.version >= 3 { ZERO } else { 0 };
        let (map, says) = match (t.header.extended_l2(), noise) {
            (true, true) => (0xffff_ffff << 32, 0),
            (true, false) => (0xffff_ffff, 0),
            (false, _) => (0, says),
        };
        // The tables before, so that they are not between the data: the drive has it in one piece. Over another disk each one goes before its own data, as the
        // original does it.
        let mut first = if hides { end } else { c };
        while first < end {
            t.own_table(file, first)?;
            first = (first / per + 1) * per;
            if t.full() {
                t.commit(file)?;
            }
        }
        while c < end {
            let old = t.entry(file, c)?.0;
            if let Some(data) = &self.data {
                if kind(old, true) == Kind::Unallocated {
                    t.set_entry(file, c, c << bits | COPIED | says, map)?;
                    if how != Preallocation::Metadata {
                        data.zero(c << bits, 1 << bits, Zeros::default())?;
                    }
                }
                c += 1;
            } else if matches!(kind(old, false), Kind::Unallocated | Kind::Zero) {
                if hides {
                    t.own_table(file, c)?;
                }
                let most = if hides { per - c % per } else { u64::MAX }.min(end - c).min(1 + ((16 << 20) >> bits));
                let mut n = 1;
                while n < most && matches!(kind(t.entry(file, c + n)?.0, false), Kind::Unallocated | Kind::Zero) {
                    n += 1;
                }
                let at = t.allocate(file, n)?;
                match how {
                    Preallocation::Full => file.write(at, &vec![0; (n << bits) as usize])?,
                    Preallocation::Metadata => file.zero(at, n << bits, Zeros { unmap: true, fast: false })?,
                    _ => {
                        // The blocks that count these are right after them, and are written later: they go in the same piece of the drive.
                        let mut after = (at >> bits) + n;
                        while t.refs.get(file, after)? != 0 {
                            after += 1;
                        }
                        if !longer(file, at, (after << bits) - at)? {
                            file.zero(at, n << bits, Zeros::default())?;
                        }
                        // The end of the last cluster is beyond the end of the disk, so no guest would write it, and the drive would have one more piece to
                        // remember when the rest is written: with a full drive, what was set apart would not be enough.
                        let last = ((to - (c << bits)) & !4095).min(n << bits);
                        if last < n << bits {
                            file.write(at + last, &vec![0; ((n << bits) - last) as usize])?;
                        }
                    }
                }
                if let Some(crypt) = self.crypt.as_ref().filter(|_| t.header.version < 3) {
                    let zeros = vec![0; 1 << bits];
                    for i in 0..n {
                        crypt.write(file, at + (i << bits), (c + i) << bits, &[&zeros])?;
                    }
                }
                for i in 0..n {
                    t.set_entry(file, c + i, (at + (i << bits)) | COPIED | says, map)?;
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
    all_fit(&t.header, file, &[&t.l1])?;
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

/// The size in the header is one write, and with it the disk is shorter. Only then is what it no longer has taken out of the tables, which stay where they are,
/// and let go. If the power goes in between, it is there still and nobody sees it: whoever makes the disk longer takes it out first.
fn shorten(t: &mut Tables, file: &dyn Bytes, len: u64) -> Result<()> {
    all_fit(&t.header, file, &[&t.l1])?;
    t.commit(file)?;
    let less = |e: Error| e.at("Failed to reduce the number of L2 tables");
    for moment in ["l1_shrink_write_table", "l1_shrink_free_l2_clusters"] {
        file.event(moment).map_err(less)?;
    }
    file.write(24, &len.to_be_bytes()).and_then(|()| file.sync())?;
    t.header.size = len;
    nothing_after(t, file, len)?;
    let mut gone = Vec::new();
    for i in t.header.l1_needed(len) as usize..t.l1.len() {
        if t.l1[i] != 0 {
            gone.push(std::mem::take(&mut t.l1[i]));
            t.l1_changed(i);
        }
    }
    t.index_l2();
    // On the drive nothing points to them any more after this.
    t.commit(file).map_err(less)?;
    count_down(t, file, &gone, 0)?;
    t.commit(file)
}

/// Lets go what the last table of a disk of that size has beyond the end of it.
fn nothing_after(t: &mut Tables, file: &dyn Bytes, len: u64) -> Result<()> {
    let first = len.div_ceil(t.header.cluster());
    let end = first.next_multiple_of(t.header.l2_entries()).min(t.l1.len() as u64 * t.header.l2_entries());
    if first < end && t.table_of(first)? != 0 {
        for c in first..end {
            let old = t.entry(file, c)?;
            if old != (0, 0) {
                t.set_entry(file, c, 0, 0)?;
                t.free_entry(old.0, true)?;
            }
        }
    }
    Ok(())
}
