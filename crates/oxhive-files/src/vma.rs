//! Reads a backup of Proxmox VE (`.vma`, also inside gzip or zstd) from its beginning to its end.
//!
//! Written from the description of the format, `vma_spec.txt` in the repository of its QEMU
//! (<https://git.proxmox.com/?p=pve-qemu.git;a=blob;f=vma_spec.txt>), and from nothing else. Numbers
//! are big-endian. A header names the disks and carries the definition of the machine; then come
//! pieces of up to 59 clusters of 64 KiB, each saying which of its blocks of 4 KiB are not zero, and
//! only those follow. Each header has an MD5; the data has no sum, so only what is around it, if it
//! is compressed, can say that a byte changed.
//!
//! What comes from outside is not believed: whatever does not add up ends the reading.

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, Read};

pub const CLUSTER: usize = 64 << 10;
const BLOCK: usize = 4 << 10;
const HEAD: usize = 12288;
const EXTENT: usize = 512;
/// A name or a definition is at most 64 KiB; there are 256 of each, and names of disks.
const MOST_HEAD: usize = HEAD + (48 << 20);
const MOST_DISKS: usize = 40;
const MOST_DISK: u64 = 16 << 40;
/// Of all together: what it takes to remember which clusters have come goes with it.
const MOST_ALL: u64 = 64 << 40;
/// How far back a piece of zstd may look, which is what is kept of it in memory: what the program `zstd` admits if nothing is said.
const WINDOW: u64 = 128 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    pub name: String,
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Head {
    /// The definition of the machine, as qm.conf(5) says.
    pub config: String,
    pub disks: Vec<Disk>,
    /// Whether it keeps the memory of a running machine, which is not used.
    pub memory: bool,
}

/// What comes out of one, in this order: the head, and then clusters in any.
pub enum Piece<'a> {
    Head(&'a Head),
    /// Which disk, where, and its bytes: fewer only at the end of the disk. Those of zeros do not come.
    Data(usize, u64, &'a [u8]),
}

fn be16(b: &[u8], at: usize) -> u16 {
    u16::from_be_bytes([b[at], b[at + 1]])
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

/// As RFC 1321 says. It is no protection against anybody, only against damage.
pub fn md5(data: &[u8]) -> [u8; 16] {
    const TURNS: [[u32; 4]; 4] = [[7, 12, 17, 22], [5, 9, 14, 20], [4, 11, 16, 23], [6, 10, 15, 21]];
    let mut s = [0x6745_2301u32, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    let sines: Vec<u32> = (1..=64).map(|i| (f64::from(i).sin().abs() * 4_294_967_296.) as u32).collect();
    let mut last = data[data.len() / 64 * 64..].to_vec();
    last.push(0x80);
    while last.len() % 64 != 56 {
        last.push(0);
    }
    last.extend((data.len() as u64 * 8).to_le_bytes());
    for block in data.as_chunks::<64>().0.iter().chain(last.as_chunks::<64>().0) {
        let [mut a, mut b, mut c, mut d] = s;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => (b & c | !b & d, i),
                1 => (d & b | !d & c, (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), 7 * i % 16),
            };
            let word = u32::from_le_bytes(block[g * 4..g * 4 + 4].try_into().unwrap());
            let turned = a.wrapping_add(f).wrapping_add(sines[i]).wrapping_add(word).rotate_left(TURNS[i / 16][i % 4]);
            (a, d, c, b) = (d, c, b, b.wrapping_add(turned));
        }
        for (s, v) in s.iter_mut().zip([a, b, c, d]) {
            *s = s.wrapping_add(v);
        }
    }
    let mut out = [0; 16];
    out.chunks_mut(4).zip(s).for_each(|(o, v)| o.copy_from_slice(&v.to_le_bytes()));
    out
}

/// With its own place taken as zeros.
fn sum_is_right(b: &mut [u8], at: usize) -> bool {
    let said: [u8; 16] = b[at..at + 16].try_into().unwrap();
    b[at..at + 16].fill(0);
    let right = md5(b) == said;
    b[at..at + 16].copy_from_slice(&said);
    right
}

// ---- What is around ----

/// zstd allows several frames in a row, and some that are not data.
struct Zstd<R> {
    from: R,
    d: ruzstd::decoding::FrameDecoder,
    open: bool,
    /// How many had a sum, and how many did not.
    sums: std::rc::Rc<std::cell::Cell<(u64, u64)>>,
}

impl<R: BufRead> Read for Zstd<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        use ruzstd::decoding::{BlockDecodingStrategy, errors::{FrameDecoderError, ReadFrameHeaderError}};
        let other = |e: FrameDecoderError| std::io::Error::other(e.to_string());
        loop {
            while self.open && self.d.can_collect() < buf.len() && !self.d.is_finished() {
                let more = buf.len() - self.d.can_collect();
                self.d.decode_blocks(&mut self.from, BlockDecodingStrategy::UptoBytes(more)).map_err(other)?;
            }
            if self.open && self.d.can_collect() > 0 || buf.is_empty() {
                return self.d.read(buf);
            }
            if self.open {
                let (with, without) = self.sums.get();
                self.sums.set(match self.d.get_checksum_from_data() {
                    Some(said) if self.d.get_calculated_checksum() != Some(said) => return Err(std::io::Error::other("its sum does not match")),
                    Some(_) => (with + 1, without),
                    None => (with, without + 1),
                });
                self.open = false;
            }
            if self.from.fill_buf()?.is_empty() {
                return Ok(0);
            }
            match self.d.reset(&mut self.from) {
                Ok(()) => self.open = true,
                Err(FrameDecoderError::ReadFrameHeaderError(ReadFrameHeaderError::SkipFrame { length, .. })) => {
                    std::io::copy(&mut self.from.by_ref().take(length.into()), &mut std::io::sink())?;
                }
                Err(e) => return Err(other(e)),
            }
        }
    }
}

