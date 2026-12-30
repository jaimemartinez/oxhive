// From: block/qcow2-snapshot.c, block/qcow2-refcount.c of QEMU 10.0.16
//
// Block driver for the QCOW version 2 format
//
// Copyright (c) 2004-2006 Fabrice Bellard
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! Snapshots inside of the image.
//!
//! A snapshot is another L1 that shares its tables and its data with the active one. Whatever changes the list of snapshots, or puts another L1 in the place of
//! the active one, ends in one write of a few bytes of the header, once all that it points to is on the drive. So a power cut leaves the image as it was before
//! or as it is after, and at worst with refcounts that are too high.

use super::Image;
use super::format::*;
use super::tables::{Steps, Tables, bytes_of, numbers};
use crate::bytes::Bytes;
use crate::error::code::*;
use crate::{Error, Result};

/// Bytes of an entry before its extra data.
const FIXED: usize = 40;
/// Bytes of the extra data that this program knows.
const KNOWN: usize = 24;
const MAX_EXTRA: usize = 1024;
const MAX_TABLE: u64 = 1024 * MAX_SNAPSHOTS as u64;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub l1_at: u64,
    pub l1_size: u32,
    pub seconds: u32,
    pub nanoseconds: u32,
    pub clock: u64,
    pub state_size: u64,
    pub disk_size: u64,
    pub icount: Option<u64>,
    /// What comes in its extra data after the fields above. It is kept as it is.
    pub extra: Vec<u8>,
    /// The bytes of the id and the name, when they are no text.
    pub(crate) raw: Option<Box<(Vec<u8>, Vec<u8>)>>,
    /// Bytes that the entry takes in the file, and those of its extra data.
    pub(crate) stored: u64,
    pub(crate) extra_size: u32,
}

/// The table of snapshots, and what had to be left out of it to read it.
#[derive(Default)]
pub(crate) struct Scan {
    pub list: Vec<Snapshot>,
    /// Snapshots that do not fit.
    pub dropped: u64,
    /// Entries with too much extra data.
    pub cut: u64,
}

pub(crate) fn read(header: &Header, file: &dyn Bytes) -> Result<Vec<Snapshot>> {
    Ok(scan(header, file, header.snapshots, None)?.list)
}

