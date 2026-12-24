//! FAT12, FAT16 and FAT32: the partition that starts a system with UEFI, and small drives.

use crate::disk::{Area, le16, le32, slice, take};
use crate::fs::{Each, Extent, Fs, Kind, Name, Out, Stat, copy};
use crate::parts::utf16;
use anyhow::{Context, Result, bail, ensure};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

struct Fat {
    area: Area,
    bits: u32,
    table: u64,
    /// First byte of cluster 2.
    data: u64,
    cluster: u64,
    clusters: u32,
    /// Where the first folder is: a place of its own, or a cluster in FAT32.
    root: Result<(u64, u64), u32>,
    /// A file has no number of its own, so what its folder says of it is remembered by the place
    /// of its entry.
    seen: RefCell<HashMap<u64, (Stat, u32)>>,
}

pub fn looks(b: &[u8]) -> bool {
    let bytes = le16(b, 11).unwrap_or(0);
    b.get(510..512) == Some(&[0x55, 0xaa]) && [512, 1024, 2048, 4096].contains(&bytes) && b[13].is_power_of_two() && (1..=2).contains(&b[16]) && b[21] >= 0xf0 && [0xeb, 0xe9].contains(&b[0])
}

pub fn open(area: Area) -> Result<(Box<dyn Fs>, String)> {
    let b = take(&*area, 0, 512)?;
    let sector = u64::from(le16(&b, 11)?);
    let or = |small: u64, large: u64| if small != 0 { small } else { large };
    let (cluster, reserved, copies) = (u64::from(b[13]) * sector, u64::from(le16(&b, 14)?), u64::from(b[16]));
    let (names, total) = (u64::from(le16(&b, 17)?) * 32, or(le16(&b, 19)?.into(), le32(&b, 32)?.into()));
    let fat = or(le16(&b, 22)?.into(), le32(&b, 36)?.into());
    let table = reserved * sector;
    let first = table + copies * fat * sector;
    let data = first + names.div_ceil(sector) * sector;
    ensure!(reserved > 0 && fat > 0 && total * sector > data, "its description is damaged");
    let clusters = u32::try_from((total * sector - data) / cluster)?;
    let bits = match clusters { 0..4085 => 12, 4085..65525 => 16, _ => 32 };
    ensure!(u64::from(clusters + 2) * u64::from(bits) / 8 <= fat * sector, "its description is damaged");
    let root = if bits == 32 { Err(le32(&b, 44)?) } else { Ok((first, names)) };
    let f = Fat { area, bits, table, data, cluster, clusters, root, seen: Default::default() };
    let mut label = String::new();
    f.entries(0, &mut |e, _, _| {
        if e[11] & 0x3f == 8 {
            label = String::from_utf8_lossy(&e[..11]).trim().into();
        }
        Ok(())
    })?;
    Ok((Box::new(f), label))
}

/// What is done with an entry, the place where it is and its long name.
type Entry<'a> = &'a mut dyn FnMut(&[u8], u64, Option<String>) -> Result<()>;

impl Fat {
    fn next(&self, n: u32) -> Result<Option<u32>> {
        let at = self.table + u64::from(n) * u64::from(self.bits) / 8;
        let b = take(&*self.area, at, if self.bits == 32 { 4 } else { 2 })?;
        let (v, end) = match self.bits {
            12 => (u32::from(le16(&b, 0)?) >> (4 * (n & 1)) & 0xfff, 0xff7),
            16 => (le16(&b, 0)?.into(), 0xfff7),
            _ => (le32(&b, 0)? & 0x0fff_ffff, 0x0fff_fff7),
        };
        ensure!(v != end, "a file has a bad cluster");
        Ok((v < end).then_some(v))
    }

    /// The pieces of the chain that begins at `first`, up to `most` bytes.
    fn chain(&self, first: u32, most: u64) -> Result<(Vec<Extent>, u64)> {
        let (mut out, mut len, mut now) = (Vec::<Extent>::new(), 0, Some(first));
        let mut seen = HashSet::new();
        while let Some(n) = now.filter(|_| len < most) {
            ensure!((2..self.clusters + 2).contains(&n) && seen.insert(n), "the list of pieces of a file is damaged");
            let at = self.data + u64::from(n - 2) * self.cluster;
            match out.last_mut() {
                Some(l) if l.at.is_some_and(|a| a + l.len == at) => l.len += self.cluster,
                _ => out.push(Extent { from: len, len: self.cluster, at: Some(at) }),
            }
            len += self.cluster;
            now = self.next(n)?;
        }
        Ok((out, len))
    }

