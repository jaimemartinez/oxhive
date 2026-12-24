//! XFS, versions 4 and 5.
//!
//! Its journal is not applied: if it was not closed properly, that is said.

use crate::disk::{Area, be16, be32, be64, slice, take, u8_};
use crate::fs::{Each, Extent, Fs, Kind, Name, Out, Stat, copy};
use crate::parts::text;
use anyhow::{Context, Result, bail, ensure};
use std::collections::HashSet;

struct Xfs {
    area: Area,
    block: u64,
    ag_blocks: u64,
    ag_count: u64,
    ag_log: u32,
    per_block_log: u32,
    inode_size: usize,
    root: u64,
    folder_block: u64,
    v5: bool,
    /// Whether the entries of the folders say what kind of file they are.
    typed: bool,
    notes: Vec<String>,
}

struct Inode {
    mode: u16,
    size: u64,
    modified: i64,
    format: u8,
    count: u64,
    realtime: bool,
    fork: Vec<u8>,
}

pub fn open(area: Area) -> Result<(Box<dyn Fs>, String)> {
    let b = take(&*area, 0, 512)?;
    let (block, version, incompat) = (u64::from(be32(&b, 4)?), be16(&b, 100)?, be32(&b, 216)?);
    let v5 = version & 15 == 5;
    ensure!(v5 || version & 15 == 4, "its version is not known here");
    ensure!(block.is_power_of_two() && (512..=65536).contains(&block), "its block size is not valid");
    ensure!(!v5 || incompat & !0xff == 0, "it uses functions of XFS that are not known here ({incompat:#x})");
    ensure!(b[192] <= 7 && b[124] <= 32 && b[123] <= 8, "its description is damaged");
    let folder_block = block << b[192];
    ensure!(folder_block <= 65536, "its description is damaged");
    let mut x = Xfs {
        block,
        ag_blocks: be32(&b, 84)?.into(),
        ag_count: be32(&b, 88)?.into(),
        ag_log: b[124].into(),
        per_block_log: b[123].into(),
        inode_size: be16(&b, 104)?.into(),
        root: be64(&b, 56)?,
        folder_block,
        v5,
        typed: if v5 { incompat & 1 != 0 } else { version & 0x8000 != 0 && be32(&b, 200)? & 0x200 != 0 },
        notes: vec![],
        area,
    };
    ensure!((256..=2048).contains(&x.inode_size) && x.ag_blocks > 0, "its description is damaged");
    let (log, len) = (be64(&b, 48)?, u64::from(be32(&b, 96)?));
    let closed = if log == 0 { None } else { x.closed(log, len).ok().flatten() };
    if closed != Some(true) {
        x.notes.push("It was in use when it was copied. The changes that were only in its journal are not seen here, so what was changing then may be missing or wrong".into());
    }
    x.stat(x.root).context("its first folder cannot be read")?;
    Ok((Box::new(x), text(&b[108..120])))
}

impl Xfs {
    fn place(&self, block: u64) -> Result<u64> {
        let (ag, at) = (block >> self.ag_log, block & ((1 << self.ag_log) - 1));
        ensure!(ag < self.ag_count && at < self.ag_blocks, "the file system points outside of itself");
        Ok((ag * self.ag_blocks + at) * self.block)
    }

    /// Whether the last thing in the journal is that it was closed; `None` if it is not known.
    fn closed(&self, log: u64, blocks: u64) -> Result<Option<bool>> {
        let (start, len) = (self.place(log)?, blocks.checked_mul(self.block).context("wrong size")?);
        ensure!(len <= 2 << 30, "too large");
        let (mut last, mut at) = (None::<(u64, u64)>, 0);
        const PIECE: u64 = 1 << 20;
        while at < len {
            let b = take(&*self.area, start + at, PIECE.min(len - at) as usize)?;
            for (i, s) in b.as_chunks::<512>().0.iter().enumerate() {
                if be32(s, 0)? == 0xfeed_babe {
                    let order = be64(s, 16)?;
                    if last.is_none_or(|l| order > l.0) {
                        last = Some((order, at + i as u64 * 512));
                    }
                }
            }
            at += PIECE;
        }
        let Some((_, at)) = last else { return Ok(None) };
        let h = take(&*self.area, start + at, 512)?;
        // Headers of 32 KiB of journal each.
        let size = be32(&h, 320)?;
        let headers = if be32(&h, 4)? & 2 != 0 { u64::from(size.div_ceil(32768)).max(1) } else { 1 };
        let op = take(&*self.area, start + (at + headers * 512) % len, 512)?;
        Ok(Some(be32(&h, 40)? == 1 && op[9] & 0x20 != 0))
    }

