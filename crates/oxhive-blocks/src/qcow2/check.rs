// From: block/qcow2-refcount.c, block/qcow2-snapshot.c, block/qcow2.c of QEMU 10.0.16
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
//! Looks whether the tables of an image agree, and repairs them.
//!
//! An image that is right is gone through once, in the order of the file: each table of L2 is read one time, however many snapshots share it, and nothing is
//! said. At the first thing that is wrong, that is left, and the image is gone through again from the header on, table after table, to say it.

#[allow(dead_code)]
pub(crate) mod counts;
mod rebuild;

use super::format::*;
use super::snapshot::{self, Snapshot};
use super::tables::Steps;
use super::{Image, Tables, bitmaps};
use crate::bytes::Bytes;
use crate::error::{code::*, strerror};
use crate::{Error, Result};
use counts::{Counts, refcounts};

/// Clusters that a file may have to be checked.
const MOST: u64 = i32::MAX as u64;
/// Bytes of an L1 that are read together.
const PIECE: u64 = 65536;
/// Lines that are said one by one. An image of a few KiB can have thousands of millions of things wrong, and nobody reads them.
const MOST_LINES: u64 = 1 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fix {
    No,
    Leaks,
    All,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub check_errors: u64,
    pub corruptions: u64,
    pub leaks: u64,
    pub corruptions_fixed: u64,
    pub leaks_fixed: u64,
    pub end: u64,
    pub total: u64,
    pub allocated: u64,
    pub fragmented: u64,
    pub compressed: u64,
    /// After a repair: what a second look found, that read all of it from the file again.
    pub after: Option<Box<Report>>,
}

impl Report {
    pub fn is_clean(&self) -> bool {
        self.check_errors + self.corruptions + self.leaks == 0
    }
}

