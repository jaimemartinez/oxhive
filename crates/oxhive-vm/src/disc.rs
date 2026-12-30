//! For which processors an ISO image starts, read from the image itself.
//!
//! The firmware starts from a disc through its El Torito catalogue, which points to a small FAT file
//! system with EFI/BOOT/BOOTAA64.EFI, BOOTX64.EFI or both. That is what is read here, and also the same
//! folder of the disc (ISO 9660 and Joliet), which is used from a USB drive. UDF is not needed: discs
//! that have it, as those of Windows, have the same catalogue, and without it no firmware starts them.
//!
//! The image comes from anywhere, so nothing in it is believed: each read is checked against the size
//! of the file and all of them together have a limit. What makes no sense is as if it were not there.

use std::collections::{BTreeSet, HashMap};
use std::io::{Read, Result, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::SystemTime;

const SECTOR: u64 = 2048;
/// For the whole image. A normal one needs about a hundredth.
const LIMIT: usize = 8 << 20;
const MAX_FOLDER: usize = 256 << 10;

type Seen = HashMap<PathBuf, (u64, SystemTime, Starts)>;

/// Where a disc starts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Starts {
    /// Names of the processors, in alphabetical order. Empty if the disc does not say.
    pub arch: Vec<&'static str>,
    /// On a PC, with which of our two firmwares: `bios`, `uefi`, both or neither. Our UEFI is of 64 bits and only starts what
    /// is of 64 bits. Nothing if it is not known.
    pub firmware: Option<Vec<&'static str>>,
}

/// As `systems`, read again only if the file changes. Nothing if it cannot be read.
pub fn of(path: &Path) -> Starts {
    static SEEN: Mutex<Option<Seen>> = Mutex::new(None);
    let look = || -> Result<Starts> {
        let about = std::fs::metadata(path)?;
        if !about.is_file() {
            return Ok(Starts::default());
        }
        let (len, changed) = (about.len(), about.modified()?);
        if let Some((l, c, found)) = SEEN.lock().unwrap().get_or_insert_default().get(path)
            && (*l, *c) == (len, changed)
        {
            return Ok(found.clone());
        }
        let found = systems(&mut std::fs::File::open(path)?)?;
        let mut seen = SEEN.lock().unwrap();
        let seen = seen.get_or_insert_default();
        if seen.len() >= 1000 {
            seen.clear();
        }
        seen.insert(path.into(), (len, changed, found.clone()));
        Ok(found)
    };
    look().unwrap_or_default()
}

pub fn systems<R: Read + Seek>(r: &mut R) -> Result<Starts> {
    let len = r.seek(SeekFrom::End(0))?;
    let mut disc = Disc { r, len, left: LIMIT };
    let (mut roots, mut catalogue) = (vec![], None);
    for n in 16..48 {
        let d = disc.read(n * SECTOR, SECTOR as usize)?;
        if d.get(1..6) != Some(b"CD001") {
            break;
        }
        match d[0] {
            0 if d[7..].starts_with(b"EL TORITO SPECIFICATION") => catalogue = Some(long(&d, 71)),
            1 => roots.push((long(&d, 158), long(&d, 166), false)),
            2 if [&b"%/@"[..], b"%/C", b"%/E"].contains(&&d[88..91]) => roots.push((long(&d, 158), long(&d, 166), true)),
            255 => break,
            _ => {}
        }
    }
    let (mut found, mut bios, mut odd) = (BTreeSet::new(), false, false);
    if let Some(at) = catalogue {
        for (platform, sector) in disc.catalogue(at)? {
            // Some programs do not say that an image is for UEFI, so all of them are looked at.
            let mut inside = BTreeSet::new();
            disc.fat(u64::from(sector) * SECTOR, &mut inside)?;
            bios |= platform == 0 && inside.is_empty();
            // It is for UEFI and nobody knows what is in it.
            odd |= platform == 0xef && inside.is_empty();
            found.extend(inside);
        }
    }
    for (sector, len, joliet) in roots {
        disc.folder(sector, len, joliet, &mut found)?;
    }
    // The one of 32 bits comes with some discs for PC, whose processors run both.
    let small = found.remove(SMALL);
    let uefi = found.contains("x86_64");
    // With nothing else, an old one, only for the BIOS of a PC.
    if small || found.is_empty() && bios {
        found.insert("x86_64");
    }
    let firmware = (found.contains("x86_64") && (uefi || !odd)).then(|| [(bios, "bios"), (uefi, "uefi")].into_iter().filter(|(yes, _)| *yes).map(|(_, n)| n).collect());
    Ok(Starts { arch: found.into_iter().collect(), firmware })
}

