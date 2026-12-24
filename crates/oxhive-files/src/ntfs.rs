//! NTFS.
//!
//! Its journal is not applied: if it was not closed properly, that is said.

use crate::disk::{Area, le16, le32, le64, slice, take, u8_};
use crate::fs::{Each, Extent, Fs, Kind, Name, Out, Stat, copy, zeros};
use crate::parts::utf16;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;

const INFO: u32 = 0x10;
const LIST: u32 = 0x20;
const LABEL: u32 = 0x60;
const DATA: u32 = 0x80;
const ROOT: u32 = 0x90;
const NODES: u32 = 0xa0;
const REPARSE: u32 = 0xc0;
const NUMBER: u64 = (1 << 48) - 1;

struct Ntfs {
    area: Area,
    cluster: u64,
    record: usize,
    /// Where the table of files is.
    table: Vec<Extent>,
    notes: Vec<String>,
}

/// An attribute: its contents here, or the pieces where they are.
struct Attr {
    kind: u32,
    name: String,
    flags: u16,
    first: u64,
    body: Body,
}

enum Body {
    Here(Vec<u8>),
    Apart { pieces: Vec<Extent>, size: u64, valid: u64, unit: u64 },
}

/// Each sector ends in a number that says whether it was written whole; the bytes that belong
/// there are at the beginning.
fn whole(b: &mut [u8], magic: &[u8]) -> Result<()> {
    ensure!(b.starts_with(magic), "a record is damaged");
    let (at, count) = (le16(b, 4)? as usize, le16(b, 6)? as usize);
    ensure!(count == b.len() / 512 + 1 && at + count * 2 <= 510, "a record is damaged");
    let check = [b[at], b[at + 1]];
    for n in 1..count {
        let end = n * 512 - 2;
        ensure!(b[end..end + 2] == check, "a record was only written in part");
        b.copy_within(at + n * 2..at + n * 2 + 2, end);
    }
    Ok(())
}

pub fn open(area: Area) -> Result<(Box<dyn Fs>, String)> {
    let b = take(&*area, 0, 512)?;
    let sector = u64::from(le16(&b, 11)?);
    ensure!([512, 1024, 2048, 4096].contains(&sector), "its sector size is not valid");
    let cluster = sector * match b[13] { n @ 1..=128 if n.is_power_of_two() => n.into(), n @ 244.. => 1 << (256 - u64::from(n)), _ => bail!("its cluster size is not valid") };
    let record = match b[64] as i8 { n @ 1.. => n as u64 * cluster, n @ -16..=-9 => 1 << -n, _ => bail!("its record size is not valid") } as usize;
    ensure!((512..=65536).contains(&record) && cluster <= 2 << 20, "its description is damaged");
    let start = le64(&b, 48)?.checked_mul(cluster).context("wrong place")?;
    let mut fs = Ntfs { area, cluster, record, table: vec![Extent { from: 0, len: record as u64, at: Some(start) }], notes: vec![] };
    // The table describes itself, and may need part of what it describes to say the rest.
    let first = fs.attrs(&fs.raw(0)?)?;
    fs.table = first.into_iter().find_map(|a| match a { Attr { kind: DATA, body: Body::Apart { pieces, .. }, .. } => Some(pieces), _ => None }).context("its table of files is not found")?;
    if let Body::Apart { pieces, .. } = fs.stream(0, DATA, "")?.context("its table of files is not found")?.body {
        fs.table = pieces;
    }
    let label = fs.stream(3, LABEL, "").ok().flatten().and_then(|a| match a.body { Body::Here(b) => Some(utf16(&b)), _ => None }).unwrap_or_default();
    if !fs.closed().unwrap_or(false) {
        fs.notes.push("It was in use, or asleep with fast startup, when it was copied. What was changing then may be missing or wrong".into());
    }
    fs.stat(5).context("its first folder cannot be read")?;
    Ok((Box::new(fs), label))
}