/// `repair` is told what is left out. Without it, that is an error.
pub(crate) fn scan(header: &Header, file: &dyn Bytes, count: u32, mut repair: Option<&mut dyn FnMut(&str)>) -> Result<Scan> {
    let mut s = Scan::default();
    let start = header.snapshots_at;
    let read = |at: u64, len: usize| {
        let mut b = vec![0; len];
        if at > i64::MAX as u64 - len as u64 {
            return Err(Error::code(EINVAL).at("Failed to read snapshot table"));
        }
        file.read(at, &mut b).map_err(|e| e.at("Failed to read snapshot table"))?;
        Ok(b)
    };
    let mut at = start;
    // What the table would take without what is left out.
    let mut size = 0u64;
    for i in 0..count {
        at = at.next_multiple_of(8);
        size = size.next_multiple_of(8);
        let from = at;
        let b = read(at, FIXED + KNOWN)?;
        let n32 = |i: usize| u32::from_be_bytes(b[i..i + 4].try_into().expect("four bytes"));
        let n64 = |i: usize| u64::from_be_bytes(b[i..i + 8].try_into().expect("eight bytes"));
        let n16 = |i: usize| usize::from(u16::from_be_bytes([b[i], b[i + 1]]));
        let (id_len, name_len, whole) = (n16(12), n16(14), n32(36) as usize);
        let mut extra = whole;
        if whole > MAX_EXTRA {
            let Some(say) = &mut repair else {
                return Err(Error::new(EFBIG, format!("Too much extra metadata in snapshot table entry {i}"))
                    .hint("You can force-remove this extra metadata with qemu-img check -r all\n"));
            };
            say(&format!("Discarding too much extra metadata in snapshot table entry {i} ({whole} > {MAX_EXTRA})"));
            s.cut += 1;
            extra = MAX_EXTRA;
        }
        let mut sn = Snapshot {
            l1_at: n64(0),
            l1_size: n32(8),
            seconds: n32(16),
            nanoseconds: n32(20),
            clock: n64(24),
            state_size: if extra >= 8 { n64(FIXED) } else { n32(32).into() },
            disk_size: if extra >= 16 { n64(FIXED + 8) } else { header.size.checked_next_multiple_of(512).unwrap_or(header.size) },
            icount: Some(n64(FIXED + 16)).filter(|&n| extra >= KNOWN && n != u64::MAX),
            extra_size: extra as u32,
            ..Snapshot::default()
        };
        at += FIXED as u64;
        if extra > KNOWN {
            sn.extra = read(at + KNOWN as u64, extra - KNOWN)?;
        }
        at += whole as u64;
        let mut names = read(at, id_len + name_len)?;
        let mut name = names.split_off(id_len);
        at += (id_len + name_len) as u64;
        for t in [&mut names, &mut name] {
            let end = t.iter().position(|&c| c == 0).unwrap_or(t.len());
            t.truncate(end);
        }
        size += (FIXED + extra + id_len + name_len) as u64;
        if size > MAX_TABLE || at - start > i32::MAX as u64 {
            let more = count - i;
            let Some(say) = &mut repair else {
                return Err(Error::new(EFBIG, "Snapshot table is too big")
                    .hint(format!("You can force-remove all {more} overhanging snapshots with qemu-img check -r all\n")));
            };
            say(&format!("Discarding {more} overhanging snapshots (snapshot table is too big)"));
            s.dropped += u64::from(more);
            break;
        }
        sn.stored = at - from;
        if whole > MAX_EXTRA {
            // It is written again elsewhere, and only what the file has of it can be let go of. As in the check, it may end in the cluster after the last one,
            // whose refcount is then looked at like any other.
            let len = file.len()?;
            if at >= len.saturating_add(header.cluster()) {
                sn.stored = sn.stored.min(len.next_multiple_of(header.cluster()).saturating_sub(from));
            }
        }
        match (String::from_utf8(names), String::from_utf8(name)) {
            (Ok(id), Ok(name)) => (sn.id, sn.name) = (id, name),
            (id, name) => {
                let bytes = |t: std::result::Result<String, std::string::FromUtf8Error>| t.map_or_else(|e| e.into_bytes(), String::into_bytes);
                let raw = (bytes(id), bytes(name));
                sn.id = String::from_utf8_lossy(&raw.0).into_owned();
                sn.name = String::from_utf8_lossy(&raw.1).into_owned();
                sn.raw = Some(Box::new(raw));
            }
        }
        s.list.push(sn);
    }
    Ok(s)
}

/// Bytes of the table as it is in the file.
pub(crate) fn table_len(snapshots: &[Snapshot]) -> u64 {
    snapshots.iter().fold(0, |n: u64, s| n.next_multiple_of(8) + s.stored)
}

/// The table as it is written. It says in each entry what it takes.
fn encode(snapshots: &mut [Snapshot]) -> Result<Vec<u8>> {
    let mut b = Vec::new();
    for s in snapshots {
        b.resize(b.len().next_multiple_of(8), 0);
        let from = b.len();
        let (id, name) = match &s.raw {
            Some(raw) => (&raw.0[..], &raw.1[..]),
            None => (s.id.as_bytes(), s.name.as_bytes()),
        };
        let length = |t: &[u8]| u16::try_from(t.len()).map_err(|_| Error::code(EINVAL));
        b.extend(s.l1_at.to_be_bytes());
        b.extend(s.l1_size.to_be_bytes());
        b.extend(length(id)?.to_be_bytes());
        b.extend(length(name)?.to_be_bytes());
        b.extend(s.seconds.to_be_bytes());
        b.extend(s.nanoseconds.to_be_bytes());
        b.extend(s.clock.to_be_bytes());
        // Who does not know the other field had better see no state than a piece of it.
        b.extend(u32::try_from(s.state_size).unwrap_or(0).to_be_bytes());
        s.extra_size = (KNOWN + s.extra.len()) as u32;
        b.extend(s.extra_size.to_be_bytes());
        b.extend(s.state_size.to_be_bytes());
        b.extend(s.disk_size.to_be_bytes());
        b.extend(s.icount.unwrap_or(u64::MAX).to_be_bytes());
        b.extend(&s.extra);
        b.extend(id);
        b.extend(name);
        s.stored = (b.len() - from) as u64;
        if b.len() as u64 > MAX_TABLE {
            return Err(Error::code(EFBIG));
        }
    }
    Ok(b)
}