    /// Each entry in use, the place where it is and its long name.
    fn entries(&self, folder: u64, each: Entry) -> Result<()> {
        let first = if folder == 0 { self.root } else { Ok((0, 0)) };
        let pieces = match (folder, first) {
            (0, Ok((at, len))) => vec![Extent { from: 0, len, at: Some(at) }],
            (0, Err(cluster)) => self.chain(cluster, 64 << 20)?.0,
            _ => self.chain(self.known(folder)?.1, 64 << 20)?.0,
        };
        let mut long: Vec<(u8, Vec<u8>)> = vec![];
        for p in pieces {
            let mut at = p.at.expect("never zeros");
            for _ in 0..p.len / 32 {
                let e = take(&*self.area, at, 32)?;
                at += 32;
                match (e[0], e[11]) {
                    (0, _) => return Ok(()),
                    (0xe5, _) => long.clear(),
                    (n, 0x0f) => {
                        if n & 0x40 != 0 {
                            long.clear();
                        }
                        long.push((e[13], [&e[1..11], &e[14..26], &e[28..32]].concat()));
                    }
                    _ => {
                        let sum = e[..11].iter().fold(0u8, |s, b| s.rotate_right(1).wrapping_add(*b));
                        let whole = !long.is_empty() && long.iter().all(|l| l.0 == sum);
                        let name = whole.then(|| {
                            let all: Vec<u8> = long.iter().rev().flat_map(|l| l.1.clone()).collect();
                            let end = all.as_chunks::<2>().0.iter().position(|c| *c == [0, 0] || *c == [0xff, 0xff]).unwrap_or(all.len() / 2);
                            utf16(&all[..end * 2])
                        });
                        long.clear();
                        each(&e, at - 32, name)?;
                    }
                }
            }
        }
        Ok(())
    }

    fn known(&self, node: u64) -> Result<(Stat, u32)> {
        if let Some(k) = self.seen.borrow().get(&node) {
            return Ok(k.clone());
        }
        ensure!(node.is_multiple_of(32) && node >= self.table, "that file does not exist");
        read_entry(&take(&*self.area, node, 32)?)
    }
}

/// Days since 1970, from the date of FAT, which has no time zone.
fn when(date: u16, time: u16) -> i64 {
    let (y, m, d) = (i64::from(date >> 9) + 1980, i64::from(date >> 5 & 15), i64::from(date & 31));
    if m == 0 || d == 0 {
        return 0;
    }
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = y * 365 + y / 4 - y / 100 + y / 400 + (m * 153 + 2) / 5 + d - 1 - 719_468;
    days * 86400 + i64::from(time >> 11) * 3600 + i64::from(time >> 5 & 63) * 60 + i64::from(time & 31) * 2
}

fn read_entry(e: &[u8]) -> Result<(Stat, u32)> {
    ensure!(e[0] != 0 && e[0] != 0xe5 && e[11] & 8 == 0, "that file does not exist");
    let folder = e[11] & 0x10 != 0;
    let stat = Stat {
        kind: if folder { Kind::Folder } else { Kind::File },
        size: if folder { 0 } else { le32(e, 28)?.into() },
        modified: when(le16(e, 24)?, le16(e, 22)?),
        mode: None,
        refused: None,
    };
    Ok((stat, u32::from(le16(e, 26)?) | u32::from(le16(e, 20)?) << 16))
}

fn short(e: &[u8]) -> Result<String> {
    // The first character of a name in Japanese is kept as another, because it means "deleted".
    let first = if e[0] == 5 { 0xe5 } else { e[0] };
    let part = |b: &[u8], lower: bool| {
        let s: String = b.iter().map(|c| if c.is_ascii() { *c as char } else { char::REPLACEMENT_CHARACTER }).collect();
        if lower { s.trim_end().to_ascii_lowercase() } else { s.trim_end().to_string() }
    };
    let mut base = slice(e, 0, 8)?.to_vec();
    base[0] = first;
    let (name, ext) = (part(&base, e[12] & 8 != 0), part(slice(e, 8, 3)?, e[12] & 16 != 0));
    Ok(if ext.is_empty() { name } else { format!("{name}.{ext}") })
}

impl Fs for Fat {
    fn root(&self) -> u64 {
        0
    }

    fn stat(&self, node: u64) -> Result<Stat> {
        if node == 0 {
            return Ok(Stat { kind: Kind::Folder, size: 0, modified: 0, mode: None, refused: None });
        }
        Ok(self.known(node)?.0)
    }

    fn list(&self, folder: u64, each: Each) -> Result<()> {
        ensure!(self.stat(folder)?.kind == Kind::Folder, "it is not a folder");
        self.entries(folder, &mut |e, at, long| {
            if e[11] & 8 != 0 || e[0] == b'.' {
                return Ok(());
            }
            let name = match long {
                Some(n) => n,
                None => short(e)?,
            };
            let mut seen = self.seen.borrow_mut();
            if seen.len() > 100_000 {
                seen.clear();
            }
            seen.insert(at, read_entry(e)?);
            drop(seen);
            each(Name { name, node: at })
        })
    }

    fn read(&self, file: u64, out: Out) -> Result<()> {
        let (stat, first) = self.known(file)?;
        ensure!(stat.kind == Kind::File, "it is not a file");
        if stat.size == 0 {
            return Ok(());
        }
        let (pieces, len) = self.chain(first, stat.size)?;
        ensure!(len >= stat.size, "the file is cut short");
        copy(&self.area, &pieces, stat.size, out)
    }

    fn target(&self, _: u64) -> Result<String> {
        bail!("FAT has no links")
    }

    fn notes(&self) -> Vec<String> {
        let first = take(&*self.area, self.table, 8).context("").ok();
        // Windows and Linux clear this bit while they have it open.
        let dirty = match (self.bits, first) {
            (16, Some(b)) => le16(&b, 2).is_ok_and(|v| v & 0x8000 == 0),
            (32, Some(b)) => le32(&b, 4).is_ok_and(|v| v & 0x0800_0000 == 0),
            _ => false,
        };
        if dirty { vec!["It was in use when it was copied: the files that were changing may be incomplete".into()] } else { vec![] }
    }
}