impl Image {
    pub fn check(&self, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report> {
        self.alone(|t, file| {
            if self.may_write().is_ok() {
                t.commit(file)?;
            }
            check_tables(t, file, fix, say)
        })
    }
}

/// Nothing may be pending in the tables. If they were opened to be checked, they have no snapshots yet: they are read here.
///
/// A repair ends by looking at what it wrote, as it is in the file and not as it is in memory, and only then the image says that it is right.
pub(crate) fn check_tables(t: &mut Tables, file: &dyn Bytes, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report> {
    let mut r = look(t, file, fix, say)?;
    if fix == Fix::No {
        return Ok(r);
    }
    t.commit_whole(file)?;
    if r.corruptions_fixed + r.leaks_fixed > 0 {
        match look_again(t, file) {
            Ok(after) => {
                r.check_errors = r.check_errors.max(after.check_errors);
                r.corruptions = r.corruptions.max(after.corruptions);
                r.leaks = r.leaks.max(after.leaks);
                r.after = Some(Box::new(after));
            }
            Err(e) => {
                say(&format!("ERROR the image could not be looked at after its repair: {e}"));
                r.check_errors += 1;
            }
        }
    }
    if r.check_errors == 0 && r.corruptions == 0 {
        t.clean(file)?;
        if t.header.incompatible & incompatible::CORRUPT != 0 {
            t.write_flags(file, t.header.incompatible & !incompatible::CORRUPT)?;
        }
    }
    Ok(r)
}

/// Nothing of what `t` has in memory is believed.
fn look_again(t: &mut Tables, file: &dyn Bytes) -> Result<Report> {
    t.forget();
    let mut first = vec![0; t.header.cluster() as usize];
    file.read(0, &mut first)?;
    let header = Header::parse(&first, true, &mut |_| ())?;
    drop(first);
    let mut fresh = Tables::load(header, file, t.data.clone(), Vec::new(), t.l2.most())?;
    look(&mut fresh, file, Fix::No, &mut |_| ())
}

fn look(t: &mut Tables, file: &dyn Bytes, fix: Fix, say: &mut dyn FnMut(&str)) -> Result<Report> {
    let mut snaps = Report::default();
    read_snapshots(t, file, fix, &mut snaps, say)?;
    let len = file.len()?;
    let h = t.header.clone();
    if len.div_ceil(h.cluster()) > MOST {
        return Err(Error::code(EFBIG));
    }
    // Each block is looked at once and in order, so there is no use in keeping them. Those that a repair changes are kept until they are written.
    let room = t.refs.pages.most();
    if fix == Fix::No {
        t.refs.pages.resize(room.min(1 << 20));
    }
    let mut c = Check {
        file,
        counts: Counts::new(len.div_ceil(h.cluster()), h.refcount_max()),
        copied: Counts::new(0, 1),
        shared: Counts::new(0, 1),
        h,
        len,
        report: Report::default(),
        fix,
        say: &mut *say,
        quiet: true,
        odd: false,
        rebuild: false,
        flags_wrong: false,
        buffer: Vec::new(),
        steps: Steps::of(file)?,
        lines: 0,
        highest: 0,
        added: Vec::new(),
        t: &mut *t,
    };
    let done = c.run();
    let mut r = c.report;
    t.refs.pages.resize(room);
    done?;
    if snaps.corruptions > 0 && fix == Fix::All {
        let list = t.snapshots.clone();
        if let Err((_, e)) = snapshot::store(t, file, list) {
            say(&format!("ERROR failed to update snapshot table: {}", strerror(e.code)));
            return Err(e);
        }
        snaps.corruptions_fixed += snaps.corruptions;
        snaps.corruptions = 0;
    }
    r.corruptions += snaps.corruptions;
    r.corruptions_fixed += snaps.corruptions_fixed;
    Ok(r)
}

fn read_snapshots(t: &mut Tables, file: &dyn Bytes, fix: Fix, r: &mut Report, say: &mut dyn FnMut(&str)) -> Result<()> {
    let mut count = t.header.snapshots;
    let mut dropped = 0;
    if count > MAX_SNAPSHOTS && fix == Fix::All {
        dropped = u64::from(count - MAX_SNAPSHOTS);
        say(&format!("Discarding {dropped} overhanging snapshots"));
        count = MAX_SNAPSHOTS;
    }
    if let Err(e) = t.header.table(t.header.snapshots_at, count.into(), 40, 40 * u64::from(MAX_SNAPSHOTS), "snapshot table") {
        say(&format!("ERROR {e}"));
        if count > MAX_SNAPSHOTS {
            say(&format!("You can force-remove all {} overhanging snapshots with qemu-img check -r all", count - MAX_SNAPSHOTS));
        }
        return Err(e);
    }
    let repair: Option<&mut dyn FnMut(&str)> = if fix == Fix::All { Some(&mut *say) } else { None };
    let found = match snapshot::scan(&t.header, file, count, repair) {
        Ok(found) => found,
        Err(e) => {
            say(&format!("ERROR failed to read the snapshot table: {e}"));
            if !e.hint.is_empty() {
                say(e.hint.trim_end());
            }
            return Err(e);
        }
    };
    dropped += found.dropped;
    r.corruptions += found.cut;
    t.snapshots = found.list;
    if dropped > 0 {
        // The rest of the check counts on it, and what they had is leaked for it.
        let n = t.snapshots.len() as u32;
        file.write(60, &n.to_be_bytes()).and_then(|()| file.sync()).inspect_err(|e| {
            say(&format!("ERROR failed to update the snapshot count in the image header: {}", strerror(e.code)));
        })?;
        t.header.snapshots = n;
        r.corruptions_fixed += dropped;
    }
    if t.header.version >= 3 {
        for (i, _) in t.snapshots.iter().enumerate().filter(|(_, s)| s.extra_size < 16) {
            r.corruptions += 1;
            say(&format!("{} snapshot table entry {i} is incomplete", if fix == Fix::All { "Repairing" } else { "ERROR" }));
        }
    }
    Ok(())
}

struct Check<'a> {
    t: &'a mut Tables,
    file: &'a dyn Bytes,
    h: Header,
    /// Of the file.
    len: u64,
    /// How often each cluster of the file is used.
    counts: Counts,
    /// The clusters of the active disk whose pointer says that nobody else uses them, and the others.
    copied: Counts,
    shared: Counts,
    report: Report,
    fix: Fix,
    say: &'a mut dyn FnMut(&str),
    /// The first time. `odd`: something would have to be said, so all of it is thrown away.
    quiet: bool,
    odd: bool,
    /// The refcounts have to be made anew.
    rebuild: bool,
    /// A pointer into a data file does not say that nobody else uses it.
    flags_wrong: bool,
    buffer: Vec<u8>,
    /// Entries of tables that may still be read.
    steps: Steps,
    /// How many were said one by one.
    lines: u64,
    /// The last cluster that is used or said to be.
    highest: u64,
    /// Old blocks of refcounts beyond the end of the file, which is longer now to have them. There is nothing in them.
    added: Vec<u64>,
}

fn tell(lines: &mut u64, say: &mut dyn FnMut(&str), text: impl FnOnce() -> String) {
    match *lines {
        MOST_LINES => say("There is more of this, which is counted but not said one by one"),
        n if n < MOST_LINES => say(&text()),
        _ => {}
    }
    *lines += 1;
}

fn number(b: &[u8]) -> u64 {
    u64::from_be_bytes(b[..8].try_into().expect("eight bytes"))
}

impl Check<'_> {
    fn run(&mut self) -> Result<()> {
        self.all_at_once()?;
        if self.odd {
            self.quiet = false;
            self.report = Report::default();
            self.counts.clear();
            self.one_by_one()?;
        }
        self.report.total = self.h.size.div_ceil(512).div_ceil(self.h.cluster() / 512);
        let before = self.report.clone();
        self.highest = self.compare(Fix::No)?;
        if self.rebuild && self.fix == Fix::All {
            self.rebuild()?;
        } else if self.fix != Fix::No {
            if self.rebuild {
                (self.say)("ERROR need to rebuild refcount structures");
                return Err(Error::code(EIO));
            }
            if self.report.leaks > 0 || self.report.corruptions > 0 {
                self.report = before.clone();
                self.highest = self.compare(self.fix)?;
                self.t.commit(self.file)?;
            }
        }
        // What was counted is what the refcounts say, so it can be asked there, without going through the tables again.
        let agree = !self.odd && self.report == before;
        if !agree || self.flags_wrong || !self.counts.all_once(&self.copied, true) || !self.counts.all_once(&self.shared, false) {
            self.flags()?;
        }
        self.report.end = (self.highest + 1) * self.h.cluster();
        Ok(())
    }

