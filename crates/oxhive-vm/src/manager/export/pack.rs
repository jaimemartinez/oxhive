//! Writes disks as other platforms read them, from beginning to end and without keeping anything: a
//! browser receives them as they are made. So the size of everything has to be known before.

use anyhow::{Context, Result, bail, ensure};
use flate2::{Compression, write::ZlibEncoder};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::io::Write;

const SECTOR: u64 = 512;
/// Of a VMDK, and a cluster of our qcow2 too.
pub const GRAIN: u64 = 64 << 10;
const PIECE: usize = 1 << 20;
/// Grains read and compressed together.
const BATCH: u64 = 64;
/// Empty grains in a row, 64 MiB, after which one is written all the same: whoever passes the file on
/// takes a long silence for a failure. It is a count and not a time, so that two readings give the same.
const QUIET: u64 = 1024;

pub type Read<'a> = Box<dyn FnMut(u64, &mut [u8]) -> Result<()> + Send + 'a>;

/// A disk that does not change while it is read.
pub struct Drive<'a> {
    pub size: u64,
    /// Areas known to be empty, from first to last.
    pub zeros: Vec<(u64, u64)>,
    pub read: Read<'a>,
}

/// The pieces of `GRAIN` bytes that may have something, as ranges of their numbers.
pub fn used(size: u64, zeros: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = vec![];
    let mut at = 0;
    for (from, to) in zeros.iter().copied().chain([(size, size)]) {
        let from = from.min(size);
        if from > at {
            let (a, b) = (at / GRAIN, from.div_ceil(GRAIN));
            match out.last_mut() {
                Some(last) if last.1 >= a => last.1 = b,
                _ => out.push((a, b)),
            }
        }
        at = at.max(to.min(size));
    }
    out
}

pub fn grains(used: &[(u64, u64)]) -> u64 {
    used.iter().map(|(a, b)| b - a).sum()
}

impl Drive<'_> {
    fn used(&self) -> Vec<(u64, u64)> {
        used(self.size, &self.zeros)
    }

    /// Whole grains, with zeros after the end of the disk.
    fn grains(&mut self, first: u64, buf: &mut [u8]) -> Result<()> {
        let at = first * GRAIN;
        let real = (buf.len() as u64).min(self.size - at) as usize;
        buf[real..].fill(0);
        (self.read)(at, &mut buf[..real])
    }
}

/// Counts and adds up what goes through it.
pub struct Summing<'a> {
    out: &'a mut dyn Write,
    pub done: u64,
    sha1: Option<Sha1>,
    sha256: Sha256,
}

impl<'a> Summing<'a> {
    /// The SHA-1 is only for the manifest of an OVA, whose standard knows no other.
    pub fn new(out: &'a mut dyn Write, with_sha1: bool) -> Self {
        Self { out, done: 0, sha1: with_sha1.then(Sha1::new), sha256: Sha256::new() }
    }

    pub fn sums(self) -> (String, String) {
        (self.sha1.map(|s| hex(&s.finalize())).unwrap_or_default(), hex(&self.sha256.finalize()))
    }
}

impl Write for Summing<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.out.write_all(b)?;
        self.done += b.len() as u64;
        self.sha256.update(b);
        if let Some(s) = &mut self.sha1 {
            s.update(b);
        }
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

/// Only how long it is.
#[derive(Default)]
struct Count(u64);