fn runs(b: &[u8], mut vcn: u64, cluster: u64) -> Result<Vec<Extent>> {
    let (mut at, mut lcn, mut out) = (0, 0i64, vec![]);
    while let Some(&head) = b.get(at).filter(|h| **h != 0) {
        let (l, o) = (usize::from(head & 15), usize::from(head >> 4));
        ensure!((1..=8).contains(&l) && o <= 8, "the map of the file is damaged");
        let number = |b: &[u8], signed: bool| b.iter().rev().fold(if signed && b.last().is_some_and(|x| x & 0x80 != 0) { -1i64 } else { 0 }, |n, x| n << 8 | i64::from(*x));
        let len = u64::try_from(number(slice(b, at + 1, l)?, false)).ok().filter(|n| *n > 0).context("the map of the file is damaged")?;
        let at_ = if o == 0 { None } else {
            lcn = lcn.checked_add(number(slice(b, at + 1 + l, o)?, true)).context("the map of the file is damaged")?;
            Some(u64::try_from(lcn).ok().and_then(|n| n.checked_mul(cluster)).context("the map of the file is damaged")?)
        };
        let bytes = |n: u64| n.checked_mul(cluster).filter(|n| *n < 1 << 60).context("the map of the file is damaged");
        out.push(Extent { from: bytes(vcn)?, len: bytes(len)?, at: at_ });
        ensure!(out.len() <= 4 << 20, "the file is in too many pieces");
        vcn = vcn.checked_add(len).context("the map of the file is damaged")?;
        at += 1 + l + o;
    }
    Ok(out)
}

impl Ntfs {
    fn raw(&self, n: u64) -> Result<Vec<u8>> {
        let at = n.checked_mul(self.record as u64).context("a folder names a file that does not exist")?;
        let mut b = Vec::with_capacity(self.record);
        let mut p = at;
        while b.len() < self.record {
            let i = self.table.partition_point(|e| e.from + e.len <= p);
            let e = self.table.get(i).filter(|e| e.from <= p).context("a folder names a file that does not exist")?;
            let len = (self.record - b.len()).min((e.from + e.len - p) as usize);
            b.extend(take(&*self.area, e.at.context("the table of files has a gap")? + p - e.from, len)?);
            p += len as u64;
        }
        whole(&mut b, b"FILE")?;
        Ok(b)
    }

    fn attrs(&self, b: &[u8]) -> Result<Vec<Attr>> {
        let (mut at, mut out) = (le16(b, 20)? as usize, vec![]);
        while let Some(kind) = le32(b, at).ok().filter(|k| *k != u32::MAX) {
            let len = le32(b, at + 4)? as usize;
            ensure!(len >= 24, "a file is damaged");
            let a = slice(b, at, len)?;
            at += len;
            let name = utf16(slice(a, le16(a, 10)? as usize, usize::from(a[9]) * 2)?);
            let (first, body) = if a[8] == 0 {
                (0, Body::Here(slice(a, le16(a, 20)? as usize, le32(a, 16)? as usize)?.to_vec()))
            } else {
                let first = le64(a, 16)?;
                let pieces = runs(a.get(le16(a, 32)? as usize..).context("a file is damaged")?, first, self.cluster)?;
                let unit = match le16(a, 34)? { 0 => 0, n @ 1..=8 => self.cluster << n, _ => bail!("a file is damaged") };
                (first, Body::Apart { pieces, size: le64(a, 48)?, valid: le64(a, 56)?, unit })
            };
            out.push(Attr { kind, name, flags: le16(a, 12)?, first, body });
        }
        Ok(out)
    }