    /// A damaged image can say that the same table is used in a thousand places by each of a thousand others. A real one shares tables between snapshots, and
    /// even with all that there can be, it does not come near this.
    fn has_read(&mut self, entries: u64) -> Result<()> {
        self.steps.take(entries).map_err(|e| {
            (self.say)("ERROR: the tables of this image are on top of each other, and to follow them all would not end");
            Error::code(e.code)
        })
    }

    /// One line of the many that there may be.
    fn tell(&mut self, text: impl FnOnce() -> String) {
        tell(&mut self.lines, self.say, text);
    }

    /// Something is wrong.
    fn wrong(&mut self, text: impl FnOnce() -> String) {
        if self.quiet {
            self.odd = true;
        } else {
            self.report.corruptions += 1;
            self.tell(text);
        }
    }

    /// Those bytes of the file are used `times` more. Returns whether the file has them.
    fn mark(&mut self, at: u64, size: u64, times: u64) -> bool {
        if size == 0 {
            return true;
        }
        let bits = self.h.cluster_bits;
        // The last cluster may be there only in part.
        if at.saturating_add(size) >= self.len + self.h.cluster() {
            self.wrong(|| format!("ERROR: counting reference for region exceeding the end of the file by one cluster or more: offset {at:#x} size {size:#x}"));
            return false;
        }
        let (first, end) = (at >> bits, ((at + size - 1) >> bits) + 1);
        self.counts.grow(end);
        let Self { counts, quiet, odd, report, say, lines, .. } = self;
        counts.add_run(first, end - first, times, &mut |c, over| {
            if *quiet {
                *odd = true;
                return;
            }
            for _ in 0..over {
                report.corruptions += 1;
                tell(lines, *say, || {
                    let what = "Use qemu-img amend to increase the refcount entry width or qemu-img convert to create a clean copy if the image cannot be opened for writing";
                    format!("ERROR: overflow cluster offset={:#x}\n{what}", c << bits)
                });
            }
        });
        true
    }

    /// Reads an L1 in pieces, and gives each entry that is not 0. `what` says whether to go on.
    fn each_of_l1(&mut self, at: u64, size: u64, what: &mut dyn FnMut(&mut Self, u64) -> Result<bool>) -> Result<()> {
        let len = size * 8;
        self.has_read(size)?;
        let mut b = vec![0; len.min(PIECE) as usize];
        for from in (0..len).step_by(PIECE as usize) {
            let b = &mut b[..(len - from).min(PIECE) as usize];
            self.file.read(at + from, b).inspect_err(|_| (self.say)("ERROR: I/O error in check_refcounts_l1"))?;
            for entry in b.as_chunks::<8>().0.iter().map(|b| u64::from_be_bytes(*b)).filter(|&e| e != 0) {
                if !what(self, entry)? {
                    return Ok(());
                }
            }
        }
        Ok(())
    }