/// `BOOTIA32`, until it is known what else there is.
const SMALL: &str = "ia32";

/// `BOOTAA64` and the like. Long names may come cut to eight letters.
fn processor(name: &str) -> Option<&'static str> {
    match name.strip_prefix("BOOT")? {
        "X64" => Some("x86_64"),
        "IA32" => Some(SMALL),
        "AA64" => Some("aarch64"),
        "ARM" => Some("arm"),
        n if n.starts_with("RI") => Some("riscv64"),
        n if n.starts_with("LO") => Some("loongarch64"),
        _ => None,
    }
}

fn short(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}

fn long(b: &[u8], at: usize) -> u32 {
    u32::from(short(b, at)) | u32::from(short(b, at + 2)) << 16
}

struct Disc<'a, R> {
    r: &'a mut R,
    len: u64,
    left: usize,
}

/// A FAT file system inside the image. The places are bytes of the image.
struct Fat {
    bits: u8,
    table: u64,
    root: u64,
    root_len: usize,
    root_cluster: u32,
    data: u64,
    cluster: usize,
    count: u32,
}

impl<R: Read + Seek> Disc<'_, R> {
    /// All of it, or nothing if it is not inside the image or too much has been read already.
    fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>> {
        // Many tiny reads cost as well.
        let cost = len.max(512);
        if at.checked_add(len as u64).is_none_or(|end| end > self.len) || cost > self.left {
            return Ok(vec![]);
        }
        self.left -= cost;
        let mut b = vec![0; len];
        self.r.seek(SeekFrom::Start(at))?;
        self.r.read_exact(&mut b)?;
        Ok(b)
    }

    /// Platform and first sector of each image that can start.
    fn catalogue(&mut self, sector: u32) -> Result<Vec<(u8, u32)>> {
        let c = self.read(u64::from(sector) * SECTOR, SECTOR as usize)?;
        if c.first() != Some(&1) || c[30..32] != [0x55, 0xaa] {
            return Ok(vec![]);
        }
        let (mut platform, mut out) = (c[1], vec![]);
        for e in c[32..].chunks(32) {
            match e[0] {
                0x88 => out.push((platform, long(e, 8))),
                0x90 | 0x91 => platform = e[1],
                _ => {}
            }
        }
        Ok(out)
    }

    /// EFI/BOOT from a root folder of ISO 9660 or Joliet.
    fn folder(&mut self, mut sector: u32, mut len: u32, joliet: bool, found: &mut BTreeSet<&'static str>) -> Result<()> {
        for want in ["EFI", "BOOT", ""] {
            let b = self.read(u64::from(sector) * SECTOR, (len as usize).min(MAX_FOLDER))?;
            let mut next = None;
            // No entry crosses from one sector to another.
            for mut s in b.chunks(SECTOR as usize) {
                while let Some(&n) = s.first()
                    && n >= 34
                    && s.len() >= n.into()
                {
                    let (e, rest) = s.split_at(n.into());
                    s = rest;
                    let Some(name) = e.get(33..33 + usize::from(e[32])) else { continue };
                    let name = if joliet {
                        String::from_utf16_lossy(&name.as_chunks().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>())
                    } else {
                        String::from_utf8_lossy(name).into_owned()
                    };
                    let name = name.split(';').next().unwrap_or_default().trim_end_matches('.').to_uppercase();
                    let is_folder = e[25] & 2 != 0;
                    if want.is_empty() && !is_folder {
                        found.extend(name.strip_suffix(".EFI").and_then(processor));
                    } else if is_folder && name == want {
                        next = Some((long(e, 2), long(e, 10)));
                    }
                }
            }
            let Some(n) = next else { break };
            (sector, len) = n;
        }
        Ok(())
    }

    /// EFI/BOOT from a FAT file system, if there is one there.
    fn fat(&mut self, at: u64, found: &mut BTreeSet<&'static str>) -> Result<()> {
        let b = self.read(at, 512)?;
        let Some(f) = Fat::new(&b, at) else { return Ok(()) };
        let mut folder = if f.bits == 32 { self.chain(&f, f.root_cluster)? } else { self.read(f.root, f.root_len)? };
        for want in ["EFI", "BOOT", ""] {
            let mut next = None;
            for e in folder.as_chunks::<32>().0.iter().take_while(|e| e[0] != 0) {
                let attributes = e[11];
                // Deleted, or a label or a piece of a long name.
                if e[0] == 0xe5 || attributes & 8 != 0 {
                    continue;
                }
                let part = |r: std::ops::Range<usize>| String::from_utf8_lossy(&e[r]).trim_end().to_uppercase();
                let (name, ending) = (part(0..8), part(8..11));
                let is_folder = attributes & 0x10 != 0;
                if want.is_empty() && !is_folder && ending == "EFI" {
                    found.extend(processor(&name));
                } else if is_folder && name == want && ending.is_empty() {
                    let high = if f.bits == 32 { u32::from(short(e, 20)) << 16 } else { 0 };
                    next = Some(high | u32::from(short(e, 26)));
                }
            }
            let Some(n) = next else { break };
            folder = self.chain(&f, n)?;
        }
        Ok(())
    }

    /// The beginning of what starts in a cluster, enough for a folder. It ends although the table goes in circles.
    fn chain(&mut self, f: &Fat, mut n: u32) -> Result<Vec<u8>> {
        let mut out = vec![];
        while (2..f.count + 2).contains(&n) && out.len() < MAX_FOLDER {
            let b = self.read(f.data + u64::from(n - 2) * f.cluster as u64, f.cluster)?;
            if b.is_empty() {
                break;
            }
            out.extend(b);
            let at = |bytes: u64| f.table + bytes;
            let i = u64::from(n);
            n = match f.bits {
                12 => {
                    let v = short(&self.read(at(i + i / 2), 2)?, 0);
                    u32::from(if n % 2 == 1 { v >> 4 } else { v & 0xfff })
                }
                16 => short(&self.read(at(i * 2), 2)?, 0).into(),
                _ => long(&self.read(at(i * 4), 4)?, 0) & 0x0fff_ffff,
            };
        }
        Ok(out)
    }
}

