//! Whether an image was cut short.
//!
//! QEMU reads zeros past the end of a file: `qemu-img check` finds nothing, the machine is made, and
//! part of its disk is empty. Almost every format says where each piece is, so its end is known.
//! Only the tables are read, never the data. Nothing in them is believed: each table is read once, so a hostile
//! image takes no longer than its own size, there is a limit for the large ones, and it can be cancelled.

use super::Part;
use anyhow::{Context, ensure};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::time::{Duration, Instant};

const SECTOR: u64 = 512;
const MIB: u64 = 1 << 20;
const MAX_TABLE: u64 = 256 << 20;
/// Of all the tables of a disk together. One of almost 64 TiB, with pieces of 64 KiB, has as much.
const MAX_WORK: u64 = 8 << 30;
const PATIENCE: Duration = Duration::from_secs(600);

/// How the file of an image ends.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum End {
    /// It has everything that its tables name.
    Whole,
    /// It is only the contents, and nothing says how long they have to be.
    Unknown,
    /// Its tables are too large to look at all of them, and nothing is missing in those that were.
    Beyond,
    Short(Short),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Short {
    /// At least these bytes, of a file of at least `of`. None if not even that is known.
    missing: Option<(u64, u64)>,
    /// Only the end of the last piece: some programs leave it short.
    tail: bool,
}

fn size(n: u64) -> String {
    match n {
        1 => "1 byte".into(),
        0..1024 => format!("{n} bytes"),
        1024..MIB => format!("{:.0} KiB", n as f64 / 1024.0),
        MIB..0x4000_0000 => format!("{:.1} MiB", n as f64 / MIB as f64),
        _ => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
    }
}

impl std::fmt::Display for Short {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        const AGAIN: &str = "Bring it again from the original, and compare the size of both";
        match self.missing {
            Some((n, _)) if self.tail => write!(f, "the last piece of the image has {} less than it should. The copy or the upload was probably cut just before its end. {AGAIN}: if they are equal, whatever made it left that piece short, and nothing is missing", size(n)),
            Some((n, of)) => write!(f, "the image is cut short: at least {} of {} are missing. The copy or the upload was probably cut. {AGAIN}", size(n), size(of)),
            None => write!(f, "the image is cut short: it does not have its end, so how much is missing is not known. The copy or the upload was probably cut. {AGAIN}"),
        }
    }
}

const BEYOND: &str = "its tables are so large that only a part of them was looked at, so a cut cannot be ruled out";

impl End {
    /// For the page.
    pub fn view(&self) -> Value {
        match self {
            End::Whole => json!({ "state": "whole" }),
            End::Unknown => json!({ "state": "unknown" }),
            End::Beyond => json!({ "state": "beyond", "problem": BEYOND }),
            End::Short(s) => json!({ "state": "short", "missing": s.missing.map(|m| m.0), "tail": s.tail, "problem": s.to_string() }),
        }
    }
}

struct Image<'a> {
    file: File,
    at: u64,
    len: u64,
    until: Instant,
    /// How much may still be read.
    left: u64,
    /// Whether nobody waits for it any more.
    stop: &'a dyn Fn() -> bool,
    /// Where what ends last begins, and where it ends.
    last: (u64, u64),
    /// Whether it is a table. The one that writes it never leaves it short.
    table: bool,
}

impl Image<'_> {
    /// The file has to reach up to there.
    fn needs(&mut self, at: u64, len: u64) {
        let end = at.saturating_add(len);
        if end > self.last.1 {
            (self.last, self.table) = ((at, end), false);
        }
    }

    /// The same, of something that is always written whole.
    fn wants(&mut self, at: u64, len: u64) {
        let before = self.last.1;
        self.needs(at, len);
        self.table |= self.last.1 > before;
    }

    /// A table, or nothing if it is not whole. It is needed then, so the image is short.
    fn table(&mut self, at: u64, len: u64) -> anyhow::Result<Option<Vec<u8>>> {
        ensure!(!(self.stop)(), "it was cancelled");
        ensure!(Instant::now() < self.until, BEYOND);
        ensure!(len <= MAX_TABLE, "the image is damaged: one of its tables is too large");
        self.wants(at, len);
        if at.checked_add(len).is_none_or(|e| e > self.len) {
            return Ok(None);
        }
        self.left = self.left.checked_sub(len).context(BEYOND)?;
        self.file.seek(SeekFrom::Start(self.at + at))?;
        let mut b = vec![0; len as usize];
        self.file.read_exact(&mut b)?;
        Ok(Some(b))
    }

    fn end(&self) -> End {
        let (at, end) = self.last;
        match end.checked_sub(self.len) {
            None | Some(0) => End::Whole,
            Some(n) => End::Short(Short { missing: Some((n, end)), tail: at < self.len && !self.table }),
        }
    }
}