/// Everything in one. Returns whether all of it had a sum around that was checked.
pub fn read(mut from: impl BufRead, give: &mut dyn FnMut(Piece) -> Result<()>) -> Result<bool> {
    let mut first = [0; 4];
    from.read_exact(&mut first).context("the backup is empty or incomplete")?;
    let mut from = std::io::BufReader::with_capacity(1 << 20, (&first[..]).chain(from));
    match first {
        [0x1f, 0x8b, ..] => {
            inside(&mut flate2::bufread::MultiGzDecoder::new(from), give)?;
            Ok(true)
        }
        [0x28, 0xb5, 0x2f, 0xfd] | [0x50..=0x5f, 0x2a, 0x4d, 0x18] => {
            let sums = std::rc::Rc::new(std::cell::Cell::new((0, 0)));
            let mut d = ruzstd::decoding::FrameDecoder::new();
            d.set_max_window_size(WINDOW);
            inside(&mut Zstd { from, d, open: false, sums: sums.clone() }, give)?;
            Ok(sums.get().0 > 0 && sums.get().1 == 0)
        }
        [0x89, b'L', b'Z', b'O'] => bail!("it is compressed with LZO, which is not read here: make the backup there with ZSTD, GZIP or without compression"),
        _ => {
            inside(&mut from, give)?;
            Ok(false)
        }
    }
}

// ---- The format ----

/// Until it is full or there is no more.
fn fill(from: &mut dyn Read, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match from.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(more) => n += more,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => bail!("the backup is incomplete"),
            Err(e) => return Err(e).context("the backup is damaged"),
        }
    }
    Ok(n)
}

fn exact(from: &mut dyn Read, buf: &mut [u8]) -> Result<()> {
    ensure!(fill(from, buf)? == buf.len(), "the backup is incomplete");
    Ok(())
}

/// What is kept at a place of the buffer of texts: its length and then its bytes.
fn blob(all: &[u8], at: u32, little: bool) -> Option<&[u8]> {
    let b = all.get(at as usize..)?;
    let n = [*b.first()?, *b.get(1)?];
    b.get(2..)?.get(..if little { u16::from_le_bytes(n) } else { u16::from_be_bytes(n) }.into())
}

fn name(all: &[u8], at: u32, little: bool) -> Option<&str> {
    let text = std::str::from_utf8(blob(all, at, little)?.strip_suffix(&[0])?).ok()?;
    (!text.is_empty() && text.len() < 100 && text.bytes().all(|b| b.is_ascii_graphic())).then_some(text)
}

struct Seen {
    disk: Option<usize>,
    size: u64,
    clusters: Vec<u64>,
    left: u64,
}