    /// The first time: each table once, in the order of the file.
    fn all_at_once(&mut self) -> Result<()> {
        self.mark(0, self.h.cluster(), 1);
        let clusters = self.counts.len() + 1;
        // How often each cluster is a table of L2, and how often it is one of the active disk.
        let mut tables = Counts::new(clusters, u64::MAX);
        let mut active = Counts::new(clusters, u64::MAX);
        self.copied.grow(clusters);
        self.shared.grow(clusters);
        self.odd |= self.h.has_data_file() && !self.t.snapshots.is_empty();
        let mut of = vec![(self.h.l1_at, u64::from(self.h.l1_size), true)];
        of.extend(self.t.snapshots.iter().map(|s| (s.l1_at, s.l1_size.into(), false)));
        for (at, size, is_active) in of {
            if self.odd || !at.is_multiple_of(self.h.cluster()) || size > MAX_L1_BYTES / 8 || !self.mark(at, size * 8, 1) {
                self.odd = true;
                return Ok(());
            }
            self.each_of_l1(at, size, &mut |c, entry| {
                let table = entry & OFFSET;
                if entry & L1_RESERVED != 0 || !table.is_multiple_of(c.h.cluster()) || !c.mark(table, c.h.cluster(), 1) || c.odd {
                    c.odd = true;
                    return Ok(false);
                }
                let cluster = table >> c.h.cluster_bits;
                tables.add(cluster, 1);
                if is_active {
                    active.add(cluster, 1);
                    let which = if entry & COPIED != 0 { &mut c.copied } else { &mut c.shared };
                    which.add(cluster, 1);
                }
                Ok(true)
            })?;
        }
        let mut next = 0;
        while let Some(cluster) = tables.next(next, clusters) {
            if self.odd {
                return Ok(());
            }
            self.l2(cluster << self.h.cluster_bits, tables.get(cluster), active.get(cluster))?;
            next = cluster + 1;
        }
        if !self.odd {
            self.rest()?;
        }
        Ok(())
    }

    /// The second time, in the order of the pointers, and everything is said.
    fn one_by_one(&mut self) -> Result<()> {
        self.mark(0, self.h.cluster(), 1);
        self.l1(self.h.l1_at, self.h.l1_size, true)?;
        let snapshots = self.t.snapshots.len();
        if self.h.has_data_file() && snapshots > 0 {
            self.wrong(|| format!("ERROR {snapshots} snapshots in image with data file"));
        }
        for i in 0..snapshots {
            let Snapshot { id, name, l1_at, l1_size, .. } = &self.t.snapshots[i];
            let (at, size) = (*l1_at, *l1_size);
            let who = format!("ERROR snapshot {id} ({name})");
            if !at.is_multiple_of(self.h.cluster()) {
                self.wrong(|| format!("{who} l1_offset={at:#x}: L1 table is not cluster aligned; snapshot table entry corrupted"));
            } else if u64::from(size) > MAX_L1_BYTES / 8 {
                self.wrong(|| format!("{who} l1_size={size:#x}: L1 table is too large; snapshot table entry corrupted"));
            } else {
                self.l1(at, size, false)?;
            }
        }
        self.rest()
    }

    fn l1(&mut self, at: u64, size: u32, active: bool) -> Result<()> {
        let len = u64::from(size) * 8;
        self.mark(at, len, 1);
        if at > i64::MAX as u64 - len {
            // Nothing can be there.
            (self.say)("ERROR: I/O error in check_refcounts_l1");
            return Err(Error::code(EIO));
        }
        self.each_of_l1(at, size.into(), &mut |c, entry| {
            if entry & L1_RESERVED != 0 {
                c.wrong(|| format!("ERROR found L1 entry with reserved bits set: {entry:x}"));
            }
            let table = entry & OFFSET;
            c.mark(table, c.h.cluster(), 1);
            if !table.is_multiple_of(c.h.cluster()) {
                c.wrong(|| format!("ERROR l2_offset={table:x}: Table is not cluster aligned; L1 entry corrupted"));
            }
            c.l2(table, 1, active.into())?;
            Ok(true)
        })
    }