/// An error, and whether the header may point already to what was being put in place.
type Halfway = (bool, Error);

/// A new place for some bytes, with them in it.
fn place(t: &mut Tables, file: &dyn Bytes, b: &[u8]) -> Result<u64> {
    if b.is_empty() {
        return Ok(0);
    }
    let len = b.len() as u64;
    let at = t.allocate(file, len.div_ceil(t.header.cluster()))?;
    match t.overlap(file, at, len).and_then(|()| file.write(at, b)) {
        Ok(()) => Ok(at),
        Err(e) => {
            t.undo(file, at, len);
            Err(e)
        }
    }
}

/// Writes the list in a new place, and then the header. What the entries point to is on the drive, or goes there now.
pub(crate) fn store(t: &mut Tables, file: &dyn Bytes, mut list: Vec<Snapshot>) -> std::result::Result<(), Halfway> {
    let b = encode(&mut list).map_err(|e| (false, e))?;
    let at = place(t, file, &b).map_err(|e| (false, e))?;
    if let Err(e) = t.commit(file) {
        if !b.is_empty() {
            t.undo(file, at, b.len() as u64);
        }
        return Err((false, e));
    }
    let mut h = [0; 12];
    h[..4].copy_from_slice(&(list.len() as u32).to_be_bytes());
    h[4..].copy_from_slice(&at.to_be_bytes());
    file.write(60, &h).and_then(|()| file.sync()).map_err(|e| (true, e))?;
    let (old, len) = (t.header.snapshots_at, table_len(&t.snapshots));
    t.header.snapshots = list.len() as u32;
    t.header.snapshots_at = at;
    t.snapshots = list;
    if old.is_multiple_of(t.header.cluster()) {
        t.release(old, len);
    }
    Ok(())
}

/// The first number of an entry. With extended L2, its bit of zeros says nothing.
fn entry_of(h: &Header, e: &[u8]) -> u64 {
    let entry = u64::from_be_bytes(e[..8].try_into().expect("eight bytes"));
    if h.extended_l2() { with_parts(entry) } else { entry }
}

/// What the entries of a piece of a table of L2 use, as runs: (first cluster, how many). Returns whether any says that nobody else uses its cluster.
fn uses(h: &Header, b: &[u8], runs: &mut Vec<(u64, u64)>) -> Result<bool> {
    runs.clear();
    let mut copied = false;
    let step = if h.extended_l2() { 16 } else { 8 };
    for e in b.chunks_exact(step) {
        let entry = entry_of(h, e);
        copied |= entry & COPIED != 0;
        if h.has_data_file() {
            // They are of another file, where nothing is counted.
            continue;
        }
        let (first, n) = match kind(entry, false) {
            Kind::Unallocated | Kind::Zero => continue,
            Kind::Compressed => {
                let (at, len) = h.compressed(entry & !COPIED);
                let first = at >> h.cluster_bits;
                (first, ((at + len - 1) >> h.cluster_bits) + 1 - first)
            }
            Kind::Normal | Kind::ZeroAllocated => {
                let at = entry & OFFSET;
                if !at.is_multiple_of(h.cluster()) {
                    return Err(Error::corrupt(format!("Cluster allocation offset {at:#x} unaligned")));
                }
                (at >> h.cluster_bits, 1)
            }
        };
        match runs.last_mut() {
            Some((a, k)) if *a + *k == first => *k += n,
            _ => runs.push((first, n)),
        }
    }
    Ok(copied)
}

/// Where the table is that an entry of L1 points to. 0: nowhere.
fn table_at(h: &Header, entry: u64, index: usize) -> Result<u64> {
    let at = entry & OFFSET;
    if !at.is_multiple_of(h.cluster()) {
        return Err(Error::corrupt(format!("L2 table offset {at:#x} unaligned (L1 index: {})", hex(index as u64))));
    }
    Ok(at)
}