const fn no_end() -> End {
    End::Short(Short { missing: None, tail: false })
}

fn be32(b: &[u8], at: usize) -> u64 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap()).into()
}
fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}
fn le32(b: &[u8], at: usize) -> u64 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap()).into()
}
fn le64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

/// What of a piece is inside of the disk. The last one may stop where the disk does.
fn inside(piece: u64, size: u64, disk: u64) -> u64 {
    disk.saturating_sub(piece.saturating_mul(size)).min(size).next_multiple_of(SECTOR)
}

/// A file with a known beginning that ends before it says anything.
pub(super) fn stub(head: &[u8], len: u64) -> Option<Short> {
    let least = if head.starts_with(b"QFI\xfb") { 72 } else if head.starts_with(b"KDMV") { SECTOR } else if head.starts_with(b"vhdxfile") { MIB } else { return None };
    let n = least.checked_sub(len).filter(|n| *n > 0)?;
    Some(Short { missing: Some((n, least)), tail: false })
}

/// The image of a disc that is shorter than its own header says: how much is missing, and what to tell. A cut one
/// starts, and then the installation fails in the middle with strange errors. UDF alone is not looked at.
pub fn disc(path: &std::path::Path) -> std::io::Result<Option<(u64, String)>> {
    // Some programs leave out the filling at the end, which has nothing.
    const FILLING: u64 = 150 * 2048;
    let part = Part::whole(path)?;
    let h = part.read(16 * 2048, 2048)?;
    let Some(sectors) = (h.len() == 2048 && h.starts_with(b"\x01CD001") && le32(&h, 80) == be32(&h, 84)).then(|| le32(&h, 80)) else { return Ok(None) };
    let of = sectors * u64::from(u16::from_le_bytes([h[128], h[129]]));
    Ok(of.checked_sub(part.len).filter(|n| *n > 0).map(|n| (n, Short { missing: Some((n, of)), tail: n <= FILLING }.to_string())))
}

/// An OVA says how long its files were when it was made.
pub(super) fn told(len: u64, was: u64) -> End {
    End::Short(Short { missing: Some((was.saturating_sub(len), was)), tail: false })
}

/// `driver` is the one that its beginning says. It ends soon after `stop` says so.
pub(super) fn look(part: &Part, driver: &str, stop: &dyn Fn() -> bool) -> anyhow::Result<End> {
    let limit = MAX_WORK;
    #[cfg(test)]
    let limit = LIMITS.lock().unwrap().get(&part.path).copied().unwrap_or(limit);
    look_up_to(part, driver, stop, limit).0
}

/// Of some files, less than for the others.
#[cfg(test)]
pub(super) static LIMITS: std::sync::Mutex<std::collections::BTreeMap<std::path::PathBuf, u64>> = std::sync::Mutex::new(std::collections::BTreeMap::new());

#[cfg(test)]
pub(super) fn work(path: &std::path::Path, driver: &str) -> u64 {
    look_up_to(&Part::whole(path).unwrap(), driver, &|| false, MAX_WORK).1
}

/// And how many bytes of tables it read.
fn look_up_to(part: &Part, driver: &str, stop: &dyn Fn() -> bool, limit: u64) -> (anyhow::Result<End>, u64) {
    let file = match File::open(&part.path) {
        Ok(f) => f,
        Err(e) => return (Err(e.into()), 0),
    };
    let mut i = Image { file, at: part.at, len: part.len, until: Instant::now() + PATIENCE, left: limit, stop, last: (0, 0), table: true };
    let end = match driver {
        "qcow2" => qcow2(&mut i),
        "vmdk" => vmdk(&mut i),
        "vdi" => vdi(&mut i),
        "vpc" => vhd(&mut i),
        "vhdx" => vhdx(&mut i),
        "raw" => raw(&mut i),
        _ => Err(anyhow::anyhow!("the format is not known")),
    };
    let end = match end {
        // What is known to be missing is missing, whatever the rest says.
        Err(e) if e.to_string() == BEYOND => Ok(if let End::Short(s) = i.end() { End::Short(s) } else { End::Beyond }),
        end => end,
    };
    (end, limit - i.left)
}