    /// What is used besides the L1s and what they point to.
    fn rest(&mut self) -> Result<()> {
        self.mark(self.h.snapshots_at, snapshot::table_len(&self.t.snapshots), 1);
        self.mark(self.h.reftable_at, u64::from(self.h.reftable_clusters) * self.h.cluster(), 1);
        if let Some((at, len)) = self.h.crypto {
            self.mark(at, len, 1);
        }
        let (h, file) = (self.h.clone(), self.file);
        let mut steps = std::mem::replace(&mut self.steps, Steps::of(file)?);
        let done = bitmaps::places(&h, file, &mut steps, &mut |at, len| self.mark(at, len, 1));
        self.steps = steps;
        done?;
        self.blocks()
    }

    fn blocks(&mut self) -> Result<()> {
        for i in 0..self.t.refs.table().len() {
            let entry = self.t.refs.table()[i];
            if entry == 0 {
                continue;
            }
            let at = entry & REFTABLE_OFFSET;
            if entry != at {
                self.wrong(|| format!("ERROR refcount table entry {i} has reserved bits set"));
                self.rebuild = !self.quiet;
                continue;
            }
            if !at.is_multiple_of(self.h.cluster()) {
                self.wrong(|| format!("ERROR refcount block {i} is not cluster aligned; refcount table entry corrupted"));
                self.rebuild = !self.quiet;
                continue;
            }
            let cluster = at >> self.h.cluster_bits;
            if cluster >= self.counts.len() {
                self.outside(i, at);
                continue;
            }
            self.mark(at, self.h.cluster(), 1);
            let n = self.counts.get(cluster);
            if n != 1 {
                self.wrong(|| format!("ERROR refcount block {i} refcount={n}"));
                self.rebuild = !self.quiet;
            }
        }
        Ok(())
    }

    /// A block of refcounts beyond the end of the file.
    fn outside(&mut self, i: usize, at: u64) {
        if self.fix != Fix::All || self.quiet {
            self.wrong(|| format!("ERROR refcount block {i} is outside image"));
            return;
        }
        (self.say)(&format!("Repairing refcount block {i} is outside image"));
        let len = at.saturating_add(self.h.cluster());
        let how = if at > i64::MAX as u64 - self.h.cluster() {
            Err(Error::code(EINVAL))
        } else if len.div_ceil(self.h.cluster()) > MOST {
            Err(Error::code(EFBIG))
        } else {
            self.file.set_len(len)
        };
        match how {
            Ok(()) => {
                self.len = len;
                self.counts.grow(len.div_ceil(self.h.cluster()));
                self.report.corruptions_fixed += 1;
                self.added.push(at >> self.h.cluster_bits);
                self.mark(at, self.h.cluster(), 1);
            }
            Err(e) => {
                self.report.corruptions += 1;
                self.rebuild = true;
                (self.say)(&format!("ERROR could not resize image: {}", strerror(e.code)));
            }
        }
    }

    /// A table of L2 that is used `times`, and `active` of them by the active disk.
    fn l2(&mut self, at: u64, times: u64, active: u64) -> Result<()> {
        self.has_read(self.h.cluster() / 8)?;
        let mut b = std::mem::take(&mut self.buffer);
        b.resize(self.h.cluster() as usize, 0);
        self.file.read(at, &mut b).inspect_err(|_| (self.say)("ERROR: I/O error in check_refcounts_l2"))?;
        let how = self.entries(&mut b, at, times, active);
        self.buffer = b;
        how
    }