fn add_all(t: &mut Tables, file: &dyn Bytes, first: u64, n: u64, by: i64) -> Result<()> {
    while !t.refs.add(file, first, n, by)? {}
    Ok(())
}

/// One use more of what is in use. EAGAIN if nothing counted it until now: the image is damaged, and it is not said that all went well.
fn once_more(t: &mut Tables, file: &dyn Bytes, first: u64, n: u64) -> Result<()> {
    if t.refs.add(file, first, n, 1)? { Ok(()) } else { Err(Error::code(EAGAIN)) }
}

/// Before going through all the tables of those L1s: no more of them than the file can have.
pub(super) fn all_fit(h: &Header, file: &dyn Bytes, l1s: &[&[u64]]) -> Result<()> {
    let tables = l1s.iter().flat_map(|l1| l1.iter()).filter(|&&e| e & OFFSET != 0).count() as u64;
    Steps::of(file)?.take(tables * h.l2_entries())
}

/// One use more of all that an L1 points to. Nothing of it can be written in its place after that, and it says so. If it fails, the refcounts are as they were.
pub(super) fn count_up(t: &mut Tables, file: &dyn Bytes, l1: &mut [u64]) -> Result<()> {
    all_fit(&t.header, file, &[l1])?;
    for i in 0..l1.len() {
        if let Err(e) = table_up(t, file, l1[i], i) {
            count_back(t, file, &l1[..i]);
            return Err(e);
        }
        l1[i] &= !COPIED;
    }
    Ok(())
}

/// Takes back a [`count_up`] that nothing on the drive points to. What cannot be taken back is a leak.
pub(super) fn count_back(t: &mut Tables, file: &dyn Bytes, l1: &[u64]) {
    for &entry in l1 {
        let _ = tree_down(t, file, entry);
    }
    let _ = copied(t, file);
}

fn table_up(t: &mut Tables, file: &dyn Bytes, entry: u64, index: usize) -> Result<()> {
    let table = table_at(&t.header, entry, index)?;
    if table == 0 {
        return Ok(());
    }
    let step = if t.header.extended_l2() { 16 } else { 8 };
    let mut done = Vec::new();
    let mut runs = Vec::new();
    let mut up = || {
        for at in (table..table + t.header.cluster()).step_by(t.l2.size() as usize) {
            let copied = uses(&t.header, t.l2.get(file, at)?, &mut runs)?;
            for &(first, n) in &runs {
                once_more(t, file, first, n)?;
                done.push((first, n));
            }
            if copied {
                t.l2.change(file, at)?.iter_mut().step_by(step).for_each(|b| *b &= 0x7f);
            }
        }
        once_more(t, file, table >> t.header.cluster_bits, 1)
    };
    if let Err(e) = up() {
        for (first, n) in done {
            let _ = add_all(t, file, first, n, -1);
        }
        return Err(e);
    }
    // If this fails, it is known at the next one too.
    if t.full() { t.commit(file) } else { Ok(()) }
}

/// One use less of a table of L2 and of all that is under it, once nothing on the drive points to it from there.
pub(super) fn tree_down(t: &mut Tables, file: &dyn Bytes, entry: u64) -> Result<()> {
    let table = table_at(&t.header, entry, 0)?;
    if table == 0 {
        return Ok(());
    }
    let bits = t.header.cluster_bits;
    let mut runs = Vec::new();
    for at in (table..table + t.header.cluster()).step_by(t.l2.size() as usize) {
        uses(&t.header, t.l2.get(file, at)?, &mut runs)?;
        for &(first, n) in &runs {
            t.count_down(file, first << bits, n << bits, true)?;
        }
    }
    t.count_down(file, table, 1 << bits, true)?;
    if t.full() { t.commit(file) } else { Ok(()) }
}

