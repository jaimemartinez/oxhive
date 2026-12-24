//! ext2, ext3 and ext4.
//!
//! The disk of a machine that was running has part of its last changes only in the journal. They
//! are applied here in memory, as Linux would when mounting it: without them a folder could lead
//! to blocks that are already of another file.

use crate::disk::{Area, Bytes, be16, be32, be64, le16, le32, slice, take, u8_};
use crate::fs::{Each, Extent, Fs, Kind, Name, Out, Stat, copy};
use crate::parts::text;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashMap;
use std::rc::Rc;

const COMPAT_JOURNAL: u32 = 4;
const EXTENTS: u32 = 0x40;
const RECOVER: u32 = 4;
const JOURNAL_APART: u32 = 8;
const META_BG: u32 = 0x10;
const WIDE: u32 = 0x80;
const INLINE: u32 = 0x8000;
/// Everything that is understood, or that only concerns whoever writes or a file on its own.
const KNOWN: u32 = 2 | RECOVER | META_BG | EXTENTS | WIDE | 0x100 | 0x200 | 0x400 | 0x2000 | 0x4000 | INLINE | 0x10000 | 0x20000;

const F_ENCRYPTED: u32 = 0x800;
const F_EXTENTS: u32 = 0x80000;
const F_INLINE: u32 = 0x1000_0000;

struct Ext {
    area: Area,
    block: u64,
    inodes: u32,
    per_group: u32,
    inode_size: u64,
    /// Where the table of inodes of each group begins.
    tables: Vec<u64>,
    notes: Vec<String>,
}

struct Inode {
    mode: u16,
    size: u64,
    modified: i64,
    flags: u32,
    map: [u8; 60],
}

/// `head` is the beginning of the volume.
pub fn kind(head: &[u8]) -> &'static str {
    let feature = |at: usize| le32(head, 1024 + at).unwrap_or(0);
    if feature(96) & (EXTENTS | WIDE | 0x200) != 0 { "ext4" } else if feature(92) & COMPAT_JOURNAL != 0 { "ext3" } else { "ext2" }
}

pub fn open(area: Area) -> Result<(Box<dyn Fs>, String)> {
    let sb = take(&*area, 1024, 1024)?;
    let shift = le32(&sb, 24)?;
    ensure!(shift <= 6, "its block size is not valid");
    let block = 1024u64 << shift;
    let incompat = le32(&sb, 96)?;
    ensure!(incompat & JOURNAL_APART == 0, "it is the journal of another file system");
    ensure!(incompat & !KNOWN == 0, "it uses functions of ext4 that are not known here ({:#x})", incompat & !KNOWN);
    let wide = incompat & WIDE != 0;
    let blocks = u64::from(le32(&sb, 4)?) | if wide { u64::from(le32(&sb, 336)?) << 32 } else { 0 };
    let (first, group, per_group, inodes) = (u64::from(le32(&sb, 20)?), u64::from(le32(&sb, 32)?), le32(&sb, 40)?, le32(&sb, 0)?);
    ensure!(group > 0 && per_group > 0 && blocks > first, "its description is damaged");
    let inode_size = if le32(&sb, 76)? == 0 { 128 } else { u64::from(le16(&sb, 88)?) };
    ensure!((128..=block).contains(&inode_size) && inode_size.is_power_of_two(), "its inode size is not valid");
    let desc = if wide { u64::from(le16(&sb, 254)?).max(32) } else { 32 };
    ensure!(desc <= 1024, "its description is damaged");
    let groups = (blocks - first).div_ceil(group);
    ensure!(groups <= 1 << 22 && groups * u64::from(per_group) >= u64::from(inodes), "its description is damaged");

    let mut e = Ext { area: area.clone(), block, inodes, per_group, inode_size, tables: vec![], notes: vec![] };
    let per_block = block / desc;
    let first_meta = if incompat & META_BG != 0 { u64::from(le32(&sb, 260)?) } else { u64::MAX };
    let sparse = le32(&sb, 100)? & 1 != 0;
    let has_super = |g: u64| -> u64 {
        let power = |mut n: u64, of: u64| { while n.is_multiple_of(of) { n /= of; } n == 1 };
        u64::from(!sparse || g <= 1 || g % 2 == 1 && (power(g, 3) || power(g, 5) || power(g, 7)))
    };
    let tables = |area: &Area| -> Result<Vec<u64>> {
        let mut out = vec![];
        for n in 0..groups.div_ceil(per_block) {
            let at = if n < first_meta { first + 1 + n } else { first + n * per_block * group + has_super(n * per_block) };
            let b = take(&**area, at.checked_mul(block).context("wrong place")?, block as usize)?;
            for d in b.chunks_exact(desc as usize).take((groups - n * per_block) as usize) {
                out.push(u64::from(le32(d, 8)?) | if desc >= 64 { u64::from(le32(d, 40)?) << 32 } else { 0 });
            }
        }
        Ok(out)
    };
    e.tables = tables(&area)?;
    if le32(&sb, 92)? & COMPAT_JOURNAL != 0 && incompat & RECOVER != 0 {
        let journal = le32(&sb, 224)?;
        if journal == 0 {
            e.notes.push("Its last changes are in a journal on another disk, and are not seen here".into());
        } else {
            match e.replay(journal) {
                Ok((changed, partial)) => {
                    if !changed.is_empty() {
                        e.area = Rc::new(Replayed { of: area, block, changed });
                        e.tables = tables(&e.area)?;
                    }
                    if partial {
                        e.notes.push("It was in use when it was copied. Some changes of its last seconds may be missing".into());
                    }
                }
                Err(why) => e.notes.push(format!("Its journal cannot be read ({why:#}), so the files that were changing when it was copied may be wrong")),
            }
        }
    }
    e.stat(2).context("its first folder cannot be read")?;
    Ok((Box::new(e), text(&sb[120..136])))
}