fn header(from: &mut dyn Read) -> Result<([u8; 16], Head, Vec<Option<Seen>>)> {
    let mut h = vec![0; HEAD];
    let n = fill(from, &mut h)?;
    ensure!(n < 263 || &h[257..262] != b"ustar", "it is a .tar and not the backup of a machine: a backup of a container has one inside, and those cannot come");
    ensure!(n >= 8 && h.starts_with(b"VMA\0"), "it is not a backup of a machine of Proxmox VE (.vma)");
    ensure!(n == HEAD, "the backup is incomplete");
    ensure!(be32(&h, 4) == 1, "it is of a version of the format that is not known here");
    let (at, len, whole) = (be32(&h, 48) as usize, be32(&h, 52) as usize, be32(&h, 56) as usize);
    ensure!((HEAD..=MOST_HEAD).contains(&whole) && whole.is_multiple_of(512) && at >= HEAD && at.checked_add(len).is_some_and(|e| e <= whole), "its header is damaged");
    h.resize(whole, 0);
    exact(from, &mut h[HEAD..])?;
    ensure!(sum_is_right(&mut h, 32), "its header is damaged: its sum does not match");

    let texts = &h[at..at + len];
    let disks: Vec<(usize, u32, u64)> = (0..256).map(|i| (i, 4096 + i * 32)).map(|(i, at)| (i, be32(&h, at), be64(&h, at + 8))).filter(|d| d.1 != 0 || d.2 != 0).collect();
    let files: Vec<(u32, u32)> = (0..256).map(|i| (be32(&h, 2044 + i * 4), be32(&h, 3068 + i * 4))).filter(|f| f.0 != 0).collect();
    ensure!(!disks.is_empty(), "it has no disks");
    // The description does not say it of the length of a text: the names have to make sense.
    let fits = |little: &bool| disks.iter().map(|d| d.1).chain(files.iter().map(|f| f.0)).all(|at| name(texts, at, *little).is_some());
    let little = [false, true].into_iter().find(fits).context("the names in its header are damaged")?;

    let mut head = Head { config: String::new(), disks: vec![], memory: false };
    let mut seen: Vec<Option<Seen>> = (0..256).map(|_| None).collect();
    let mut all = 0u64;
    for (i, at, size) in disks {
        let name = name(texts, at, little).unwrap_or_default().to_string();
        ensure!(i != 0, "its header is damaged");
        ensure!(size > 0 && size <= MOST_DISK, "the size of {name} is not possible");
        all += size;
        ensure!(all <= MOST_ALL && head.disks.len() < MOST_DISKS, "it has too many disks, or too large");
        ensure!(head.disks.iter().all(|d| d.name != name), "it has {name} twice");
        let disk = if name == "vmstate" {
            head.memory = true;
            None
        } else {
            head.disks.push(Disk { name, size });
            Some(head.disks.len() - 1)
        };
        let left = size.div_ceil(CLUSTER as u64);
        seen[i] = Some(Seen { disk, size, clusters: vec![0; left.div_ceil(64) as usize], left });
    }
    let mut configs = files.iter().filter(|f| name(texts, f.0, little) == Some("qemu-server.conf"));
    let (Some(config), None) = (configs.next(), configs.next()) else { bail!("it does not have the definition of a machine") };
    let config = blob(texts, config.1, little).context("its definition is damaged")?;
    head.config = String::from_utf8(config.strip_suffix(&[0]).unwrap_or(config).to_vec()).context("its definition is not text")?;
    Ok((h[8..24].try_into()?, head, seen))
}

fn inside(from: &mut dyn Read, give: &mut dyn FnMut(Piece) -> Result<()>) -> Result<()> {
    let (id, head, mut seen) = header(from)?;
    give(Piece::Head(&head))?;
    let mut e = [0; EXTENT];
    let mut data = vec![0; CLUSTER];
    // Every piece brings something of a disk, so there cannot be more of them than that.
    let mut most = 1 + seen.iter().flatten().map(|s| s.left).sum::<u64>();
    loop {
        match fill(from, &mut e)? {
            0 => break,
            EXTENT => {}
            _ => bail!("the backup is incomplete"),
        }
        ensure!(e.starts_with(b"VMAE") && e[8..24] == id && sum_is_right(&mut e, 24), "a piece of the backup is damaged");
        ensure!(most > 0, "the backup has more pieces than its disks need");
        most -= 1;
        let slots: Vec<(u16, usize, u32)> = (0..59).map(|i| 40 + i * 8).map(|at| (be16(&e, at), e[at + 3] as usize, be32(&e, at + 4))).collect();
        ensure!(slots.iter().map(|s| s.0.count_ones()).sum::<u32>() == u32::from(be16(&e, 6)), "a piece of the backup is damaged: its blocks do not add up");
        for (mask, disk, cluster) in slots {
            if disk == 0 {
                ensure!(mask == 0, "a piece of the backup is of no disk");
                continue;
            }
            let s = seen[disk].as_mut().context("a piece of the backup is of a disk that it does not have")?;
            let (at, bit) = (u64::from(cluster) * CLUSTER as u64, 1u64 << (cluster % 64));
            ensure!(at < s.size, "a piece of the backup goes beyond the end of its disk");
            let word = &mut s.clusters[cluster as usize / 64];
            ensure!(*word & bit == 0, "the backup has the same piece twice");
            *word |= bit;
            s.left -= 1;
            if mask == 0 {
                continue;
            }
            let len = (s.size - at).min(CLUSTER as u64) as usize;
            ensure!((16 - mask.leading_zeros()) as usize <= len.div_ceil(BLOCK), "a piece of the backup goes beyond the end of its disk");
            for (i, block) in data.as_chunks_mut::<BLOCK>().0.iter_mut().enumerate() {
                if mask >> i & 1 == 1 { exact(from, block)? } else { block.fill(0) }
            }
            if let Some(n) = s.disk {
                give(Piece::Data(n, at, &data[..len]))?;
            }
        }
    }
    ensure!(seen.iter().flatten().all(|s| s.left == 0), "the backup is incomplete: pieces of its disks are missing");
    Ok(())
}