impl Fat {
    fn new(b: &[u8], at: u64) -> Option<Fat> {
        if b.len() < 512 {
            return None;
        }
        let (sector, per_cluster, before, tables) = (u32::from(short(b, 11)), u32::from(b[13]), u32::from(short(b, 14)), u32::from(b[16]));
        if ![512, 1024, 2048, 4096].contains(&sector) || !per_cluster.is_power_of_two() || before == 0 || !(1..=2).contains(&tables) {
            return None;
        }
        let or = |small: usize, large: usize| match short(b, small) {
            0 => long(b, large),
            n => n.into(),
        };
        let (total, table) = (or(19, 32), or(22, 36));
        let root_len = u32::from(short(b, 17)) * 32;
        let root = tables.checked_mul(table)?.checked_add(before)?;
        let data = root.checked_add(root_len.div_ceil(sector))?;
        let count = total.checked_sub(data)? / per_cluster;
        let bits = if short(b, 22) == 0 { 32 } else if count < 4085 { 12 } else { 16 };
        // More than there can be in the largest one.
        if table == 0 || count == 0 || count > 0x0fff_fff5 {
            return None;
        }
        let place = |s: u32| at + u64::from(s) * u64::from(sector);
        Some(Fat {
            bits,
            table: place(before),
            root: place(root),
            root_len: root_len as usize,
            root_cluster: long(b, 44),
            data: place(data),
            cluster: (per_cluster * sector) as usize,
            count,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const S: usize = SECTOR as usize;

    fn put(b: &mut Vec<u8>, at: usize, what: &[u8]) {
        b.resize(b.len().max(at + what.len()), 0);
        b[at..at + what.len()].copy_from_slice(what);
    }

    /// An entry of a folder, of ISO 9660 or of Joliet.
    fn entry(name: &str, sector: u32, folder: bool, joliet: bool) -> Vec<u8> {
        let name: Vec<u8> = if joliet { name.encode_utf16().flat_map(u16::to_be_bytes).collect() } else { name.into() };
        let mut e = vec![0; (33 + name.len()).next_multiple_of(2)];
        e[0] = e.len() as u8;
        e[2..6].copy_from_slice(&sector.to_le_bytes());
        e[10..14].copy_from_slice(&(SECTOR as u32).to_le_bytes());
        e[25] = if folder { 2 } else { 0 };
        e[32] = name.len() as u8;
        e[33..33 + name.len()].copy_from_slice(&name);
        e
    }

    /// A disc with these loaders in its folder and these images to start from: platform and contents.
    fn disc(loaders: &[&str], joliet: bool, images: &[(u8, Vec<u8>)]) -> Vec<u8> {
        let mut d = vec![0; 24 * S];
        let root = entry("\0", 21, true, false);
        put(&mut d, 16 * S, if joliet { b"\x02CD001\x01" } else { b"\x01CD001\x01" });
        if joliet {
            put(&mut d, 16 * S + 88, b"%/E");
        }
        put(&mut d, 16 * S + 156, &root);
        put(&mut d, 17 * S, b"\0CD001\x01EL TORITO SPECIFICATION");
        put(&mut d, 17 * S + 71, &20u32.to_le_bytes());
        put(&mut d, 18 * S, b"\xffCD001\x01");
        put(&mut d, 21 * S, &[entry("readme.txt", 1, false, joliet), entry("efi", 22, true, joliet)].concat());
        put(&mut d, 22 * S, &entry("Boot", 23, true, joliet));
        put(&mut d, 23 * S, &loaders.iter().flat_map(|l| entry(l, 1, false, joliet)).collect::<Vec<_>>());
        if let Some((first, _)) = images.first() {
            put(&mut d, 20 * S, &[1, *first]);
            put(&mut d, 20 * S + 30, &[0x55, 0xaa]);
        }
        for (i, (platform, image)) in images.iter().enumerate() {
            let sector = d.len().div_ceil(S);
            // The first one has no header of its own.
            let at = 20 * S + if i == 0 { 32 } else { 32 + i * 64 };
            if i > 0 {
                put(&mut d, at - 32, &[0x91, *platform, 1, 0]);
            }
            put(&mut d, at, &[0x88]);
            put(&mut d, at + 8, &(sector as u32).to_le_bytes());
            put(&mut d, sector * S, image);
        }
        d.resize(d.len().next_multiple_of(S), 0);
        d
    }

    /// A FAT file system of `bits` with these loaders, whose last folder takes two clusters far apart.
    fn fat(bits: u8, loaders: &[&str]) -> Vec<u8> {
        let (total, table, root_entries): (u32, u32, u16) = match bits {
            12 => (2880, 9, 224),
            16 => (20000, 80, 512),
            _ => (70000, 550, 0),
        };
        let mut b = vec![0; 512];
        put(&mut b, 11, &512u16.to_le_bytes());
        put(&mut b, 13, &[1, 1, 0, 2]);
        put(&mut b, 17, &root_entries.to_le_bytes());
        put(&mut b, 32, &total.to_le_bytes());
        put(&mut b, if bits == 32 { 36 } else { 22 }, &table.to_le_bytes()[..if bits == 32 { 4 } else { 2 }]);
        if bits == 32 {
            put(&mut b, 44, &2u32.to_le_bytes());
        }
        let root = 512 * (1 + 2 * table as usize);
        let data = root + usize::from(root_entries) * 32;
        let cluster = |n: usize| data + (n - 2) * 512;
        let row = |name: &str, attributes: u8, n: u16| {
            let mut e = [0; 32];
            e[..11].copy_from_slice(format!("{name:11}").as_bytes());
            e[11] = attributes;
            e[26..28].copy_from_slice(&n.to_le_bytes());
            e
        };
        put(&mut b, if bits == 32 { cluster(2) } else { root }, &[row("A LABEL", 8, 0), row("EFI", 0x10, 3)].concat());
        put(&mut b, cluster(3), &row("BOOT", 0x10, 4));
        // Enough to fill the first cluster: the loaders are in the second.
        put(&mut b, cluster(4), &row("FILLER  TXT", 0, 0).repeat(16));
        put(&mut b, cluster(9), &loaders.iter().flat_map(|l| row(l, 0x20, 7)).collect::<Vec<_>>());
        match bits {
            12 => put(&mut b, 512 + 6, &[9, 0xf0, 0xff]),
            16 => put(&mut b, 512 + 8, &9u16.to_le_bytes()),
            _ => put(&mut b, 512 + 16, &9u32.to_le_bytes()),
        }
        let end = [0xffu8; 4];
        match bits {
            12 => put(&mut b, 512 + 13, &[0xf0, 0xff]),
            16 => put(&mut b, 512 + 18, &end[..2]),
            _ => put(&mut b, 512 + 36, &end),
        }
        b.resize(total as usize * 512, 0);
        b
    }

    fn starts(d: &[u8]) -> Starts {
        systems(&mut Cursor::new(d)).unwrap()
    }

    fn read(d: &[u8]) -> Vec<&'static str> {
        starts(d).arch
    }

    #[test]
    fn says_the_processor_from_what_the_firmware_starts() {
        for bits in [12, 16, 32] {
            assert_eq!(read(&disc(&[], false, &[(0xef, fat(bits, &["BOOTAA64EFI"]))])), ["aarch64"], "{bits}");
            assert_eq!(read(&disc(&[], false, &[(0, vec![1; 2048]), (0xef, fat(bits, &["BOOTX64 EFI"]))])), ["x86_64"], "{bits}");
        }
        let both = fat(12, &["BOOTX64 EFI", "BOOTAA64EFI", "GRUBX64 EFI", "BOOTAA64TXT"]);
        assert_eq!(read(&disc(&[], false, &[(0xef, both)])), ["aarch64", "x86_64"]);
        // Whoever made it did not say that it is for UEFI.
        assert_eq!(read(&disc(&[], false, &[(0, fat(12, &["BOOTAA64EFI"]))])), ["aarch64"]);
        assert_eq!(read(&disc(&[], false, &[(0xef, fat(12, &["BOOTRI~1EFI"]))])), ["riscv64"]);
    }

    #[test]
    fn says_the_processor_from_the_folder_of_the_disc() {
        for joliet in [false, true] {
            assert_eq!(read(&disc(&["BOOTAA64.EFI;1"], joliet, &[])), ["aarch64"]);
            assert_eq!(read(&disc(&["grubx64.efi", "bootia32.efi", "bootx64.efi"], joliet, &[])), ["x86_64"]);
        }
    }

    #[test]
    fn an_old_disc_is_for_pc_and_one_that_does_not_start_says_nothing() {
        assert_eq!(read(&disc(&[], false, &[(0, vec![1; 2048])])), ["x86_64"]);
        assert!(read(&disc(&[], false, &[])).is_empty());
        assert!(read(&disc(&[], false, &[(0xef, vec![1; 2048])])).is_empty());
        for not_a_disc in [vec![], vec![0; 4096], vec![0xff; 40 * S], b"CD001".repeat(20000)] {
            assert!(read(&not_a_disc).is_empty());
        }
    }

    #[test]
    fn says_with_which_firmware_a_disc_for_pc_starts() {
        let old = (0, vec![1; 2048]);
        let of = |loaders: &[&str], images: &[(u8, Vec<u8>)]| starts(&disc(loaders, false, images)).firmware;
        assert_eq!(of(&[], &[old.clone(), (0xef, fat(12, &["BOOTX64 EFI"]))]).unwrap(), ["bios", "uefi"]);
        assert_eq!(of(&[], &[(0xef, fat(12, &["BOOTX64 EFI", "BOOTIA32EFI"]))]).unwrap(), ["uefi"]);
        // Those of Debian of 32 bits, and those from before UEFI.
        assert_eq!(of(&["BOOTIA32.EFI"], &[old.clone(), (0xef, fat(12, &["BOOTIA32EFI"]))]).unwrap(), ["bios"]);
        assert_eq!(of(&[], std::slice::from_ref(&old)).unwrap(), ["bios"]);
        assert!(of(&[], &[(0xef, fat(12, &["BOOTIA32EFI"]))]).unwrap().is_empty());
        // It says that it is for UEFI, and what is there cannot be read.
        assert_eq!(of(&[], &[old, (0xef, vec![1; 2048])]), None);
        assert_eq!(of(&[], &[(0xef, fat(12, &["BOOTAA64EFI"]))]), None);
    }

    #[test]
    fn a_damaged_or_hostile_image_never_breaks_it_nor_makes_it_read_without_end() {
        /// Counts what is read.
        struct Count<'a>(Cursor<&'a [u8]>, usize);
        impl Read for Count<'_> {
            fn read(&mut self, b: &mut [u8]) -> Result<usize> {
                self.1 += b.len();
                self.0.read(b)
            }
        }
        impl Seek for Count<'_> {
            fn seek(&mut self, to: SeekFrom) -> Result<u64> {
                self.0.seek(to)
            }
        }
        let try_it = |d: &[u8]| {
            let mut c = Count(Cursor::new(d), 0);
            systems(&mut c).unwrap();
            assert!(c.1 <= LIMIT);
        };
        let good = disc(&["BOOTAA64.EFI"], true, &[(0, fat(12, &[])), (0xef, fat(16, &["BOOTAA64EFI"])), (0xef, fat(12, &["BOOTX64 EFI"]))]);
        assert_eq!(read(&good), ["aarch64", "x86_64"]);
        for len in (0..30 * S).step_by(97) {
            try_it(&good[..len]);
        }
        // Only where there is something, which is what is read.
        let places: Vec<usize> = good.iter().enumerate().filter(|(_, b)| **b != 0).map(|(i, _)| i).collect();
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut d = good.clone();
        for _ in 0..4000 {
            let mut before = vec![];
            for _ in 0..4 {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let at = places[x as usize % places.len()] + (x >> 60) as usize % 4;
                before.push((at, d[at]));
                d[at] = [0, 1, 0x7f, 0xff, (x >> 40) as u8][(x >> 50) as usize % 5];
            }
            try_it(&d);
            for (at, b) in before.into_iter().rev() {
                d[at] = b;
            }
        }
        assert!(d == good);
        // A folder that is inside itself, a table that goes in circles and sizes out of this world.
        let mut circle = fat(16, &["BOOTAA64EFI"]);
        put(&mut circle, 512 + 18, &4u16.to_le_bytes());
        try_it(&disc(&[], false, &[(0xef, circle)]));
        for (at, what) in [(13, [128u8; 1].as_slice()), (32, &[0xff; 4]), (36, &[0xff; 4]), (44, &[0xff; 4])] {
            let mut f = fat(32, &["BOOTAA64EFI"]);
            put(&mut f, at, what);
            try_it(&disc(&[], false, &[(0xef, f)]));
        }
        let mut huge = good.clone();
        put(&mut huge, 16 * S + 166, &[0xff; 4]);
        try_it(&huge);
    }

    #[test]
    fn a_file_is_read_again_when_it_changes() {
        let path = std::env::temp_dir().join(format!("oxhive-disc-{}.iso", std::process::id()));
        assert_eq!(of(&path), Starts::default());
        std::fs::write(&path, disc(&["BOOTAA64.EFI"], false, &[])).unwrap();
        assert_eq!((of(&path).arch, of(&path).arch), (vec!["aarch64"], vec!["aarch64"]));
        std::fs::write(&path, disc(&["BOOTX64.EFI"], false, &[(0xef, vec![0; 9000])])).unwrap();
        assert_eq!(of(&path).arch, ["x86_64"]);
        std::fs::remove_file(&path).unwrap();
    }
}