/// The same of a whole L1, and of its own place in the file if it is not 0.
pub(super) fn count_down(t: &mut Tables, file: &dyn Bytes, l1: &[u64], l1_at: u64) -> Result<()> {
    for &entry in l1 {
        tree_down(t, file, entry)?;
    }
    if !l1.is_empty() && l1_at != 0 {
        t.count_down(file, l1_at, l1.len() as u64 * 8, true)?;
    }
    Ok(())
}

/// Says again in the active tables what nobody else uses.
pub(super) fn copied(t: &mut Tables, file: &dyn Bytes) -> Result<()> {
    let h = t.header.clone();
    let step = if h.extended_l2() { 16 } else { 8 };
    let mut which = Vec::new();
    let mut entries: Vec<u64> = Vec::new();
    for i in 0..t.l1.len() {
        let entry = t.l1[i];
        let table = table_at(&h, entry, i)?;
        if table == 0 {
            continue;
        }
        let alone = t.refs.get(file, table >> h.cluster_bits)? == 1;
        if alone != (entry & COPIED != 0) {
            t.l1[i] = entry ^ COPIED;
            t.l1_changed(i);
        }
        // What is under a table that others use is used by them too.
        if !alone {
            continue;
        }
        for at in (table..table + h.cluster()).step_by(t.l2.size() as usize) {
            entries.clear();
            entries.extend(t.l2.get(file, at)?.chunks_exact(step).map(|e| entry_of(&h, e)));
            which.clear();
            for (j, &entry) in entries.iter().enumerate() {
                if matches!(kind(entry, false), Kind::Normal | Kind::ZeroAllocated)
                    && (t.refs.get(file, (entry & OFFSET) >> h.cluster_bits)? == 1) != (entry & COPIED != 0)
                {
                    which.push(j);
                }
            }
            if !which.is_empty() {
                let b = t.l2.change(file, at)?;
                for &j in &which {
                    b[j * step] ^= 0x80;
                }
            }
        }
        if t.full() {
            t.commit(file)?;
        }
    }
    Ok(())
}

/// Puts another L1 in the place of the active one, and another size of the disk, with one write of the header. All that it points to has been counted.
/// Returns the old one and where it was: what it points to is still counted.
pub(super) fn switch(t: &mut Tables, file: &dyn Bytes, l1: &[u64], size: u64) -> std::result::Result<(Vec<u64>, u64), Halfway> {
    let at = place(t, file, &bytes_of(l1)).map_err(|e| (false, e))?;
    if let Err(e) = t.commit(file) {
        if !l1.is_empty() {
            t.undo(file, at, l1.len() as u64 * 8);
        }
        return Err((false, e));
    }
    let mut h = [0; 24];
    h[..8].copy_from_slice(&size.to_be_bytes());
    h[8..12].copy_from_slice(&t.header.crypt_method.to_be_bytes());
    h[12..16].copy_from_slice(&(l1.len() as u32).to_be_bytes());
    h[16..].copy_from_slice(&at.to_be_bytes());
    file.write(24, &h).and_then(|()| file.sync()).map_err(|e| (true, e))?;
    let old_at = std::mem::replace(&mut t.header.l1_at, at);
    t.header.l1_size = l1.len() as u32;
    t.header.size = size;
    let old = std::mem::replace(&mut t.l1, l1.to_vec());
    t.index_l2();
    Ok((old, old_at))
}

impl Snapshot {
    /// Whether its L1 can be where it says and as long as it says.
    pub(super) fn l1_is_right(&self, h: &Header) -> Result<()> {
        h.table(self.l1_at, self.l1_size.into(), 8, MAX_L1_BYTES, "Snapshot L1 table")
    }
}

/// The L1 of a snapshot.
pub(super) fn load_l1(t: &Tables, file: &dyn Bytes, s: &Snapshot) -> Result<Vec<u64>> {
    s.l1_is_right(&t.header)?;
    let mut b = vec![0; s.l1_size as usize * 8];
    file.read(s.l1_at, &mut b)?;
    Ok(numbers(&b))
}

/// The number that an id begins with, as `strtoul` reads it.
fn number(id: &str) -> u64 {
    let digits = id.trim_start();
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    digits.bytes().take_while(u8::is_ascii_digit).fold(0u64, |n, d| n.saturating_mul(10).saturating_add(u64::from(d - b'0')))
}