/// The volume with the blocks of its journal in their place.
struct Replayed {
    of: Area,
    block: u64,
    /// Block → its contents.
    changed: HashMap<u64, Vec<u8>>,
}

impl Bytes for Replayed {
    fn len(&self) -> u64 {
        self.of.len()
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        self.of.read(at, buf)?;
        let end = at + buf.len() as u64;
        for n in at / self.block..end.div_ceil(self.block) {
            if let Some(new) = self.changed.get(&n) {
                let start = n * self.block;
                let (from, to) = (start.max(at), (start + self.block).min(end));
                buf[(from - at) as usize..(to - at) as usize].copy_from_slice(&new[(from - start) as usize..(to - start) as usize]);
            }
        }
        Ok(())
    }
}

const MAGIC: u32 = 0xc03b_3998;
/// What is kept in memory of a journal. Those of Linux hold 1 GiB at most, and are never full.
const MOST_CHANGED: usize = 384 << 20;

impl Ext {
    fn inode(&self, n: u64) -> Result<Inode> {
        let i = u32::try_from(n).ok().filter(|i| (1..=self.inodes).contains(i)).context("a folder names a file that does not exist")? - 1;
        let table = *self.tables.get((i / self.per_group) as usize).context("a folder names a file that does not exist")?;
        let at = table.checked_mul(self.block).and_then(|t| t.checked_add(u64::from(i % self.per_group) * self.inode_size)).context("wrong place")?;
        let b = take(&*self.area, at, self.inode_size as usize)?;
        let mode = le16(&b, 0)?;
        let extra = if self.inode_size > 128 && le16(&b, 128)? >= 12 { i64::from(le32(&b, 136)? & 3) << 32 } else { 0 };
        Ok(Inode {
            mode,
            size: u64::from(le32(&b, 4)?) | u64::from(le32(&b, 108)?) << 32,
            modified: i64::from(le32(&b, 16)? as i32) + extra,
            flags: le32(&b, 32)?,
            map: slice(&b, 40, 60)?.try_into()?,
        })
    }

    fn extents(&self, i: &Inode) -> Result<Vec<Extent>> {
        let mut out = vec![];
        if i.flags & F_EXTENTS != 0 {
            self.tree(&i.map, None, &mut out)?;
        } else {
            let blocks = i.size.div_ceil(self.block);
            let mut next = 0;
            for n in 0..12 {
                self.pointers(le32(&i.map, n * 4)?, 0, &mut next, blocks, &mut out)?;
            }
            for depth in 1..=3 {
                self.pointers(le32(&i.map, (11 + depth) * 4)?, depth, &mut next, blocks, &mut out)?;
            }
        }
        Ok(out)
    }