fn qcow2(i: &mut Image) -> anyhow::Result<End> {
    const OFFSET: u64 = 0x00ff_ffff_ffff_fe00;
    const COMPRESSED: u64 = 1 << 62;
    let Some(h) = i.table(0, 72)? else { return Ok(i.end()) };
    let v3 = be32(&h, 4) > 2;
    let Some(h) = i.table(0, if v3 { 104 } else { 72 })? else { return Ok(i.end()) };
    let bits = be32(&h, 20);
    ensure!((9..=21).contains(&bits), "the image is damaged: its clusters have an impossible size");
    let (cluster, disk) = (1u64 << bits, be64(&h, 24));
    // Extended entries say which parts of the cluster are there.
    let wide = v3 && be64(&h, 72) & 16 != 0;
    let entry = if wide { 16 } else { 8 };
    let aligned = |o: u64| o.is_multiple_of(cluster).then_some(()).context("the image is damaged: one of its tables is out of place");

    let counts = i.table(be64(&h, 48), be32(&h, 56) * cluster)?;
    for o in counts.iter().flat_map(|c| c.as_chunks::<8>().0).map(|c| u64::from_be_bytes(*c) & !511).filter(|o| *o != 0) {
        i.wants(o, cluster);
    }
    let Some(first) = i.table(be64(&h, 40), be32(&h, 36) * 8)? else { return Ok(i.end()) };
    let many = cluster / entry;
    let mut seen = HashSet::new();
    for (n, second) in first.as_chunks::<8>().0.iter().map(|c| u64::from_be_bytes(*c) & OFFSET).enumerate().filter(|(_, o)| *o != 0) {
        aligned(second)?;
        // What is outside of the disk is never read.
        if (n as u64 * many).saturating_mul(cluster) >= disk || !seen.insert(second) {
            continue;
        }
        let Some(b) = i.table(second, cluster)? else { continue };
        for (k, e) in b.chunks_exact(entry as usize).enumerate() {
            let (o, piece) = (be64(e, 0), n as u64 * many + k as u64);
            if o & COMPRESSED != 0 {
                // Its size is in sectors, above the offset, and the first one is not counted.
                let shift = 62 - (bits - 8);
                let from = o & ((1 << shift) - 1);
                let end = (from & !511) + (((o & (COMPRESSED - 1)) >> shift) + 1) * SECTOR;
                i.needs(from, end - from);
            } else if o & OFFSET != 0 {
                let there = match wide.then(|| be32(e, 12)) {
                    // Zeros, with a place that is not used yet.
                    None if v3 && o & 1 != 0 => 0,
                    None => cluster,
                    Some(parts) => (32 - (parts as u32).leading_zeros() as u64) * (cluster / 32),
                };
                let len = there.min(inside(piece, cluster, disk));
                if len > 0 {
                    aligned(o & OFFSET)?;
                    i.needs(o & OFFSET, len);
                }
            }
        }
    }
    Ok(i.end())
}

fn vmdk(i: &mut Image) -> anyhow::Result<End> {
    const AT_END: u64 = u64::MAX;
    let Some(mut h) = i.table(0, SECTOR)? else { return Ok(i.end()) };
    if le64(&h, 56) == AT_END {
        // Made in one go: a copy of the header, with the place of the tables, goes before the mark of its end.
        let foot = match i.len.checked_sub(3 * SECTOR) {
            Some(at) if i.len.is_multiple_of(SECTOR) => i.table(at, 3 * SECTOR)?.unwrap_or_default(),
            _ => return Ok(no_end()),
        };
        let mark = foot.len() == 1536 && le32(&foot, 8) == 0 && le32(&foot, 12) == 3 && foot[512..].starts_with(b"KDMV") && foot[1024..].iter().all(|b| *b == 0);
        if !mark || le64(&foot, 512 + 56) == AT_END {
            return Ok(no_end());
        }
        h = foot[512..1024].to_vec();
    }
    let (flags, disk, grain, many) = (le32(&h, 8), le64(&h, 12).saturating_mul(SECTOR), le64(&h, 20), le32(&h, 44));
    ensure!((1..=65536).contains(&grain) && (1..=512).contains(&many), "the image is damaged: its pieces have an impossible size");
    let (grain, packed, marked, zeros) = (grain * SECTOR, flags & (1 << 16) != 0, flags & (1 << 17) != 0, flags & 4 != 0);
    let count = disk.div_ceil(grain * many);
    let place = |sector: u64| sector.saturating_mul(SECTOR);
    let Some(first) = i.table(place(le64(&h, 56)), count.saturating_mul(4))? else { return Ok(i.end()) };
    let (mut seen, mut last) = (HashSet::new(), 0);
    for (n, second) in first.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).enumerate().filter(|(_, o)| *o != 0) {
        if !seen.insert(second) {
            continue;
        }
        let Some(b) = i.table(place(second.into()), many * 4)? else { continue };
        for (k, o) in b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).enumerate() {
            if o == 0 || zeros && o == 1 {
                continue;
            }
            if packed {
                last = last.max(place(o.into()));
            } else {
                i.needs(place(o.into()), inside(n as u64 * many + k as u64, grain, disk));
            }
        }
    }
    // Only a compressed piece itself says how long it is, and the one that begins last ends last.
    if last > 0 && let Some(b) = i.table(last, if marked { 12 } else { 1 })?.filter(|_| marked) {
        let len = le32(&b, 8);
        ensure!(len <= grain * 2, "the image is damaged: one of its pieces has an impossible size");
        i.needs(last, 12 + len);
    }
    Ok(i.end())
}