pub(super) fn create(t: &mut Tables, file: &dyn Bytes, mut new: Snapshot) -> Result<String> {
    if t.snapshots.len() >= MAX_SNAPSHOTS as usize {
        return Err(Error::code(EFBIG));
    }
    if t.header.has_data_file() {
        return Err(Error::code(ENOTSUP));
    }
    t.commit(file)?;
    let last = t.snapshots.iter().map(|s| number(&s.id)).max().unwrap_or(0);
    new.id = last.wrapping_add(1).to_string();
    new.disk_size = t.header.size.next_multiple_of(512);
    new.l1_size = t.l1.len() as u32;
    new.raw = None;
    let len = t.l1.len() as u64 * 8;
    if len > 0 {
        new.l1_at = t.allocate(file, len.div_ceil(t.header.cluster()))?;
    }
    let mut l1 = t.l1.clone();
    let mut counted = false;
    let mut put = || {
        count_up(t, file, &mut l1).map_err(|e| (false, e))?;
        counted = true;
        for i in 0..l1.len() {
            if t.l1[i] != l1[i] {
                t.l1[i] = l1[i];
                t.l1_changed(i);
            }
        }
        if len > 0 {
            t.overlap(file, new.l1_at, len).and_then(|()| file.write(new.l1_at, &bytes_of(&l1))).map_err(|e| (false, e))?;
        }
        let mut list = t.snapshots.clone();
        list.push(new.clone());
        store(t, file, list)
    };
    if let Err((pointed, e)) = put() {
        if !pointed {
            if counted {
                count_back(t, file, &l1);
            }
            if len > 0 {
                t.undo(file, new.l1_at, len);
            }
        }
        return Err(e);
    }
    if new.state_size > 0 {
        // The state is not of the disk that goes on: it would be copied again and again.
        let first = t.header.l1_needed(t.header.size) as usize;
        let n = new.state_size.div_ceil(t.header.cluster()).div_ceil(t.header.l2_entries()) as usize;
        let mut gone = Vec::new();
        for i in first..t.l1.len().min(first.saturating_add(n)) {
            if t.l1[i] != 0 {
                gone.push(std::mem::take(&mut t.l1[i]));
                t.l1_changed(i);
            }
        }
        if !gone.is_empty() {
            t.index_l2();
            t.commit(file)?;
            for entry in gone {
                tree_down(t, file, entry)?;
            }
        }
    }
    Ok(new.id)
}

pub(super) fn apply(t: &mut Tables, file: &dyn Bytes, id_or_name: &str) -> Result<()> {
    go_back(t, file, id_or_name).map_err(|e| e.at("Failed to load snapshot"))
}

fn go_back(t: &mut Tables, file: &dyn Bytes, id_or_name: &str) -> Result<()> {
    if t.header.has_data_file() {
        return Err(Error::code(ENOTSUP));
    }
    let i = find(&t.snapshots, id_or_name).ok_or(Error::code(ENOENT))?;
    let s = t.snapshots[i].clone();
    s.l1_is_right(&t.header).map_err(|e| e.after(""))?;
    let mut l1 = load_l1(t, file, &s)?;
    // A snapshot says it in whole sectors.
    let size = if s.disk_size == t.header.size.next_multiple_of(512) { t.header.size } else { s.disk_size };
    let needed = t.header.l1_needed(size);
    if needed > MAX_L1_BYTES / 8 {
        return Err(Error::code(EFBIG));
    }
    all_fit(&t.header, file, &[&t.l1])?;
    t.commit(file)?;
    count_up(t, file, &mut l1)?;
    l1.resize(l1.len().max(needed as usize), 0);
    match switch(t, file, &l1, size) {
        Ok((old, old_at)) => count_down(t, file, &old, old_at)?,
        Err((pointed, e)) => {
            if !pointed {
                count_back(t, file, &l1);
            }
            return Err(e);
        }
    }
    copied(t, file)?;
    t.commit(file)
}