    /// An attribute of a file, joined if it is described in several records.
    fn stream(&self, n: u64, kind: u32, name: &str) -> Result<Option<Attr>> {
        let b = self.raw(n)?;
        ensure!(le16(&b, 22)? & 1 != 0, "that file was deleted");
        let mut all = self.attrs(&b)?;
        if let Some(i) = all.iter().position(|a| a.kind == LIST) {
            let list = self.bytes(&all[i], 1 << 20)?;
            let (mut at, mut seen) = (0, HashSet::from([n]));
            while at + 26 <= list.len() {
                let len = le16(&list, at + 4)? as usize;
                ensure!(len >= 26, "a file is damaged");
                let other = le64(&list, at + 16)? & NUMBER;
                if le32(&list, at)? == kind && seen.insert(other) {
                    ensure!(seen.len() <= 4096, "a file is in too many pieces");
                    let o = self.raw(other)?;
                    ensure!(le64(&o, 32)? & NUMBER == n, "a file is damaged");
                    all.extend(self.attrs(&o)?);
                }
                at += len;
            }
        }
        let mut found: Vec<Attr> = all.into_iter().filter(|a| a.kind == kind && a.name == name).collect();
        found.sort_by_key(|a| a.first);
        let mut found = found.into_iter();
        let Some(mut one) = found.next() else { return Ok(None) };
        ensure!(one.first == 0, "part of a file is missing");
        for more in found {
            if let (Body::Apart { pieces, .. }, Body::Apart { pieces: p, .. }) = (&mut one.body, more.body) {
                ensure!(pieces.last().map_or(0, |e| e.from + e.len) == more.first * self.cluster, "part of a file is missing");
                pieces.extend(p);
            }
        }
        Ok(Some(one))
    }

    /// A small attribute, whole.
    fn bytes(&self, a: &Attr, most: u64) -> Result<Vec<u8>> {
        let mut out = vec![];
        if let Body::Apart { size, .. } = a.body {
            ensure!(size <= most, "a file is damaged");
        }
        self.pour(a, &mut |p| { out.extend(p); Ok(()) })?;
        Ok(out)
    }

    fn pour(&self, a: &Attr, out: Out) -> Result<()> {
        let (pieces, size, valid, unit) = match &a.body {
            Body::Here(b) => return out(b),
            Body::Apart { pieces, size, valid, unit } => (pieces, *size, (*valid).min(*size), *unit),
        };
        let covered = pieces.last().map_or(0, |e| e.from + e.len);
        ensure!(covered >= valid, "part of a file is missing");
        if a.flags & 0xff != 0 && unit > 0 {
            self.unpack(pieces, valid, unit, out)?;
        } else {
            copy(&self.area, pieces, valid, out)?;
        }
        // Space of the file where nothing was written yet: what the disk has there is of others.
        zeros(size - valid, out)
    }

    /// Compressed by units: those that take less than they should are packed.
    fn unpack(&self, pieces: &[Extent], size: u64, unit: u64, out: Out) -> Result<()> {
        ensure!(unit <= 1 << 20, "a file is damaged");
        let (mut done, mut i) = (0, 0);
        while done < size {
            while pieces.get(i).is_some_and(|e| e.from + e.len <= done) {
                i += 1;
            }
            let (mut raw, mut at, mut j) = (vec![], done, i);
            while at < done + unit && let Some(e) = pieces.get(j) {
                let len = (e.from + e.len).min(done + unit) - at;
                let Some(p) = e.at else { break };
                raw.extend(take(&*self.area, p + at - e.from, len as usize)?);
                (at, j) = (at + len, j + 1);
            }
            let want = unit.min(size - done) as usize;
            if raw.is_empty() {
                zeros(want as u64, out)?;
            } else if raw.len() as u64 == unit {
                out(&raw[..want])?;
            } else {
                let mut b = expand(&raw, unit as usize)?;
                b.resize(unit as usize, 0);
                out(&b[..want])?;
            }
            done += want as u64;
        }
        Ok(())
    }

    /// Whether Windows left nothing pending in its journal.
    fn closed(&self) -> Result<bool> {
        let log = self.stream(2, DATA, "")?.context("no journal")?;
        let Body::Apart { pieces, .. } = &log.body else { bail!("no journal") };
        let b = take(&*self.area, pieces.first().and_then(|e| e.at).context("no journal")?, 4096)?;
        if b.iter().all(|x| *x == 0xff) {
            return Ok(true);
        }
        ensure!(b.starts_with(b"RSTR"), "damaged journal");
        let at = le16(&b, 24)? as usize;
        let quiet = le16(&b, at + 12)? == 0xffff || le16(&b, at + 14)? & 2 != 0;
        // With fast startup it is asleep: the file where it sleeps says so.
        let mut asleep = false;
        self.list(5, &mut |n| {
            if n.name.eq_ignore_ascii_case("hiberfil.sys") && let Some(a) = self.stream(n.node, DATA, "")? && let Body::Apart { pieces, valid: 4.., .. } = &a.body && let Some(at) = pieces.first().and_then(|e| e.at) {
                asleep = take(&*self.area, at, 4)?.eq_ignore_ascii_case(b"hibr");
            }
            Ok(())
        })?;
        Ok(quiet && !asleep)
    }