impl Write for Count {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0 += b.len() as u64;
        Ok(b.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn blank(out: &mut dyn Write, mut len: u64) -> std::io::Result<()> {
    static ZEROS: [u8; 64 << 10] = [0; 64 << 10];
    while len > 0 {
        let n = len.min(ZEROS.len() as u64);
        out.write_all(&ZEROS[..n as usize])?;
        len -= n;
    }
    Ok(())
}

// ---- Raw ----

pub fn raw(d: &mut Drive, out: &mut dyn Write) -> Result<()> {
    let mut buf = vec![0; PIECE];
    let mut at = 0;
    for (from, to) in d.zeros.clone().into_iter().chain([(d.size, d.size)]) {
        let (from, to) = (from.min(d.size), to.min(d.size));
        while at < from {
            let n = (from - at).min(PIECE as u64) as usize;
            (d.read)(at, &mut buf[..n])?;
            out.write_all(&buf[..n])?;
            at += n as u64;
        }
        blank(out, to.saturating_sub(at))?;
        at = at.max(to);
    }
    Ok(())
}

// ---- qcow2 ----
//
// First everything that says where things are and then the data, in order. Nothing is compressed, so
// where each cluster goes is known before reading any.

/// Entries of 8 bytes in a cluster: a table of the second level is about 512 MiB.
const ENTRIES: u64 = GRAIN / 8;
/// Counters of 16 bits in a cluster.
const COUNTERS: u64 = GRAIN / 2;

struct Layout {
    used: Vec<(u64, u64)>,
    /// Entries of the first level, and those that are not empty.
    first: u64,
    second: Vec<u64>,
    /// Clusters of the table of counters, of the counters, of the first level and in all.
    table: u64,
    counters: u64,
    l1: u64,
    total: u64,
}

fn layout(size: u64, zeros: &[(u64, u64)]) -> Layout {
    let used = used(size, zeros);
    let mut second: Vec<u64> = vec![];
    for (a, b) in &used {
        let from = second.last().map_or(0, |l| l + 1).max(a / ENTRIES);
        second.extend(from..=(b - 1) / ENTRIES);
    }
    let first = size.div_ceil(GRAIN * ENTRIES).max(1);
    let l1 = first.div_ceil(ENTRIES);
    let rest = 1 + l1 + second.len() as u64 + grains(&used);
    // The counters count themselves too.
    let (mut table, mut counters) = (1, 1);
    loop {
        let total = rest + table + counters;
        let now = (total.div_ceil(COUNTERS), total.div_ceil(COUNTERS).div_ceil(ENTRIES));
        if now == (counters, table) {
            return Layout { used, first, second, table, counters, l1, total };
        }
        (counters, table) = (now.0.max(counters), now.1.max(table));
        if rest + table + counters <= counters * COUNTERS && counters <= table * ENTRIES {
            return Layout { used, first, second, table, counters, l1, total: rest + table + counters };
        }
    }
}

pub fn qcow2_size(size: u64, zeros: &[(u64, u64)]) -> u64 {
    layout(size, zeros).total * GRAIN
}

pub fn qcow2(d: &mut Drive, out: &mut dyn Write) -> Result<()> {
    /// This cluster is only used once, so it can be written in place.
    const ALONE: u64 = 1 << 63;
    let l = layout(d.size, &d.zeros);
    let (counters, l1) = (1 + l.table, 1 + l.table + l.counters);
    let second = l1 + l.l1;
    let data = second + l.second.len() as u64;

    let mut h = vec![0; GRAIN as usize];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, b"QFI\xfb");
    for (at, v) in [(4, 3u32), (20, GRAIN.trailing_zeros()), (36, l.first as u32), (56, l.table as u32), (96, 4), (100, 104)] {
        put(at, &v.to_be_bytes());
    }
    for (at, v) in [(24, d.size), (40, l1 * GRAIN), (48, GRAIN)] {
        put(at, &v.to_be_bytes());
    }
    out.write_all(&h)?;

    let mut entries = |list: &mut dyn Iterator<Item = u64>, clusters: u64| -> std::io::Result<()> {
        for _ in 0..clusters {
            let mut c = Vec::with_capacity(GRAIN as usize);
            let next = &mut *list;
            next.take(ENTRIES as usize).for_each(|v| c.extend(v.to_be_bytes()));
            c.resize(GRAIN as usize, 0);
            out.write_all(&c)?;
        }
        Ok(())
    };
    entries(&mut (0..l.counters).map(|i| (counters + i) * GRAIN), l.table)?;
    // Four counters in each entry.
    let ones = |i: u64| (0..4).fold(0u64, |v, k| v << 16 | u64::from(i * 4 + k < l.total));
    entries(&mut (0..l.counters * ENTRIES).map(ones), l.counters)?;
    let mut next = l.second.iter().enumerate().peekable();
    entries(&mut (0..l.first).map(|i| next.next_if(|(_, x)| **x == i).map_or(0, |(n, _)| ((second + n as u64) * GRAIN) | ALONE)), l.l1)?;
    let (mut runs, mut before) = (l.used.iter().copied().peekable(), data);
    let mut place = |c: u64| {
        while let Some((a, b)) = runs.peek().copied() {
            if c < b {
                return if c < a { 0 } else { ((before + c - a) * GRAIN) | ALONE };
            }
            before += b - a;
            runs.next();
        }
        0
    };
    entries(&mut l.second.iter().flat_map(|t| t * ENTRIES..(t + 1) * ENTRIES).map(&mut place), l.second.len() as u64)?;

    let mut buf = vec![0; PIECE];
    let most = PIECE as u64 / GRAIN;
    for (a, b) in l.used {
        let mut at = a;
        while at < b {
            let n = (b - at).min(most);
            let buf = &mut buf[..(n * GRAIN) as usize];
            d.grains(at, buf)?;
            out.write_all(buf)?;
            at += n;
        }
    }
    Ok(())
}

// ---- VMDK ----
//
// `streamOptimized`, the only kind that an OVA carries. Each grain goes compressed after its place in
// the disk, and the tables that find them come behind them.

/// Entries of a table of grains, which is about 32 MiB.
const TABLE: u64 = 512;
const HEAD: u64 = 128;
const DESCRIPTION: u64 = 20;

#[derive(Clone, Copy, PartialEq)]
pub enum Squeeze {
    /// Its size is not known until it has been done.
    Small,
    /// As it is, inside what looks like a compressed grain. Its size only depends on what is used.
    Stored,
}

fn sectors(len: u64) -> u64 {
    len.div_ceil(SECTOR)
}

/// A grain that is not compressed: two pieces, because one cannot have more than 65,535 bytes.
fn stored(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    out.extend([0x78, 0x01]);
    let mut pieces = data.chunks(0xffff).peekable();
    while let Some(p) = pieces.next() {
        out.push(pieces.peek().is_none() as u8);
        out.extend((p.len() as u16).to_le_bytes());
        out.extend((!(p.len() as u16)).to_le_bytes());
        out.extend(p);
    }
    let (mut a, mut b) = (1u32, 0u32);
    for piece in data.chunks(5552) {
        for x in piece {
            a += *x as u32;
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    out.extend((b << 16 | a).to_be_bytes());
    out
}

/// None if there is nothing in it.
fn small(data: &[u8]) -> Result<Option<Vec<u8>>> {
    if data.iter().all(|b| *b == 0) {
        return Ok(None);
    }
    pressed(data).map(Some)
}

fn pressed(data: &[u8]) -> Result<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::with_capacity(data.len() / 2), Compression::fast());
    z.write_all(data)?;
    Ok(z.finish()?)
}

fn workers() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get() / 2).clamp(1, 4)
}

