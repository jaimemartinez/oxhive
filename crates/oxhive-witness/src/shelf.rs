//! Reads and writes in order on one file, and where each node may write in it.
//!
//! Each of the two nodes has its half. In it, 4 groups of 2 headers and 2 areas each. A process that begins takes the
//! next group, so that a write of an earlier one that arrives late lands where nobody looks any more.

use std::fs::File;
use std::future::Future;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::pin::Pin;

/// What every drive writes whole or at least aligned.
pub const BLOCK: usize = 4096;
pub const GROUPS: u64 = 4;
pub const SLOTS: u64 = 2;
pub const HEADS: u64 = GROUPS * SLOTS * BLOCK as u64;
pub const AREA: u64 = 8 << 20;
/// Of one node. The headers have 1 MiB, almost all of it free.
pub const HALF: u64 = (1 << 20) + GROUPS * 2 * AREA;
pub const SIZE: u64 = 2 * HALF;
/// Most that one request may read, and the same for writing: an area and some headers.
pub const MOST: usize = AREA as usize + (1 << 20);
const MAX_OPS: usize = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    Read { at: u64, len: u32 },
    /// It is on the drive before the next one begins.
    Write { at: u64, data: Vec<u8> },
}

pub type Work<'a> = Pin<Box<dyn Future<Output = io::Result<Vec<Vec<u8>>>> + Send + 'a>>;

/// Who does them, in order. What it answers has one for each, empty for a write. After an error nobody knows which of
/// the writes were done, nor whether one will still be.
pub trait Shelf: Send {
    fn batch(&mut self, ops: Vec<Op>) -> Work<'_>;

    /// Whether something that was given up may still be done, as far as it is known here.
    fn pending(&mut self) -> bool {
        false
    }
}

pub fn head_at(half: usize, group: u64, slot: u64) -> u64 {
    half as u64 * HALF + (group * SLOTS + slot) * BLOCK as u64
}

pub fn area_at(half: usize, group: u64, area: u64) -> u64 {
    half as u64 * HALF + (1 << 20) + (group * 2 + area) * AREA
}

fn bad(m: &str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, m)
}

/// Whether node `half` may ask for that. Both read everything, and each one writes only its half.
pub fn check(ops: &[Op], half: Option<usize>) -> io::Result<()> {
    let (mut read, mut written) = (0, 0);
    for op in ops {
        let (at, len) = match op {
            Op::Read { at, len } => (*at, *len as u64),
            Op::Write { at, data } => (*at, data.len() as u64),
        };
        let end = at.checked_add(len).filter(|e| *e <= SIZE && len > 0).ok_or_else(|| bad("outside of the file"))?;
        if !at.is_multiple_of(BLOCK as u64) || !len.is_multiple_of(BLOCK as u64) {
            return Err(bad("not in whole blocks"));
        }
        match op {
            Op::Read { .. } => read += len as usize,
            Op::Write { .. } => {
                written += len as usize;
                let from = half.map_or(0, |h| h as u64 * HALF);
                if at < from || end > half.map_or(SIZE, |_| from + HALF) {
                    return Err(io::Error::new(ErrorKind::PermissionDenied, "that part is of the other node"));
                }
            }
        }
    }
    if ops.len() > MAX_OPS || read > MOST || written > MOST {
        return Err(bad("too much at once"));
    }
    Ok(())
}

pub fn encode(ops: &[Op]) -> Vec<u8> {
    let mut b = vec![ops.len() as u8];
    for op in ops {
        let (kind, at, len, data): (u8, _, _, &[u8]) = match op {
            Op::Read { at, len } => (0, at, *len, &[]),
            Op::Write { at, data } => (1, at, data.len() as u32, data),
        };
        b.push(kind);
        b.extend(at.to_be_bytes());
        b.extend(len.to_be_bytes());
        b.extend(data);
    }
    b
}

struct Bytes<'a>(&'a [u8]);

impl<'a> Bytes<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (a, rest) = self.0.split_at_checked(n).ok_or_else(|| bad("cut short"))?;
        self.0 = rest;
        Ok(a)
    }

    fn number<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        Ok(self.take(N)?.try_into().expect("of that length"))
    }

    fn end(&self) -> io::Result<()> {
        if self.0.is_empty() { Ok(()) } else { Err(bad("something is left over")) }
    }
}