fn vdi(i: &mut Image) -> anyhow::Result<End> {
    let Some(h) = i.table(0, SECTOR)? else { return Ok(i.end()) };
    let (map, data, disk, block, count) = (le32(&h, 340), le32(&h, 344), le64(&h, 368), le32(&h, 376), le32(&h, 384));
    ensure!(block >= SECTOR && block.is_multiple_of(SECTOR), "the image is damaged: its pieces have an impossible size");
    let Some(b) = i.table(map, count * 4)? else { return Ok(i.end()) };
    // The two highest numbers say that there is nothing.
    for (n, o) in b.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).enumerate().filter(|(_, o)| *o < u32::MAX - 1) {
        i.needs((u64::from(o) * block).saturating_add(data), inside(n as u64, block, disk));
    }
    Ok(i.end())
}

fn vhd(i: &mut Image) -> anyhow::Result<End> {
    const FIXED: u8 = 2;
    // Its beginning is also at its end, and the fixed ones only have the end.
    let foot = i.len.checked_sub(SECTOR).map(|at| i.table(at, SECTOR)).transpose()?.flatten().filter(|f| f.starts_with(b"conectix"));
    let h = match &foot {
        Some(f) => f.clone(),
        None => i.table(0, SECTOR)?.filter(|h| h.starts_with(b"conectix")).context("the image is damaged")?,
    };
    if h[63] == FIXED {
        i.wants(be64(&h, 48), SECTOR);
        return Ok(i.end());
    }
    i.last = (0, 0);
    let Some(d) = i.table(be64(&h, 16), 1024)? else { return Ok(i.end()) };
    ensure!(d.starts_with(b"cxsparse"), "the image is damaged: it does not have its tables");
    let (map, count, block) = (be64(&d, 16), be32(&d, 28), be32(&d, 32));
    ensure!(block >= SECTOR && block.is_multiple_of(SECTOR), "the image is damaged: its pieces have an impossible size");
    let Some(b) = i.table(map, count * 4)? else { return Ok(i.end()) };
    // Before each piece it says which of its sectors are there.
    let front = (block / SECTOR).div_ceil(8).next_multiple_of(SECTOR);
    for o in b.as_chunks::<4>().0.iter().map(|c| u32::from_be_bytes(*c)).filter(|o| *o != u32::MAX) {
        i.needs(u64::from(o) * SECTOR, front + block);
    }
    // And after all of them, its end.
    i.wants(i.last.1.next_multiple_of(SECTOR), SECTOR);
    Ok(match i.end() {
        End::Whole if foot.is_none() => no_end(),
        e => e,
    })
}

/// An identifier as these files keep it.
const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> [u8; 16] {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6], d[7]]
}

