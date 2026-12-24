//! Bytes of a disk, or of a part of one. Everything read here was written by the guest and may be
//! hostile: sizes and positions are checked before use, and nothing here allocates what they say.

use anyhow::{Result, bail, ensure};
use std::cell::RefCell;
use std::rc::Rc;

#[allow(clippy::len_without_is_empty)] // none is
pub trait Bytes {
    fn len(&self) -> u64;
    /// Fills `buf`, or fails.
    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()>;
}

pub type Area = Rc<dyn Bytes>;

/// Nothing that describes a file system needs more than this at once.
pub const MOST: usize = 8 << 20;

pub fn take(a: &dyn Bytes, at: u64, len: usize) -> Result<Vec<u8>> {
    ensure!(len <= MOST, "a structure of the file system says that it takes {len} bytes");
    let mut b = vec![0; len];
    a.read(at, &mut b)?;
    Ok(b)
}

fn part<const N: usize>(b: &[u8], at: usize) -> Result<[u8; N]> {
    match at.checked_add(N).and_then(|end| b.get(at..end)) {
        Some(s) => Ok(s.try_into().expect("of that length")),
        None => bail!("a structure of the file system is cut short"),
    }
}

pub fn u8_(b: &[u8], at: usize) -> Result<u8> { Ok(part::<1>(b, at)?[0]) }
pub fn le16(b: &[u8], at: usize) -> Result<u16> { Ok(u16::from_le_bytes(part(b, at)?)) }
pub fn le32(b: &[u8], at: usize) -> Result<u32> { Ok(u32::from_le_bytes(part(b, at)?)) }
pub fn le64(b: &[u8], at: usize) -> Result<u64> { Ok(u64::from_le_bytes(part(b, at)?)) }
pub fn be16(b: &[u8], at: usize) -> Result<u16> { Ok(u16::from_be_bytes(part(b, at)?)) }
pub fn be32(b: &[u8], at: usize) -> Result<u32> { Ok(u32::from_be_bytes(part(b, at)?)) }
pub fn be64(b: &[u8], at: usize) -> Result<u64> { Ok(u64::from_be_bytes(part(b, at)?)) }

pub fn slice(b: &[u8], at: usize, len: usize) -> Result<&[u8]> {
    match at.checked_add(len).and_then(|end| b.get(at..end)) {
        Some(s) => Ok(s),
        None => bail!("a structure of the file system is cut short"),
    }
}

/// A piece of another area.
pub struct Slice {
    of: Area,
    start: u64,
    len: u64,
}

impl Slice {
    pub fn area(of: &Area, start: u64, len: u64) -> Result<Area> {
        ensure!(start.checked_add(len).is_some_and(|end| end <= of.len()), "a partition ends after its disk");
        Ok(Rc::new(Self { of: of.clone(), start, len }))
    }
}

impl Bytes for Slice {
    fn len(&self) -> u64 {
        self.len
    }

    fn read(&self, at: u64, buf: &mut [u8]) -> Result<()> {
        ensure!(at.checked_add(buf.len() as u64).is_some_and(|end| end <= self.len), "the file system points outside its partition");
        self.of.read(self.start + at, buf)
    }
}

/// Pieces of others, one after another: a logical volume.
pub struct Joined {
    /// Where each one begins here, in order; its length; and where it is.
    pub parts: Vec<(u64, u64, Area, u64)>,
}

impl Bytes for Joined {
    fn len(&self) -> u64 {
        self.parts.last().map_or(0, |p| p.0 + p.1)
    }

    fn read(&self, mut at: u64, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let i = self.parts.partition_point(|p| p.0 <= at);
            let Some((start, len, area, from)) = i.checked_sub(1).map(|i| &self.parts[i]) else { bail!("outside the volume") };
            let skip = at - start;
            ensure!(skip < *len, "the file system points outside its volume");
            let n = buf.len().min(usize::try_from(len - skip).unwrap_or(usize::MAX));
            let (now, rest) = buf.split_at_mut(n);
            area.read(from + skip, now)?;
            (at, buf) = (at + n as u64, rest);
        }
        Ok(())
    }
}

const BLOCK: u64 = 64 << 10;
const KEPT: usize = 512;

type Load = Box<dyn FnMut(u64, &mut [u8]) -> Result<()>>;

/// Number of the block, when it was last used, and its contents.
type Kept = (u64, u64, Vec<u8>);

/// Remembers the last blocks: a file system is read in small pieces, many of them near others.
pub struct Cached {
    len: u64,
    load: RefCell<Load>,
    kept: RefCell<(u64, Vec<Kept>)>,
}

impl Cached {
    pub fn area(len: u64, load: Load) -> Area {
        Rc::new(Self { len, load: RefCell::new(load), kept: Default::default() })
    }
}

impl Bytes for Cached {
    fn len(&self) -> u64 {
        self.len
    }

    fn read(&self, mut at: u64, mut buf: &mut [u8]) -> Result<()> {
        ensure!(at.checked_add(buf.len() as u64).is_some_and(|end| end <= self.len), "the disk ends before that");
        // Large pieces are contents of files, which are read once.
        if buf.len() as u64 >= 4 * BLOCK {
            return (self.load.borrow_mut())(at, buf);
        }
        while !buf.is_empty() {
            let (n, skip) = (at / BLOCK, (at % BLOCK) as usize);
            let mut kept = self.kept.borrow_mut();
            kept.0 += 1;
            let turn = kept.0;
            let i = match kept.1.iter().position(|k| k.0 == n) {
                Some(i) => i,
                None => {
                    let mut block = vec![0; BLOCK.min(self.len - n * BLOCK) as usize];
                    (self.load.borrow_mut())(n * BLOCK, &mut block)?;
                    if kept.1.len() >= KEPT {
                        let oldest = kept.1.iter().enumerate().min_by_key(|(_, k)| k.1).map_or(0, |(i, _)| i);
                        kept.1.swap_remove(oldest);
                    }
                    kept.1.push((n, turn, block));
                    kept.1.len() - 1
                }
            };
            kept.1[i].1 = turn;
            let block = &kept.1[i].2[skip..];
            let len = block.len().min(buf.len());
            let (now, rest) = buf.split_at_mut(len);
            now.copy_from_slice(&block[..len]);
            (at, buf) = (at + len as u64, rest);
        }
        Ok(())
    }
}