    fn inode(&self, n: u64) -> Result<Inode> {
        let block = n >> self.per_block_log;
        let b = take(&*self.area, self.place(block)? + (n & ((1 << self.per_block_log) - 1)) * self.inode_size as u64, self.inode_size)?;
        ensure!(b.starts_with(b"IN"), "a folder names a file that does not exist");
        let v3 = b[4] >= 3;
        let start = if v3 { 176 } else { 100 };
        let flags = if v3 { be64(&b, 120)? } else { 0 };
        let end = if b[82] == 0 { b.len() } else { start + usize::from(b[82]) * 8 };
        let time = be64(&b, 40)?;
        Ok(Inode {
            mode: be16(&b, 2)?,
            size: be64(&b, 56)?,
            modified: if flags & 8 != 0 { (time / 1_000_000_000) as i64 - (1 << 31) } else { i64::from((time >> 32) as i32) },
            format: b[5],
            count: if flags & 16 != 0 { be64(&b, 24)? } else { be32(&b, 76)?.into() },
            realtime: be16(&b, 90)? & 1 != 0,
            fork: slice(&b, start, end.saturating_sub(start))?.to_vec(),
        })
    }

    fn record(&self, r: &[u8], out: &mut Vec<Extent>) -> Result<()> {
        let (a, b) = (be64(r, 0)?, be64(r, 8)?);
        let (from, start, len) = ((a & !(1 << 63)) >> 9, (a & 0x1ff) << 43 | b >> 21, b & 0x1f_ffff);
        // Reserved, but nothing was written there yet: it reads as zeros.
        let at = if a >> 63 == 1 { None } else { Some(self.place(start)?) };
        out.push(Extent { from: from.checked_mul(self.block).context("wrong place")?, len: len * self.block, at });
        ensure!(out.len() <= 4 << 20, "the file is in too many pieces");
        Ok(())
    }

    fn extents(&self, i: &Inode) -> Result<Vec<Extent>> {
        let mut out = vec![];
        match i.format {
            2 => {
                ensure!(i.count <= i.fork.len() as u64 / 16, "the map of the file is damaged");
                for r in i.fork.as_chunks::<16>().0.iter().take(i.count as usize) {
                    self.record(r, &mut out)?;
                }
            }
            3 => {
                let (level, count, most) = (be16(&i.fork, 0)?, be16(&i.fork, 2)? as usize, (i.fork.len() - 4) / 16);
                ensure!((1..=8).contains(&level) && count <= most, "the map of the file is damaged");
                for n in 0..count {
                    self.tree(be64(&i.fork, 4 + most * 8 + n * 8)?, level - 1, &mut out)?;
                }
            }
            _ => bail!("the file is kept in a way that is not known"),
        }
        Ok(out)
    }

    fn tree(&self, block: u64, level: u16, out: &mut Vec<Extent>) -> Result<()> {
        let b = take(&*self.area, self.place(block)?, self.block as usize)?;
        let head = if self.v5 { 72 } else { 24 };
        let (count, most) = (be16(&b, 6)? as usize, (b.len() - head) / 16);
        ensure!((b.starts_with(b"BMAP") || b.starts_with(b"BMA3")) && be16(&b, 4)? == level && count <= most, "the map of the file is damaged");
        for n in 0..count {
            if level == 0 {
                self.record(slice(&b, head + n * 16, 16)?, out)?;
            } else {
                self.tree(be64(&b, head + most * 8 + n * 8)?, level - 1, out)?;
            }
        }
        Ok(())
    }

    fn short(&self, b: &[u8], each: Each) -> Result<()> {
        let wide = u8_(b, 1)? > 0;
        let size = if wide { 8 } else { 4 };
        let mut at = 2 + size;
        for _ in 0..if wide { b[1].max(b[0]) } else { b[0] } {
            let len = u8_(b, at)? as usize;
            let name = slice(b, at + 3, len)?;
            at += 3 + len + usize::from(self.typed);
            let node = if wide { be64(b, at)? } else { be32(b, at)?.into() };
            at += size;
            each(Name { name: String::from_utf8_lossy(name).into_owned(), node })?;
        }
        Ok(())
    }