/// In several threads: compressing is what takes longest.
fn squeezed(data: &[u8], how: Squeeze) -> Result<Vec<Option<Vec<u8>>>> {
    let one = |g: &[u8]| if how == Squeeze::Stored { Ok(Some(stored(g))) } else { small(g) };
    let all: Vec<&[u8]> = data.chunks(GRAIN as usize).collect();
    let each = all.len().div_ceil(workers());
    if all.len() < 4 || how == Squeeze::Stored {
        return all.into_iter().map(one).collect();
    }
    std::thread::scope(|s| {
        let parts: Vec<_> = all.chunks(each).map(|p| s.spawn(move || p.iter().map(|g| one(g)).collect::<Result<Vec<_>>>())).collect();
        let mut out = vec![];
        for p in parts {
            out.extend(p.join().map_err(|_| anyhow::anyhow!("the compression failed"))??);
        }
        Ok(out)
    })
}

fn vmdk_header(size: u64, directory: u64) -> [u8; 512] {
    let mut h = [0; 512];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, b"KDMV");
    // Compressed grains, with marks before them.
    for (at, v) in [(4, 3u32), (8, 1 | 1 << 16 | 1 << 17), (44, TABLE as u32)] {
        put(at, &v.to_le_bytes());
    }
    for (at, v) in [(12, size.div_ceil(GRAIN) * GRAIN / SECTOR), (20, GRAIN / SECTOR), (28, 1), (36, DESCRIPTION), (56, directory), (64, HEAD)] {
        put(at, &v.to_le_bytes());
    }
    put(73, b"\n \r\n\x01\0");
    h
}

fn mark(sectors: u64, kind: u32) -> [u8; 512] {
    let mut m = [0; 512];
    m[..8].copy_from_slice(&sectors.to_le_bytes());
    m[12..16].copy_from_slice(&kind.to_le_bytes());
    m
}