pub fn decode(b: &[u8]) -> io::Result<Vec<Op>> {
    let mut b = Bytes(b);
    let n = b.number::<1>()?[0];
    let mut ops = vec![];
    for _ in 0..n {
        let kind = b.number::<1>()?[0];
        let (at, len) = (u64::from_be_bytes(b.number()?), u32::from_be_bytes(b.number()?));
        ops.push(match kind {
            0 => Op::Read { at, len },
            1 => Op::Write { at, data: b.take(len as usize)?.to_vec() },
            _ => return Err(bad("unknown request")),
        });
    }
    b.end()?;
    Ok(ops)
}

/// Without the zeros at the end of each block that was read, which are most of it.
pub fn encode_done(r: &io::Result<Vec<Vec<u8>>>) -> Vec<u8> {
    match r {
        Ok(all) => {
            let mut b = vec![0, all.len() as u8];
            for one in all {
                let used = one.iter().rposition(|x| *x != 0).map_or(0, |i| i + 1);
                let blocks = one.chunks(BLOCK).map(|c| c.iter().rposition(|x| *x != 0).map_or(0, |i| i + 1));
                b.extend((one.len() as u32).to_be_bytes());
                // Of a header only a little is used, and of an area almost all.
                if one.len() <= HEADS as usize {
                    b.push(1);
                    for (c, n) in one.chunks(BLOCK).zip(blocks) {
                        b.extend((n as u16).to_be_bytes());
                        b.extend(&c[..n]);
                    }
                } else {
                    b.push(0);
                    b.extend((used as u32).to_be_bytes());
                    b.extend(&one[..used]);
                }
            }
            b
        }
        Err(e) => [&[1], e.to_string().as_bytes()].concat(),
    }
}

pub fn decode_done(b: &[u8]) -> io::Result<Vec<Vec<u8>>> {
    let mut b = Bytes(b);
    if b.number::<1>()?[0] != 0 {
        return Err(io::Error::other(String::from_utf8_lossy(b.0).chars().filter(|c| !c.is_control()).take(300).collect::<String>()));
    }
    let n = b.number::<1>()?[0];
    let mut all = vec![];
    for _ in 0..n {
        let len = u32::from_be_bytes(b.number()?) as usize;
        if len > MOST || !len.is_multiple_of(BLOCK) {
            return Err(bad("too long"));
        }
        let mut one = vec![0; len];
        if b.number::<1>()?[0] == 1 {
            for c in one.chunks_mut(BLOCK) {
                let n = u16::from_be_bytes(b.number()?) as usize;
                c.get_mut(..n).ok_or_else(|| bad("too long"))?.copy_from_slice(b.take(n)?);
            }
        } else {
            let n = u32::from_be_bytes(b.number()?) as usize;
            one.get_mut(..n).ok_or_else(|| bad("too long"))?.copy_from_slice(b.take(n)?);
        }
        all.push(one);
    }
    b.end()?;
    Ok(all)
}

/// The file itself. It blocks for as long as its drive takes.
pub struct Disk(File);

/// What is read and written without the memory of this computer in between has to be in whole blocks there too.
struct Aligned {
    all: Vec<u8>,
    from: usize,
    len: usize,
}

impl Aligned {
    fn new(len: usize) -> Self {
        let all = vec![0; len + BLOCK];
        let from = all.as_ptr().align_offset(BLOCK).min(BLOCK);
        Self { all, from, len }
    }

    fn part(&mut self) -> &mut [u8] {
        &mut self.all[self.from..self.from + self.len]
    }
}

impl Disk {
    /// `shared`: other computers see it too, so what this one remembers of it is worth nothing.
    pub fn open(path: &Path, shared: bool) -> io::Result<Self> {
        let mut o = File::options();
        o.read(true).write(true);
        #[cfg(target_os = "linux")]
        {
            use rustix::fs::OFlags;
            use std::os::unix::fs::OpenOptionsExt;
            let direct = if shared { OFlags::DIRECT } else { OFlags::empty() };
            o.custom_flags((OFlags::NOFOLLOW | OFlags::DSYNC | direct).bits() as i32);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = shared;
        let f = o.open(path)?;
        if !f.metadata()?.is_file() || f.metadata()?.len() != SIZE {
            return Err(bad("it is not a file of votes, or it was cut short"));
        }
        Ok(Self(f))
    }

    pub fn run(&self, ops: &[Op]) -> io::Result<Vec<Vec<u8>>> {
        ops.iter()
            .map(|op| match op {
                Op::Read { at, len } => {
                    let mut b = Aligned::new(*len as usize);
                    self.read(b.part(), *at)?;
                    Ok(b.part().to_vec())
                }
                Op::Write { at, data } => {
                    let mut b = Aligned::new(data.len());
                    b.part().copy_from_slice(data);
                    self.write(b.part(), *at)?;
                    self.0.sync_data()?;
                    Ok(vec![])
                }
            })
            .collect()
    }

    #[cfg(unix)]
    fn read(&self, b: &mut [u8], at: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(&self.0, b, at)
    }

    #[cfg(unix)]
    fn write(&self, b: &[u8], at: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(&self.0, b, at)
    }

    #[cfg(not(unix))]
    fn read(&self, b: &mut [u8], at: u64) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        (&self.0).seek(SeekFrom::Start(at))?;
        (&self.0).read_exact(b)
    }