    fn tree(&self, node: &[u8], depth: Option<u16>, out: &mut Vec<Extent>) -> Result<()> {
        ensure!(le16(node, 0)? == 0xf30a, "the map of the file is damaged");
        let (count, level) = (le16(node, 2)? as usize, le16(node, 6)?);
        ensure!(level <= 5 && depth.is_none_or(|d| level + 1 == d), "the map of the file is damaged");
        for e in (1..=count).map(|n| slice(node, n * 12, 12)) {
            let e = e?;
            if level > 0 {
                let at = (u64::from(le32(e, 4)?) | u64::from(le16(e, 8)?) << 32).checked_mul(self.block).context("wrong place")?;
                self.tree(&take(&*self.area, at, self.block as usize)?, Some(level), out)?;
                continue;
            }
            let (len, start) = (u64::from(le16(e, 4)?), u64::from(le32(e, 8)?) | u64::from(le16(e, 6)?) << 32);
            // Reserved, but nothing was written there yet: it reads as zeros.
            let (len, written) = if len > 32768 { (len - 32768, false) } else { (len, true) };
            out.push(Extent { from: u64::from(le32(e, 0)?) * self.block, len: len * self.block, at: if written { Some(start.checked_mul(self.block).context("wrong place")?) } else { None } });
            ensure!(out.len() <= 4 << 20, "the file is in too many pieces");
        }
        Ok(())
    }

    fn pointers(&self, block: u32, depth: usize, next: &mut u64, end: u64, out: &mut Vec<Extent>) -> Result<()> {
        let covers = (self.block / 4).pow(depth as u32);
        if *next >= end {
            return Ok(());
        }
        if block == 0 {
            *next += covers;
            return Ok(());
        }
        let at = u64::from(block) * self.block;
        if depth == 0 {
            let from = *next * self.block;
            match out.last_mut() {
                Some(l) if l.from + l.len == from && l.at.is_some_and(|a| a + l.len == at) => l.len += self.block,
                _ => out.push(Extent { from, len: self.block, at: Some(at) }),
            }
            ensure!(out.len() <= 4 << 20, "the file is in too many pieces");
            *next += 1;
            return Ok(());
        }
        for p in take(&*self.area, at, self.block as usize)?.as_chunks::<4>().0 {
            self.pointers(u32::from_le_bytes(*p), depth - 1, next, end, out)?;
        }
        Ok(())
    }

    /// What the finished changes of the journal leave in each block, and whether there may be more
    /// that is not understood here.
    fn replay(&self, inode: u32) -> Result<(HashMap<u64, Vec<u8>>, bool)> {
        let i = self.inode(inode.into())?;
        let extents = self.extents(&i)?;
        let read = |n: u64| -> Result<Vec<u8>> {
            let from = n * self.block;
            let e = extents.iter().find(|e| e.from <= from && from < e.from + e.len).context("it has a gap")?;
            take(&*self.area, e.at.context("it has a gap")? + from - e.from, self.block as usize)
        };
        let sb = read(0)?;
        ensure!(be32(&sb, 0)? == MAGIC && u64::from(be32(&sb, 12)?) == self.block, "it is damaged");
        let (features, first, mut seq, start) = (be32(&sb, 40)?, u64::from(be32(&sb, 20)?), be32(&sb, 24)?, u64::from(be32(&sb, 28)?));
        let (wide, v2, v3, fast) = (features & 2 != 0, features & 8 != 0, features & 16 != 0, features & 32 != 0);
        ensure!(features & !0x3f == 0, "it has functions that are not known here");
        let apart = if fast { u64::from(match be32(&sb, 84)? { 0 => 256, n => n }) } else { 0 };
        let end = u64::from(be32(&sb, 16)?).checked_sub(apart).context("it is damaged")?;
        ensure!(first > 0 && first < end && (start == 0 || (first..end).contains(&start)), "it is damaged");
        if start == 0 {
            return Ok((HashMap::new(), fast));
        }
        let tag = if v3 { 16 } else { 8 + if v2 { 2 } else { 0 } + if wide { 4 } else { 0 } };
        let mut writes: HashMap<u64, (u32, u64, bool)> = HashMap::new();
        let mut revoked: HashMap<u64, u32> = HashMap::new();
        // Of the change being read, which only counts if its end is there.
        let (mut some, mut none) = (vec![], vec![]);
        let (mut at, mut seen) = (start, 0);
        let forward = |n: u64| if n + 1 >= end { first } else { n + 1 };
        while seen < end {
            let b = read(at)?;
            if be32(&b, 0)? != MAGIC || be32(&b, 8)? != seq {
                break;
            }
            (at, seen) = (forward(at), seen + 1);
            match be32(&b, 4)? {
                1 => {
                    let mut p = 12;
                    let room = b.len() - if v2 || v3 { 4 } else { 0 };
                    while p + tag <= room {
                        let flags = if v3 { be32(&b, p + 4)? } else { u32::from(be16(&b, p + 6)?) };
                        let high = if !wide { 0 } else { be32(&b, p + 8)? };
                        some.push((u64::from(be32(&b, p)?) | u64::from(high) << 32, at, flags & 1 != 0));
                        (at, seen) = (forward(at), seen + 1);
                        p += tag + if flags & 2 == 0 { 16 } else { 0 };
                        if flags & 8 != 0 {
                            break;
                        }
                    }
                }
                2 => {
                    writes.extend(some.drain(..).map(|(block, at, escaped)| (block, (seq, at, escaped))));
                    revoked.extend(none.drain(..).map(|b| (b, seq)));
                    seq = seq.wrapping_add(1);
                }
                5 => {
                    let (used, size) = ((be32(&b, 12)? as usize).min(b.len()), if wide { 8 } else { 4 });
                    for p in (16..used).step_by(size).filter(|p| p + size <= used) {
                        none.push(if wide { be64(&b, p)? } else { be32(&b, p)?.into() });
                    }
                }
                _ => break,
            }
        }
        // Freed after it was written, and maybe already of something that is not in the journal.
        writes.retain(|block, w| revoked.get(block).is_none_or(|r| (w.0.wrapping_sub(*r) as i32) > 0));
        ensure!(writes.len().saturating_mul(self.block as usize) <= MOST_CHANGED, "it is too large");
        let mut out = HashMap::new();
        for (block, (_, at, escaped)) in writes {
            let mut b = read(at)?;
            if escaped {
                b[..4].copy_from_slice(&MAGIC.to_be_bytes());
            }
            out.insert(block, b);
        }
        Ok((out, fast))
    }
}