    fn names(&self, b: &[u8], at: usize, depth: usize, seen: &mut HashSet<u64>, folder: u64, each: Each) -> Result<()> {
        ensure!(depth < 32, "a folder is damaged");
        let (mut p, end) = (at + le32(b, at)? as usize, at + le32(b, at + 4)? as usize);
        while p + 16 <= end.min(b.len()) {
            let (node, len, key, flags) = (le64(b, p)? & NUMBER, le16(b, p + 8)? as usize, le16(b, p + 10)? as usize, le32(b, p + 12)?);
            ensure!(len >= 16, "a folder is damaged");
            let e = slice(b, p, len)?;
            if flags & 1 != 0 {
                self.node(folder, le64(e, len - 8)?, depth + 1, seen, each)?;
            }
            if flags & 2 != 0 {
                break;
            }
            // The short names of MS-DOS repeat a file that has another one; and the first files
            // are those of the file system itself.
            if key >= 66 && u8_(e, 81)? != 2 && node >= 24 {
                each(Name { name: utf16(slice(e, 82, usize::from(u8_(e, 80)?) * 2)?), node })?;
            }
            p += len;
        }
        Ok(())
    }

    fn node(&self, folder: u64, vcn: u64, depth: usize, seen: &mut HashSet<u64>, each: Each) -> Result<()> {
        ensure!(seen.insert(vcn), "a folder is damaged");
        let root = self.stream(folder, ROOT, "$I30")?.context("a folder is damaged")?;
        let Body::Here(root) = root.body else { bail!("a folder is damaged") };
        let size = u64::from(le32(&root, 8)?);
        ensure!((512..=65536).contains(&size) && size.is_multiple_of(512), "a folder is damaged");
        let a = self.stream(folder, NODES, "$I30")?.context("a folder is damaged")?;
        let Body::Apart { pieces, .. } = &a.body else { bail!("a folder is damaged") };
        let from = vcn.checked_mul(if size >= self.cluster { self.cluster } else { 512 }).context("a folder is damaged")?;
        let mut b = vec![];
        while (b.len() as u64) < size {
            let p = from + b.len() as u64;
            let e = pieces.iter().find(|e| e.from <= p && p < e.from + e.len).context("a folder is damaged")?;
            b.extend(take(&*self.area, e.at.context("a folder is damaged")? + p - e.from, (size - b.len() as u64).min(e.from + e.len - p) as usize)?);
        }
        whole(&mut b, b"INDX")?;
        self.names(&b, 24, depth, seen, folder, each)
    }

    fn reparse(&self, node: u64) -> Result<Option<Vec<u8>>> {
        self.stream(node, REPARSE, "")?.map(|a| self.bytes(&a, 64 << 10)).transpose()
    }
}