    fn entries(&mut self, b: &mut [u8], table: u64, times: u64, active: u64) -> Result<()> {
        let (extended, data_file, cluster) = (self.h.extended_l2(), self.h.has_data_file(), self.h.cluster());
        let step = if extended { 16 } else { 8 };
        // Where the next one would be if they were together.
        let mut next = 0;
        let (mut allocated, mut fragmented, mut compressed) = (0, 0, 0);
        // Clusters one after another with the same flag, the first time: (first, how many, the flag).
        let mut run = (0, 0, 0);
        for i in 0..b.len() / step {
            let e = &b[i * step..];
            let mut entry = number(e);
            let bitmap = if extended { number(&e[8..]) } else { 0 };
            if entry | bitmap == 0 {
                continue;
            }
            // With subclusters the bit of zeros says nothing.
            let what = kind(if extended { with_parts(entry) } else { entry }, data_file);
            if what != Kind::Compressed && entry & L2_RESERVED != 0 {
                self.wrong(|| format!("ERROR found l2 entry with reserved bits set: {entry:x}"));
            }
            match what {
                Kind::Compressed => {
                    if entry & COPIED != 0 {
                        let mask = (1u64 << (62 - (self.h.cluster_bits - 8))) - 1;
                        self.wrong(|| format!("ERROR: coffset={:#x}: copied flag must never be set for compressed clusters", entry & mask));
                        entry &= !COPIED;
                    }
                    if data_file {
                        self.wrong(|| format!("ERROR compressed cluster {i} with data file, entry={entry:#x}"));
                        continue;
                    }
                    if bitmap != 0 {
                        self.wrong(|| format!("ERROR compressed cluster {i} with non-zero subcluster allocation bitmap, entry={entry:#x}"));
                        continue;
                    }
                    let (at, len) = self.h.compressed(entry);
                    self.mark(at, len, times);
                    allocated += 1;
                    compressed += 1;
                    // They have always to be read again in part.
                    fragmented += 1;
                }
                Kind::Normal | Kind::ZeroAllocated => {
                    let at = entry & OFFSET;
                    if (bitmap >> 32) & bitmap != 0 {
                        self.wrong(|| format!("ERROR offset={at:x}: Allocated cluster has corrupted subcluster allocation bitmap"));
                    }
                    if !at.is_multiple_of(cluster) && self.unaligned(b, table, i, at, active > 0)? {
                        continue;
                    }
                    allocated += 1;
                    if next != 0 && at != next {
                        fragmented += 1;
                    }
                    next = at + cluster;
                    if data_file {
                        self.flags_wrong |= entry & COPIED == 0;
                    } else if self.quiet {
                        let c = at >> self.h.cluster_bits;
                        if run.1 > 0 && run.0 + run.1 == c && run.2 == entry & COPIED {
                            run.1 += 1;
                        } else {
                            self.mark_run(run, times, active);
                            run = (c, 1, entry & COPIED);
                        }
                    } else {
                        self.mark(at, cluster, times);
                    }
                }
                Kind::Unallocated if bitmap as u32 != 0 => {
                    self.wrong(|| "ERROR: Unallocated cluster has non-zero subcluster allocation map".into());
                }
                Kind::Unallocated | Kind::Zero => {}
            }
            if self.odd && self.quiet {
                return Ok(());
            }
        }
        self.mark_run(run, times, active);
        self.report.allocated += allocated * active;
        self.report.fragmented += fragmented * active;
        self.report.compressed += compressed * active;
        Ok(())
    }

    fn mark_run(&mut self, (first, n, flag): (u64, u64, u64), times: u64, active: u64) {
        let bits = self.h.cluster_bits;
        if n > 0 && self.mark(first << bits, n << bits, times) && active > 0 {
            let which = if flag != 0 { &mut self.copied } else { &mut self.shared };
            which.add_run(first, n, 1, &mut |_, _| {});
        }
    }

    /// An entry that points inside of a cluster. Returns whether it points nowhere now.
    fn unaligned(&mut self, b: &mut [u8], table: u64, i: usize, at: u64, active: bool) -> Result<bool> {
        let extended = self.h.extended_l2();
        let step = if extended { 16 } else { 8 };
        let e = &mut b[i * step..][..step];
        let has_data = if extended { number(&e[8..]) as u32 != 0 } else { number(e) & ZERO == 0 };
        if has_data {
            self.wrong(|| format!("ERROR offset={at:x}: Data cluster is not properly aligned; L2 entry corrupted."));
            return Ok(false);
        }
        let repair = self.fix == Fix::All && !self.quiet;
        let word = if repair { "Repairing" } else { "ERROR" };
        self.wrong(|| format!("{word} offset={at:x}: Preallocated cluster is not properly aligned; L2 entry corrupted."));
        if !repair {
            return Ok(false);
        }
        // It has nothing but zeros, so it can say that without a place.
        if extended {
            let map = number(&e[8..]);
            e[..8].fill(0);
            e[8..].copy_from_slice(&((map | map << 32) & 0xffff_ffff_0000_0000).to_be_bytes());
        } else {
            e.copy_from_slice(&ZERO.to_be_bytes());
        }
        let place = table + (i * step) as u64;
        if self.steps_on(place, step as u64, active) {
            (self.say)("ERROR: Overlap check failed");
            return Err(Error::code(EIO));
        }
        match self.file.write(place, e).and_then(|()| self.file.sync()) {
            Ok(()) => {
                self.report.corruptions -= 1;
                self.report.corruptions_fixed += 1;
                Ok(true)
            }
            Err(e) => {
                (self.say)(&format!("ERROR: Failed to overwrite L2 table entry: {}", strerror(e.code)));
                self.report.check_errors += 1;
                Ok(false)
            }
        }
    }