    #[cfg(not(unix))]
    fn write(&self, b: &[u8], at: u64) -> io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        (&self.0).seek(SeekFrom::Start(at))?;
        (&self.0).write_all(b)
    }
}

/// A new file with those blocks and nothing else, whole from the moment that it has its name.
pub fn create(path: &Path, first: &[Op], shared: bool) -> io::Result<()> {
    check(first, None)?;
    let folder = path.parent().ok_or_else(|| bad("without a folder"))?;
    let tmp = path.with_extension("new");
    let mut o = File::options();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let made = (|| {
        let f = o.open(&tmp)?;
        f.set_len(SIZE)?;
        f.sync_all()?;
        drop(f);
        Disk::open(&tmp, shared)?.run(first)?;
        std::fs::rename(&tmp, path)
    })();
    if made.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    made?;
    if cfg!(unix) { File::open(folder)?.sync_all() } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(x: u8) -> Vec<u8> {
        let mut b = vec![x; BLOCK];
        b[100..].fill(0);
        b
    }

    #[test]
    fn what_is_asked_and_answered_travels_whole() {
        let ops = vec![Op::Write { at: 0, data: block(7) }, Op::Read { at: HALF, len: 2 * BLOCK as u32 }];
        let sent = encode(&ops);
        assert_eq!(decode(&sent).unwrap(), ops);
        for n in 0..sent.len() {
            assert!(decode(&sent[..n]).is_err());
        }
        let done = vec![vec![], [block(1), block(0)].concat(), vec![3; HEADS as usize + BLOCK]];
        let sent = encode_done(&Ok(done.clone()));
        assert_eq!(decode_done(&sent).unwrap(), done);
        for n in 0..sent.len() {
            assert!(decode_done(&sent[..n]).is_err());
        }
        assert_eq!(decode_done(&encode_done(&Err(io::Error::other("full")))).unwrap_err().to_string(), "full");
    }

    #[test]
    fn each_one_writes_only_its_half() {
        let w = |at, blocks: usize| [Op::Write { at, data: vec![0; blocks * BLOCK] }];
        assert!(check(&w(0, 1), Some(0)).is_ok() && check(&w(HALF, 1), Some(1)).is_ok());
        assert!(check(&w(HALF, 1), Some(0)).is_err() && check(&w(0, 1), Some(1)).is_err());
        assert!(check(&w(HALF - BLOCK as u64, 2), Some(0)).is_err());
        assert!(check(&w(1, 1), Some(0)).is_err() && check(&w(SIZE, 1), None).is_err());
        assert!(check(&[Op::Read { at: u64::MAX - 4095, len: 4096 }], Some(0)).is_err());
        assert!(check(&[Op::Read { at: 0, len: 0 }], Some(0)).is_err());
        assert_eq!(area_at(1, GROUPS - 1, 1) + AREA, SIZE);
    }

    #[test]
    fn a_file_is_created_whole() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("v");
        create(&path, &[Op::Write { at: HALF, data: block(9) }], false).unwrap();
        let f = Disk::open(&path, false).unwrap();
        assert_eq!(f.run(&[Op::Read { at: HALF, len: BLOCK as u32 }]).unwrap(), [block(9)]);
        f.run(&[Op::Write { at: 0, data: block(5) }]).unwrap();
        assert_eq!(f.run(&[Op::Read { at: 0, len: BLOCK as u32 }]).unwrap(), [block(5)]);
        std::fs::write(d.path().join("short"), "x").unwrap();
        assert!(Disk::open(&d.path().join("short"), false).is_err());
    }
}