fn padded(out: &mut dyn Write, b: &[u8]) -> std::io::Result<u64> {
    out.write_all(b)?;
    let all = sectors(b.len() as u64);
    blank(out, all * SECTOR - b.len() as u64)?;
    Ok(all)
}

fn little(list: &[u32]) -> Vec<u8> {
    list.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// `step` hears how much of the disk has been read.
pub fn vmdk(d: &mut Drive, name: &str, how: Squeeze, out: &mut dyn Write, step: &mut dyn FnMut(u64) -> Result<()>) -> Result<()> {
    const FULL: &str = "the disk has too much in it for a VMDK of this kind, which is at most 2 TiB: export its disks as qcow2 instead";
    let all = d.size.div_ceil(GRAIN);
    out.write_all(&vmdk_header(d.size, u64::MAX))?;
    let of = all * GRAIN / SECTOR;
    // A number that goes with the contents and not with the moment: two readings give the same file.
    let id = u32::from_be_bytes(Sha256::digest(name)[..4].try_into()?) & 0x7fff_ffff | 1;
    let cylinders = (of / (255 * 63)).min(65535);
    let text = format!(
        "# Disk DescriptorFile\nversion=1\nCID={id:08x}\nparentCID=ffffffff\ncreateType=\"streamOptimized\"\n\n# Extent description\nRW {of} SPARSE \"{name}\"\n\n\
         # The Disk Data Base\n#DDB\n\nddb.adapterType = \"lsilogic\"\nddb.encoding = \"UTF-8\"\nddb.geometry.cylinders = \"{cylinders}\"\nddb.geometry.heads = \"255\"\nddb.geometry.sectors = \"63\"\nddb.virtualHWVersion = \"13\"\n"
    );
    ensure!(text.len() as u64 <= DESCRIPTION * SECTOR, "the name is too long");
    out.write_all(text.as_bytes())?;
    blank(out, (HEAD - 1) * SECTOR - text.len() as u64)?;

    let mut at = HEAD;
    let place = |at: u64| u32::try_from(at).ok().context(FULL);
    let mut directory = vec![0u32; all.div_ceil(TABLE) as usize];
    let (mut table, mut current) = (vec![0u32; TABLE as usize], 0u64);
    let close = |table: &mut Vec<u32>, current: u64, at: &mut u64, directory: &mut Vec<u32>, out: &mut dyn Write| -> Result<()> {
        if table.iter().any(|v| *v != 0) {
            out.write_all(&mark(sectors(TABLE * 4), 1))?;
            directory[current as usize] = place(*at + 1)?;
            *at += 1 + padded(out, &little(table))?;
            table.fill(0);
        }
        Ok(())
    };
    let (mut buf, mut read, mut quiet) = (vec![0; (BATCH * GRAIN) as usize], 0, 0);
    for (a, b) in d.used() {
        let mut first = a;
        while first < b {
            let n = (b - first).min(BATCH);
            let buf = &mut buf[..(n * GRAIN) as usize];
            d.grains(first, buf)?;
            for (i, g) in squeezed(buf, how)?.into_iter().enumerate() {
                quiet = if g.is_some() { 0 } else { quiet + 1 };
                let g = match g {
                    Some(g) => g,
                    None if quiet < QUIET => continue,
                    None => { quiet = 0; pressed(&[0; GRAIN as usize])? }
                };
                let grain = first + i as u64;
                if grain / TABLE != current {
                    close(&mut table, current, &mut at, &mut directory, out)?;
                    current = grain / TABLE;
                }
                table[(grain % TABLE) as usize] = place(at)?;
                let mut whole = Vec::with_capacity(g.len() + 12);
                whole.extend((grain * GRAIN / SECTOR).to_le_bytes());
                whole.extend((g.len() as u32).to_le_bytes());
                whole.extend(g);
                at += padded(out, &whole)?;
            }
            first += n;
            read += n * GRAIN;
            step(read)?;
        }
    }
    close(&mut table, current, &mut at, &mut directory, out)?;
    out.write_all(&mark(sectors(directory.len() as u64 * 4), 2))?;
    let found = place(at + 1)?;
    padded(out, &little(&directory))?;
    out.write_all(&mark(1, 3))?;
    out.write_all(&vmdk_header(d.size, found as u64))?;
    Ok(out.write_all(&mark(0, 0))?)
}

/// For the small one, the disk has to be read once.
pub fn vmdk_size(d: &mut Drive, name: &str, how: Squeeze, step: &mut dyn FnMut(u64) -> Result<()>) -> Result<u64> {
    if how == Squeeze::Small {
        let mut n = Count::default();
        vmdk(d, name, how, &mut n, step)?;
        return Ok(n.0);
    }
    let used = d.used();
    let (mut tables, mut last) = (0, None);
    for (a, b) in &used {
        let (a, b) = (a / TABLE, (b - 1) / TABLE);
        tables += b - a + u64::from(last != Some(a));
        last = Some(b);
    }
    let grain = sectors(12 + 2 + 2 * 5 + GRAIN + 4);
    let directory = sectors(d.size.div_ceil(GRAIN).div_ceil(TABLE) * 4);
    Ok((HEAD + grains(&used) * grain + tables * (1 + sectors(TABLE * 4)) + 1 + directory + 3) * SECTOR)
}

// ---- Archives ----

/// The header of a file in a tar archive, with owner and dates that say nothing of this node.
pub fn tar_header(name: &str, size: u64, now: u64) -> Result<[u8; 512]> {
    if name.len() > 99 || !name.is_ascii() {
        bail!("the name {name} is too long");
    }
    let mut h = [0; 512];
    let mut put = |at: usize, b: &[u8]| h[at..at + b.len()].copy_from_slice(b);
    put(0, name.as_bytes());
    put(100, b"0000644\0");
    put(108, b"0000000\0");
    put(116, b"0000000\0");
    if size < 1 << 33 {
        put(124, format!("{size:011o}\0").as_bytes());
    } else {
        // The standard has no room for it. This is how everybody writes it, and reads it.
        put(124, &[0x80]);
        put(128, &size.to_be_bytes());
    }
    put(136, format!("{:011o}\0", now.min((1 << 33) - 1)).as_bytes());
    put(148, b"        ");
    put(156, b"0");
    put(257, b"ustar\x0000");
    let sum: u32 = h.iter().map(|b| *b as u32).sum();
    h[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
    Ok(h)
}

pub fn tar_padding(size: u64) -> u64 {
    size.next_multiple_of(512) - size
}

pub fn tar_end(out: &mut dyn Write) -> std::io::Result<()> {
    blank(out, 1024)
}

pub fn tar_pad(out: &mut dyn Write, size: u64) -> std::io::Result<()> {
    blank(out, tar_padding(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: u64 = 1 << 20;

    /// A disk whose pieces of 64 KiB say their number, with holes in it. It is never whole in memory.
    fn sample(size: u64) -> Drive<'static> {
        let zeros = vec![(MIB, 3 * MIB + 5), (4 * MIB + 512, 40 * MIB), (41 * MIB, size - 3 * GRAIN)];
        let full = [(0, MIB), (3 * MIB + 5, 4 * MIB + 512), (40 * MIB, 41 * MIB), (size - 3 * GRAIN, size)];
        let read = move |at: u64, buf: &mut [u8]| {
            buf.fill(0);
            for (a, b) in full {
                for i in a.max(at)..b.min(at + buf.len() as u64) {
                    let x = (i + 7).wrapping_mul(0x9e37_79b9_7f4a_7c15);
                    // Part of it does not get smaller, and part has nothing although nobody said so.
                    buf[(i - at) as usize] = if i < MIB / 2 { (x ^ x >> 29).wrapping_mul(0xbf58_476d_1ce4_e5b9).to_be_bytes()[0] } else if i / GRAIN == 10 { 0 } else { (i / GRAIN) as u8 };
                }
            }
            Ok(())
        };
        Drive { size, zeros, read: Box::new(read) }
    }

    fn empty(size: u64, zeros: &[(u64, u64)]) -> Drive<'static> {
        Drive { size, zeros: zeros.to_vec(), read: Box::new(|_, b| { b.fill(0); Ok(()) }) }
    }

    /// A file that does not take the room of its zeros.
    struct Holes(std::fs::File, u64);

    impl Write for Holes {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            use std::io::Seek;
            if b.iter().any(|x| *x != 0) {
                self.0.seek(std::io::SeekFrom::Start(self.1))?;
                self.0.write_all(b)?;
            }
            self.1 += b.len() as u64;
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.0.set_len(self.1)
        }
    }

    #[test]
    fn knows_what_is_used() {
        assert_eq!(used(10 * GRAIN, &[]), [(0, 10)]);
        assert_eq!(used(10 * GRAIN, &[(0, 10 * GRAIN)]), []);
        assert_eq!(used(10 * GRAIN, &[(1, GRAIN * 2 - 1), (GRAIN * 2, GRAIN * 10)]), [(0, 2)], "a piece with a little is a whole one");
        assert_eq!(used(10 * GRAIN, &[(0, GRAIN), (GRAIN + 5, 9 * GRAIN)]), [(1, 2), (9, 10)]);
        assert_eq!(used(GRAIN + 1, &[(0, GRAIN)]), [(1, 2)]);
    }

    /// What QEMU reads of each one is what the disk had, and each size was known before.
    #[test]
    fn qemu_reads_the_same_in_every_format() {
        let dir = std::env::temp_dir().join(format!("oxhive-pack-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let tool = |args: &[&str]| {
            let out = std::process::Command::new(crate::qemu::Tools::find(None).unwrap().img).current_dir(&dir).args(args).output().unwrap();
            assert!(out.status.success(), "{args:?}: {} {}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        };
        for size in [96 * MIB, 600 * MIB] {
            let zeros = sample(size).zeros;
            // All of it read as it is, and as `raw` gives it.
            for (name, zeros) in [("a.raw", vec![]), ("b.raw", zeros.clone())] {
                let (mut out, mut asked) = (Holes(std::fs::File::create(dir.join(name)).unwrap(), 0), 0);
                let (mut from, full) = (sample(size), size - zeros.iter().map(|(a, b)| b - a).sum::<u64>());
                raw(&mut Drive { size, zeros, read: Box::new(|at, b| { asked += b.len() as u64; (from.read)(at, b) }) }, &mut out).unwrap();
                out.flush().unwrap();
                assert_eq!(out.1, size);
                assert_eq!(asked, full, "{name}: what is known to be empty is not read");
            }
            // Only what they have: where each one has holes also depends on the size of the pieces that were written.
            tool(&["compare", "-f", "raw", "-F", "raw", "a.raw", "b.raw"]);
            #[cfg(unix)]
            {
                let room = std::os::unix::fs::MetadataExt::blocks(&std::fs::metadata(dir.join("b.raw")).unwrap()) * 512;
                assert!(room < 8 * MIB, "{room} bytes for some 3 MiB");
            }
            let mut out = vec![];
            qcow2(&mut sample(size), &mut out).unwrap();
            assert_eq!(out.len() as u64, qcow2_size(size, &zeros));
            assert!((out.len() as u64) < 4 * MIB);
            std::fs::write(dir.join("a.qcow2"), &out).unwrap();
            tool(&["check", "-f", "qcow2", "a.qcow2"]);
            tool(&["compare", "-f", "raw", "-F", "qcow2", "a.raw", "a.qcow2"]);
            for how in [Squeeze::Small, Squeeze::Stored] {
                let (mut out, mut seen) = (vec![], 0);
                vmdk(&mut sample(size), "a.vmdk", how, &mut out, &mut |n| { seen = n; Ok(()) }).unwrap();
                assert_eq!(out.len() as u64, vmdk_size(&mut sample(size), "a.vmdk", how, &mut |_| Ok(())).unwrap());
                assert_eq!(seen, grains(&used(size, &zeros)) * GRAIN);
                std::fs::write(dir.join("a.vmdk"), &out).unwrap();
                tool(&["check", "-f", "vmdk", "a.vmdk"]);
                tool(&["compare", "-f", "raw", "-F", "vmdk", "a.raw", "a.vmdk"]);
            }
        }
        // One with nothing, and one with everything.
        for zeros in [vec![(0, 2 * MIB)], vec![]] {
            let none = || empty(2 * MIB, &zeros);
            let mut out = vec![];
            qcow2(&mut none(), &mut out).unwrap();
            std::fs::write(dir.join("a.qcow2"), &out).unwrap();
            tool(&["check", "-f", "qcow2", "a.qcow2"]);
            let mut out = vec![];
            vmdk(&mut none(), "a.vmdk", Squeeze::Stored, &mut out, &mut |_| Ok(())).unwrap();
            assert_eq!(out.len() as u64, vmdk_size(&mut none(), "a.vmdk", Squeeze::Stored, &mut |_| Ok(())).unwrap());
            std::fs::write(dir.join("a.vmdk"), &out).unwrap();
            tool(&["check", "-f", "vmdk", "a.vmdk"]);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Room that is in use but has nothing: something goes out now and then, and both readings agree.
    #[test]
    fn a_long_empty_stretch_is_not_a_silence() {
        struct Gaps(std::sync::Arc<std::sync::atomic::AtomicU64>, u64, Vec<u8>);
        impl Write for Gaps {
            fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
                self.1 = self.1.max(self.0.swap(0, std::sync::atomic::Ordering::SeqCst));
                self.2.extend_from_slice(b);
                Ok(b.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (size, read) = (1000 * MIB, std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)));
        let empty = || {
            let read = read.clone();
            Drive { size, zeros: vec![], read: Box::new(move |_, b| { b.fill(0); read.fetch_add(b.len() as u64, std::sync::atomic::Ordering::SeqCst); Ok(()) }) }
        };
        let mut out = Gaps(read.clone(), 0, vec![]);
        vmdk(&mut empty(), "a.vmdk", Squeeze::Small, &mut out, &mut |_| Ok(())).unwrap();
        assert!(out.1 <= (QUIET + BATCH) * GRAIN, "{} bytes read without a word", out.1);
        assert!((out.2.len() as u64) < MIB);
        assert_eq!(out.2.len() as u64, vmdk_size(&mut empty(), "a.vmdk", Squeeze::Small, &mut |_| Ok(())).unwrap());
        let dir = std::env::temp_dir().join(format!("oxhive-quiet-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.vmdk"), &out.2).unwrap();
        std::fs::File::create(dir.join("a.raw")).unwrap().set_len(size).unwrap();
        for args in [&["check", "-f", "vmdk", "a.vmdk"][..], &["compare", "-f", "raw", "-F", "vmdk", "a.raw", "a.vmdk"]] {
            let done = std::process::Command::new(crate::qemu::Tools::find(None).unwrap().img).current_dir(&dir).args(args).output().unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The largest ones are not written, only planned.
    #[test]
    fn the_plan_of_a_large_disk_holds() {
        const TIB: u64 = 1 << 40;
        for (size, zeros) in [(16 * TIB, vec![]), (16 * TIB, vec![(0, 16 * TIB)]), (2 * TIB, vec![(GRAIN, 2 * TIB - 1)]), (GRAIN * (COUNTERS - 8), vec![])] {
            let l = layout(size, &zeros);
            assert!(l.total <= l.counters * COUNTERS && l.counters <= l.table * ENTRIES, "{size}");
            assert_eq!(l.total, 1 + l.table + l.counters + l.l1 + l.second.len() as u64 + grains(&l.used));
        }
        let none = || Drive { size: 3 * TIB, zeros: vec![], read: Box::new(|_, _| Ok(())) };
        assert!(vmdk_size(&mut none(), "a", Squeeze::Stored, &mut |_| Ok(())).unwrap() > 2 * TIB, "whoever asks has to refuse it");
    }

    #[test]
    fn stops_when_told_and_says_what_failed() {
        let e = vmdk(&mut sample(96 * MIB), "a", Squeeze::Small, &mut Count::default(), &mut |_| bail!("enough")).unwrap_err();
        assert_eq!(e.to_string(), "enough");
        let mut broken = Drive { size: MIB, zeros: vec![], read: Box::new(|_, _| bail!("the drive failed")) };
        assert!(qcow2(&mut broken, &mut Count::default()).is_err() && raw(&mut broken, &mut Count::default()).is_err());
    }

    #[test]
    fn tar_headers_hold_any_size() {
        for size in [0, 5, (1 << 33) - 1, 1 << 33, 3 << 40] {
            let h = tar_header("a.vmdk", size, 1).unwrap();
            assert_eq!(super::super::super::import::number(&h[124..136]), Some(size));
        }
        assert!(tar_header(&"x".repeat(100), 1, 1).is_err());
    }
}