    /// Whether those bytes, which are said to be of a table of L2, are of some other table.
    fn steps_on(&self, at: u64, len: u64, active: bool) -> bool {
        let h = &self.h;
        let hits = |from: u64, size: u64| at < from.saturating_add(size) && from < at + len;
        let cluster = at >> h.cluster_bits;
        hits(0, h.cluster())
            || hits(h.l1_at, u64::from(h.l1_size) * 8)
            || hits(h.reftable_at, u64::from(h.reftable_clusters) * h.cluster())
            || hits(h.snapshots_at, snapshot::table_len(&self.t.snapshots))
            || self.t.snapshots.iter().any(|s| hits(s.l1_at, u64::from(s.l1_size) * 8))
            || self.t.refs.is_block(cluster)
            || (!active && self.t.l1.iter().any(|e| e & OFFSET != 0 && (e & OFFSET) >> h.cluster_bits == cluster))
    }

    /// The refcounts against what was counted. Returns the last cluster that is used or said to be.
    fn compare(&mut self, fix: Fix) -> Result<u64> {
        let (clusters, order) = (self.counts.len(), self.h.refcount_order);
        let per_block = self.h.block_entries();
        let per_page = (self.t.refs.pages.size() * 8) >> order;
        let (mut highest, mut told) = (0, false);
        let mut i = 0;
        while i < clusters {
            let end = clusters.min(i + 64);
            let have = match self.t.refs.page_of(self.file, i) {
                Ok(None) => {
                    // Nothing is said of a whole block. What is used there, if anything, comes next.
                    let block = i / per_block + 1;
                    let to = if block > self.t.refs.table().len() as u64 { clusters } else { clusters.min(block * per_block) };
                    match self.counts.next(i, to) {
                        None => {
                            i = to;
                            continue;
                        }
                        Some(c) if c / 64 > i / 64 => {
                            i = c / 64 * 64;
                            continue;
                        }
                        Some(_) => [0; 64],
                    }
                }
                Ok(Some(b)) => refcounts(b, order, (i % per_page) as usize),
                Err(e) => {
                    // A file can be very long with nothing in it. So only the first ones are told one by one, and then all that a block or a piece of it
                    // would have said is one line.
                    let astray = self.t.refs.table().get((i / per_block) as usize).is_some_and(|b| !(b & REFTABLE_OFFSET).is_multiple_of(self.h.cluster()));
                    let all = if astray { per_block } else { per_page };
                    let to = clusters.min((i / all + 1) * all);
                    let why = strerror(e.code);
                    let one_by_one = if std::mem::replace(&mut told, true) { i } else { end.min(to) };
                    for c in i..one_by_one {
                        (self.say)(&format!("Can't get refcount for cluster {c}: {why}"));
                    }
                    if one_by_one < to {
                        (self.say)(&format!("Can't get refcount for clusters {one_by_one} to {}: {why}", to - 1));
                    }
                    self.report.check_errors += to - i;
                    i = to;
                    continue;
                }
            };
            let want = self.counts.group(i).unwrap_or([0; 64]);
            if have == want && end == i + 64 {
                if let Some(j) = want.iter().rposition(|&n| n != 0) {
                    highest = i + j as u64;
                }
            } else {
                for c in i..end {
                    let (have, want) = (have[(c - i) as usize], want[(c - i) as usize]);
                    if have | want != 0 {
                        highest = c;
                    }
                    if have != want {
                        self.differs(c, have, want, fix)?;
                    }
                }
            }
            i = end;
        }
        Ok(highest)
    }