impl Fs for Ext {
    fn root(&self) -> u64 {
        2
    }

    fn stat(&self, node: u64) -> Result<Stat> {
        let i = self.inode(node)?;
        let kind = match i.mode >> 12 {
            8 => Kind::File,
            4 => Kind::Folder,
            10 => Kind::Link,
            1 | 2 | 6 | 12 => Kind::Other,
            _ => bail!("a folder names a file that is damaged"),
        };
        let refused = if i.flags & F_ENCRYPTED != 0 {
            Some("it is encrypted inside the machine")
        } else if i.flags & F_INLINE != 0 && kind != Kind::Link {
            Some("it is kept in a way that is not read here")
        } else {
            None
        };
        Ok(Stat { kind, size: i.size, modified: i.modified, mode: Some(u32::from(i.mode) & 0o7777), refused })
    }

    fn list(&self, folder: u64, each: Each) -> Result<()> {
        let s = self.stat(folder)?;
        ensure!(s.kind == Kind::Folder, "it is not a folder");
        if let Some(why) = s.refused {
            bail!("{why}");
        }
        let i = self.inode(folder)?;
        let block = self.block as usize;
        copy(&self.area, &self.extents(&i)?, i.size - i.size % self.block, &mut |piece| {
            for b in piece.chunks_exact(block) {
                let mut at = 0;
                while at + 8 <= block {
                    let len = match le16(b, at + 4)? as usize {
                        0 | 65535 if block == 65536 => 65536,
                        n => n,
                    };
                    let (node, size) = (le32(b, at)?, u8_(b, at + 6)? as usize);
                    if len < 8 || at + len > block {
                        // An empty piece of the folder; anything else is damage.
                        ensure!(b[at..].iter().all(|x| *x == 0), "a folder is damaged");
                        break;
                    }
                    if node != 0 && size > 0 {
                        let name = slice(b, at + 8, size)?;
                        if name != b"." && name != b".." {
                            each(Name { name: String::from_utf8_lossy(name).into_owned(), node: node.into() })?;
                        }
                    }
                    at += len;
                }
            }
            Ok(())
        })
    }

    fn read(&self, file: u64, out: Out) -> Result<()> {
        let s = self.stat(file)?;
        ensure!(s.kind == Kind::File, "it is not a file");
        if let Some(why) = s.refused {
            bail!("{why}");
        }
        let i = self.inode(file)?;
        copy(&self.area, &self.extents(&i)?, i.size, out)
    }

    fn target(&self, link: u64) -> Result<String> {
        let i = self.inode(link)?;
        ensure!(i.mode >> 12 == 10 && i.size <= 4096 && i.flags & F_ENCRYPTED == 0, "it is not a link that can be read");
        let mut b = vec![];
        if i.size < 60 && i.flags & F_EXTENTS == 0 {
            b.extend(&i.map[..i.size as usize]);
        } else {
            copy(&self.area, &self.extents(&i)?, i.size, &mut |p| { b.extend(p); Ok(()) })?;
        }
        Ok(String::from_utf8_lossy(&b).into_owned())
    }

    fn notes(&self) -> Vec<String> {
        self.notes.clone()
    }
}