fn vhdx(i: &mut Image) -> anyhow::Result<End> {
    const MAP: [u8; 16] = guid(0x2dc2_7766, 0xf623, 0x4200, [0x9d, 0x64, 0x11, 0x5e, 0x9b, 0xfd, 0x4a, 0x08]);
    const ABOUT: [u8; 16] = guid(0x8b7c_a206, 0x4790, 0x4b9a, [0xb8, 0xfe, 0x57, 0x5f, 0x05, 0x0f, 0x88, 0x6e]);
    const BLOCK: [u8; 16] = guid(0xcaa1_6737, 0xfa36, 0x4d43, [0xb3, 0xb6, 0x33, 0xf0, 0xaa, 0x44, 0xe7, 0x6b]);
    const DISK: [u8; 16] = guid(0x2fa5_4224, 0xcd1b, 0x4876, [0xb2, 0x11, 0x5d, 0xbe, 0xd8, 0x3b, 0xf4, 0xb8]);
    const LOGICAL: [u8; 16] = guid(0x8141_bf1d, 0xa96f, 0x4709, [0xba, 0x47, 0xf2, 0x33, 0xa8, 0xfa, 0xab, 0x5f]);
    const DAMAGED: &str = "the image is damaged: its tables cannot be read";
    i.wants(0, MIB);
    if i.len < MIB {
        return Ok(i.end());
    }
    // The list of regions is there twice.
    let mut regions = None;
    for at in [192 << 10, 256 << 10] {
        regions = regions.or(i.table(at, 64 << 10)?.filter(|r| r.starts_with(b"regi")));
    }
    let regions = regions.context(DAMAGED)?;
    let find = |list: &[u8], from: usize, count: u64, what: [u8; 16]| list[from..].as_chunks::<32>().0.iter().take(count as usize).find(|e| e[..16] == what).copied();
    let count = le32(&regions, 8);
    let (map, about) = (find(&regions, 16, count, MAP).context(DAMAGED)?, find(&regions, 16, count, ABOUT).context(DAMAGED)?);
    let at = le64(&about, 16);
    ensure!(le32(&about, 24) >= 64 << 10, DAMAGED);
    let map = i.table(le64(&map, 16), le32(&map, 24))?;
    let Some(about) = i.table(at, le32(&about, 24))? else { return Ok(i.end()) };
    ensure!(about.starts_with(b"metadata"), DAMAGED);
    let count = le32(&about, 8) >> 16;
    let value = |what, len: usize| {
        let from = le32(&find(&about, 32, count, what).context(DAMAGED)?, 16) as usize;
        let mut b = about.get(from..from.saturating_add(len)).context(DAMAGED)?.to_vec();
        b.resize(8, 0);
        anyhow::Ok(le64(&b, 0))
    };
    let (block, disk, logical) = (value(BLOCK, 4)?, value(DISK, 8)?, value(LOGICAL, 4)?);
    ensure!(block >= MIB && block.is_power_of_two() && block <= 256 * MIB && [512, 4096].contains(&logical), DAMAGED);
    let Some(map) = map else { return Ok(i.end()) };
    // After each so many pieces there is an entry about their sectors, which only matters with a parent.
    let turn = (logical << 23) / block;
    for (n, e) in map.as_chunks::<8>().0.iter().map(|c| u64::from_le_bytes(*c)).enumerate() {
        let (n, state, at) = (n as u64, e & 7, e & !0xf_ffff);
        if (n + 1).is_multiple_of(turn + 1) || !(6..=7).contains(&state) {
            continue;
        }
        let len = inside(n - n / (turn + 1), block, disk);
        if len > 0 {
            i.needs(at, len);
        }
    }
    Ok(i.end())
}

/// It says nothing of itself, but the disk inside usually has a table with where its partitions end.
fn raw(i: &mut Image) -> anyhow::Result<End> {
    for sector in [512, 4096] {
        // Each table is twice, and the first one says where the second is: in the last sector.
        if let Some(t) = i.table(0, sector * 2)?.filter(|t| t[sector as usize..].starts_with(b"EFI PART")) {
            i.last = (0, 0);
            i.wants(le64(&t, sector as usize + 32).saturating_mul(sector), sector);
            return Ok(rounded(i));
        }
    }
    i.last = (0, 0);
    if let Some(t) = i.table(0, SECTOR)? {
        let parts = &t[446..510].as_chunks::<16>().0;
        // A volume without partitions has the same mark at its end, and code where the table would be.
        let table = t[510..] == [0x55, 0xaa] && parts.iter().all(|p| p[0] & 0x7f == 0 && (p[4] == 0) == (le32(p, 12) == 0)) && parts.iter().any(|p| p[4] != 0 && le32(p, 8) > 0);
        for p in parts.iter().filter(|p| table && p[4] != 0 && p[4] != 0xee) {
            i.wants(le32(p, 8) * SECTOR, le32(p, 12) * SECTOR);
        }
    }
    Ok(rounded(i))
}

/// All disks have whole sectors.
fn rounded(i: &mut Image) -> End {
    i.wants(0, i.len.next_multiple_of(SECTOR));
    if i.end() == End::Whole { End::Unknown } else { i.end() }
}

#[cfg(test)]
mod tests;