    fn differs(&mut self, cluster: u64, have: u64, want: u64, fix: Fix) -> Result<()> {
        let repair = if have == 0 {
            self.rebuild = true;
            false
        } else if have > want {
            fix != Fix::No
        } else {
            fix == Fix::All
        };
        let what = match (repair, have < want) {
            (true, _) => "Repairing",
            (_, true) => "ERROR",
            _ => "Leaked",
        };
        self.tell(|| format!("{what} cluster {cluster} refcount={have} reference={want}"));
        let fixed = repair && self.t.refs.change(self.file, cluster, want.wrapping_sub(have) as i64).is_ok();
        let r = &mut self.report;
        *match (fixed, have < want) {
            (true, true) => &mut r.corruptions_fixed,
            (true, false) => &mut r.leaks_fixed,
            (false, true) => &mut r.corruptions,
            (false, false) => &mut r.leaks,
        } += 1;
        if fixed && self.t.full() { self.t.commit(self.file) } else { Ok(()) }
    }

    /// Whether each pointer of the active disk says rightly that nobody else uses its cluster.
    fn flags(&mut self) -> Result<()> {
        let r = &self.report;
        // With only the leaks to repair, it is done when the refcounts are known to be right.
        let repair = self.fix == Fix::All || (self.fix == Fix::Leaks && r.check_errors + r.corruptions + r.leaks == 0);
        let word = if repair { "Repairing" } else { "ERROR" };
        let (extended, data_file, bits) = (self.h.extended_l2(), self.h.has_data_file(), self.h.cluster_bits);
        let step = if extended { 16 } else { 8 };
        let page = self.t.l2.size();
        let mut b = vec![0; self.h.cluster() as usize];
        for i in 0..self.t.l1.len() {
            let entry = self.t.l1[i];
            let table = entry & OFFSET;
            if table == 0 {
                continue;
            }
            // An error of the refcounts has been said already.
            let Ok(n) = self.t.refs.get(self.file, table >> bits) else { continue };
            if (n == 1) != (entry & COPIED != 0) {
                self.tell(|| format!("{word} OFLAG_COPIED L2 cluster: l1_index={i} l1_entry={entry:x} refcount={n}"));
                if repair {
                    self.t.l1[i] = entry ^ COPIED;
                    self.t.l1_changed(i);
                    self.report.corruptions_fixed += 1;
                } else {
                    self.report.corruptions += 1;
                }
            }
            self.has_read(self.h.cluster() / 8)?;
            if let Err(e) = self.table(table, page, &mut b) {
                (self.say)(&format!("ERROR: Could not read L2 table: {}", strerror(e.code)));
                return Err(e);
            }
            let mut checked = false;
            for (j, e) in b.chunks_exact(step).enumerate() {
                let entry = number(e);
                if !matches!(kind(if extended { with_parts(entry) } else { entry }, data_file), Kind::Normal | Kind::ZeroAllocated) {
                    continue;
                }
                let n = if data_file {
                    1
                } else {
                    match self.t.refs.get(self.file, (entry & OFFSET) >> bits) {
                        Ok(n) => n,
                        Err(_) => continue,
                    }
                };
                if (n == 1) == (entry & COPIED != 0) {
                    continue;
                }
                self.tell(|| format!("{word} OFLAG_COPIED data cluster: l2_entry={entry:x} refcount={n}"));
                if !repair {
                    self.report.corruptions += 1;
                    continue;
                }
                if !checked && (!table.is_multiple_of(self.h.cluster()) || self.steps_on(table, self.h.cluster(), true)) {
                    (self.say)("ERROR: Could not write L2 table; metadata overlap check failed: Input/output error");
                    return Err(Error::code(EIO));
                }
                checked = true;
                let map = if extended { number(&e[8..]) } else { 0 };
                self.t.set_entry_in(self.file, table, j as u64, entry ^ COPIED, map)?;
                self.report.corruptions_fixed += 1;
            }
            if repair && self.t.full() {
                self.t.commit(self.file)?;
            }
        }
        if repair { self.t.commit(self.file) } else { Ok(()) }
    }

    /// A table as it is now, also what is not in the file yet.
    fn table(&mut self, at: u64, page: u64, b: &mut [u8]) -> Result<()> {
        if !at.is_multiple_of(page) {
            return self.file.read(at, b);
        }
        for (b, at) in b.chunks_exact_mut(page as usize).zip((at..).step_by(page as usize)) {
            b.copy_from_slice(self.t.l2.get(self.file, at)?);
        }
        Ok(())
    }
}