/// LZNT1: pieces of 4 KiB, each one packed or not.
fn expand(b: &[u8], most: usize) -> Result<Vec<u8>> {
    let (mut out, mut at) = (Vec::with_capacity(most), 0);
    while at + 2 <= b.len() && out.len() < most {
        let head = le16(b, at)?;
        if head == 0 {
            break;
        }
        let part = slice(b, at + 2, usize::from(head & 0xfff) + 1)?;
        at += 2 + part.len();
        let start = out.len();
        if head & 0x8000 == 0 {
            out.extend(part);
        } else {
            let mut p = 0;
            while p < part.len() {
                let flags = part[p];
                p += 1;
                for bit in 0..8 {
                    if p >= part.len() {
                        break;
                    }
                    if flags >> bit & 1 == 0 {
                        out.push(part[p]);
                        p += 1;
                        continue;
                    }
                    let (pair, done) = (le16(part, p)?, out.len() - start);
                    p += 2;
                    // The more there is behind, the more bits say how far back to look.
                    let far = (done.max(1) - 1).checked_ilog2().map_or(4, |n| (n + 1).max(4));
                    ensure!(far <= 12, "a compressed file is damaged");
                    let (back, len) = (usize::from(pair >> (16 - far)) + 1, usize::from(pair & ((1 << (16 - far)) - 1)) + 3);
                    ensure!(back <= done && done + len <= 4096, "a compressed file is damaged");
                    for _ in 0..len {
                        out.push(out[out.len() - back]);
                    }
                }
            }
        }
        // Each piece is of 4 KiB, except the last one.
        if at + 2 <= b.len() && le16(b, at)? != 0 {
            out.resize(start + 4096, 0);
        }
    }
    ensure!(out.len() <= most, "a compressed file is damaged");
    Ok(out)
}

impl Fs for Ntfs {
    fn root(&self) -> u64 {
        5
    }

    fn stat(&self, node: u64) -> Result<Stat> {
        let b = self.raw(node)?;
        ensure!(le16(&b, 22)? & 1 != 0, "that file was deleted");
        let folder = le16(&b, 22)? & 2 != 0;
        let info = match self.stream(node, INFO, "")?.context("a file is damaged")?.body { Body::Here(b) => b, _ => bail!("a file is damaged") };
        let modified = (le64(&info, 8)? / 10_000_000) as i64 - 11_644_473_600;
        let tag = self.reparse(node)?.map(|b| le32(&b, 0)).transpose()?;
        let (mut kind, mut refused) = (if folder { Kind::Folder } else { Kind::File }, None);
        match tag {
            Some(0xa000_0003 | 0xa000_000c) => kind = Kind::Link,
            Some(0x8000_0017) => refused = Some("Windows keeps it compressed in a way that is not read here"),
            Some(0x8000_0013) => refused = Some("it is deduplicated by Windows Server, which is not read here"),
            _ => {}
        }
        let mut size = 0;
        if kind == Kind::File {
            match self.stream(node, DATA, "")? {
                Some(a) => {
                    size = match &a.body { Body::Here(b) => b.len() as u64, Body::Apart { size, .. } => *size };
                    if a.flags & 0x4000 != 0 {
                        refused = Some("it is encrypted inside the machine");
                    }
                }
                None => refused = refused.or(Some("its contents are not found")),
            }
            if le32(&info, 32)? & 0x40_0000 != 0 {
                refused = Some("its contents were in the cloud and not in the machine");
            }
        }
        Ok(Stat { kind, size, modified, mode: None, refused })
    }

    fn list(&self, folder: u64, each: Each) -> Result<()> {
        let root = self.stream(folder, ROOT, "$I30")?.context("it is not a folder")?;
        let Body::Here(b) = root.body else { bail!("a folder is damaged") };
        self.names(&b, 16, 0, &mut HashSet::new(), folder, each)
    }

    fn read(&self, file: u64, out: Out) -> Result<()> {
        let s = self.stat(file)?;
        ensure!(s.kind == Kind::File, "it is not a file");
        if let Some(why) = s.refused {
            bail!("{why}");
        }
        self.pour(&self.stream(file, DATA, "")?.context("its contents are not found")?, out)
    }

    fn target(&self, link: u64) -> Result<String> {
        let b = self.reparse(link)?.context("it is not a link")?;
        let base = if le32(&b, 0)? == 0xa000_000c { 20 } else { 16 };
        // The one to show, and if there is none the one it uses.
        let (at, len) = match le16(&b, 14)? { 0 => (le16(&b, 8)?, le16(&b, 10)?), n => (le16(&b, 12)?, n) };
        Ok(utf16(slice(&b, base + at as usize, len as usize)?))
    }

    fn notes(&self) -> Vec<String> {
        self.notes.clone()
    }
}