pub(super) fn delete(t: &mut Tables, file: &dyn Bytes, index: usize) -> Result<()> {
    if t.header.has_data_file() {
        return Err(Error::code(ENOTSUP));
    }
    let s = t.snapshots[index].clone();
    let l1 = load_l1(t, file, &s)?;
    all_fit(&t.header, file, &[&l1, &t.l1])?;
    t.commit(file)?;
    let mut list = t.snapshots.clone();
    list.remove(index);
    store(t, file, list).map_err(|(_, e)| e.at("Failed to remove snapshot from snapshot list"))?;
    // The snapshot is gone already, and what cannot be let go is only room. But a drive that fails here may have lost more than that, so it is told.
    file.event("cluster_free").and_then(|()| t.commit(file)).map_err(|e| {
        crate::error::warn(format!("qcow2_free_clusters failed: {e}"));
        e.at("Failed to free the cluster and L1 table")
    })?;
    count_down(t, file, &l1, s.l1_at).map_err(|e| e.at("Failed to free the cluster and L1 table"))?;
    copied(t, file).and_then(|()| t.commit(file)).map_err(|e| e.at("Failed to update snapshot status in disk"))
}

/// The one with that id, or else with that name.
pub(crate) fn find(list: &[Snapshot], id_or_name: &str) -> Option<usize> {
    list.iter().position(|s| s.id == id_or_name).or_else(|| list.iter().position(|s| s.name == id_or_name))
}

impl Image {
    /// Does something with the tables while nobody uses the disk, and tells the image what came of it.
    pub(super) fn alone<T>(&self, what: impl FnOnce(&mut Tables, &dyn Bytes) -> Result<T>) -> Result<T> {
        let _quiet = self.quiet_and_alive()?;
        let r = {
            let mut t = self.lock();
            let r = what(&mut t, &*self.file);
            self.resized(t.header.size);
            r
        };
        if self.may_write().is_ok() {
            self.wrote_to(self.file.len()?);
        }
        self.seen(r)
    }

    pub fn snapshots(&self) -> Vec<Snapshot> {
        self.lock().snapshots.clone()
    }

    pub fn snapshot_create(&self, name: &str, seconds: u32, nanoseconds: u32) -> Result<()> {
        // Without a machine nothing has counted instructions, and others write 0 here, as if one had just begun.
        self.snapshot_save(Snapshot { name: name.into(), seconds, nanoseconds, icount: Some(0), ..Snapshot::default() }).map(drop)
    }

    /// The same with the state of a machine, that was written before with `write_state`: its size, its clock and its count of instructions are those of `new`.
    /// Returns the id that it got.
    pub fn snapshot_save(&self, new: Snapshot) -> Result<String> {
        self.may_write()?;
        self.alone(|t, file| create(t, file, new))
    }

    /// The disk goes back to it.
    pub fn snapshot_apply(&self, id_or_name: &str) -> Result<()> {
        self.may_write()?;
        self.alone(|t, file| {
            // For a bitmap, everything has changed. Also if it fails: nobody knows how far it went.
            self.live.begin(t, file)?;
            let how = apply(t, file, id_or_name);
            self.live.all_changed(&t.header);
            how
        })
    }

    pub fn snapshot_delete(&self, id: &str, name: &str) -> Result<()> {
        self.may_write()?;
        self.alone(|t, file| {
            let i = t.snapshots.iter().position(|s| s.id == id && s.name == name).ok_or(Error::new(ENOENT, "Can't find the snapshot"))?;
            delete(t, file, i)
        })
    }

    /// Reads as it was in that snapshot from now on. Only for an image that nobody writes.
    pub fn snapshot_open(&self, id_or_name: &str) -> Result<()> {
        if self.may_write().is_ok() {
            return Err(Error::code(EPERM));
        }
        self.alone(|t, file| {
            let i = find(&t.snapshots, id_or_name).ok_or(Error::new(ENOENT, "Can't find snapshot"))?;
            let s = t.snapshots[i].clone();
            let l1 = load_l1(t, file, &s)?;
            (t.header.l1_at, t.header.l1_size) = (s.l1_at, s.l1_size);
            t.l1 = l1;
            t.index_l2();
            Ok(())
        })
    }
}