    fn entries(&self, b: &[u8], each: Each) -> Result<()> {
        let (mut at, end) = match &b[..4] {
            b"XD2B" | b"XDB3" => {
                let count = be32(b, b.len() - 8)? as usize;
                (if self.v5 { 64 } else { 16 }, count.checked_mul(8).and_then(|n| (b.len() - 8).checked_sub(n)).context("a folder is damaged")?)
            }
            b"XD2D" | b"XDD3" => (if self.v5 { 64 } else { 16 }, b.len()),
            [0, 0, 0, 0] => return Ok(()),
            _ => bail!("a folder is damaged"),
        };
        while at + 8 <= end {
            if be16(b, at)? == 0xffff {
                let len = be16(b, at + 2)? as usize;
                ensure!(len >= 8, "a folder is damaged");
                at += len;
                continue;
            }
            let (node, len) = (be64(b, at)?, u8_(b, at + 8)? as usize);
            let name = slice(b, at + 9, len)?;
            ensure!(len > 0, "a folder is damaged");
            if name != b"." && name != b".." {
                each(Name { name: String::from_utf8_lossy(name).into_owned(), node })?;
            }
            at += (11 + len + usize::from(self.typed)).next_multiple_of(8);
        }
        Ok(())
    }
}

impl Fs for Xfs {
    fn root(&self) -> u64 {
        self.root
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
        let refused = (i.realtime && kind == Kind::File).then_some("it is in another device");
        Ok(Stat { kind, size: i.size, modified: i.modified, mode: Some(u32::from(i.mode) & 0o7777), refused })
    }

    fn list(&self, folder: u64, each: Each) -> Result<()> {
        let i = self.inode(folder)?;
        ensure!(i.mode >> 12 == 4, "it is not a folder");
        if i.format == 1 {
            return self.short(&i.fork, each);
        }
        // After this come the indexes, which repeat the names.
        let mut pieces: Vec<Extent> = self.extents(&i)?.into_iter().filter(|e| e.from < 1 << 35).collect();
        pieces.sort_by_key(|e| e.from);
        let mut seen = HashSet::new();
        let end = pieces.last().map_or(0, |e| e.from + e.len);
        for e in &pieces {
            // A block of a folder may be in several pieces.
            let mut from = e.from - e.from % self.folder_block;
            while from < e.from + e.len {
                if from + self.folder_block <= end && seen.insert(from) {
                    let mut b = Vec::with_capacity(self.folder_block as usize);
                    let here: Vec<Extent> = pieces.iter().filter(|p| p.from < from + self.folder_block && p.from + p.len > from).map(|p| {
                        let skip = from.saturating_sub(p.from);
                        Extent { from: (p.from + skip) - from, len: p.len - skip, at: p.at.map(|a| a + skip) }
                    }).collect();
                    copy(&self.area, &here, self.folder_block, &mut |p| { b.extend(p); Ok(()) })?;
                    self.entries(&b, each)?;
                }
                from += self.folder_block;
            }
        }
        Ok(())
    }

    fn read(&self, file: u64, out: Out) -> Result<()> {
        let i = self.inode(file)?;
        ensure!(i.mode >> 12 == 8, "it is not a file");
        ensure!(!i.realtime, "it is in another device");
        copy(&self.area, &self.extents(&i)?, i.size, out)
    }

    fn target(&self, link: u64) -> Result<String> {
        let i = self.inode(link)?;
        ensure!(i.mode >> 12 == 10 && i.size <= 4096, "it is not a link that can be read");
        if i.format == 1 {
            return Ok(String::from_utf8_lossy(slice(&i.fork, 0, i.size as usize)?).into_owned());
        }
        let (mut b, head) = (vec![], if self.v5 { 56 } else { 0 });
        for e in self.extents(&i)? {
            for n in 0..e.len / self.block {
                if b.len() as u64 >= i.size {
                    break;
                }
                let part = take(&*self.area, e.at.context("the link is damaged")? + n * self.block, self.block as usize)?;
                b.extend(&part[head..]);
            }
        }
        b.truncate(i.size as usize);
        Ok(String::from_utf8_lossy(&b).into_owned())
    }

    fn notes(&self) -> Vec<String> {
        self.notes.clone()
    }
}
