//! Small changes inside a qcow2 that nobody uses, made here and by nobody else: the settings that the
//! menu of an Android reads before it starts, and some words of its system.
//!
//! Only what has its place already is written, and with the same length, so the tables of the image stay as they are.

use anyhow::{Context, Result, bail, ensure};
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The first line of the block of settings of GRUB, and how long the block is.
const GRUB: &[u8] = b"# GRUB Environment Block\n";
const BLOCK: usize = 1024;

pub struct Image {
    file: File,
    bits: u32,
    /// Where each table of the second level is.
    tables: Vec<u64>,
    pub size: u64,
}

pub struct Partition {
    pub name: String,
    pub at: u64,
    pub len: u64,
}

impl Image {
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut h = [0; 104];
        file.read_exact(&mut h)?;
        let (u32_at, u64_at) = (|at: usize| u32::from_be_bytes(h[at..at + 4].try_into().unwrap()), |at: usize| u64::from_be_bytes(h[at..at + 8].try_into().unwrap()));
        ensure!(h.starts_with(b"QFI\xfb") && u64_at(8) == 0 && u32_at(32) == 0, "it is not a qcow2 that is whole in itself");
        ensure!(u32_at(4) == 2 || u64_at(72) == 0, "it is a qcow2 of a kind that is not changed here");
        ensure!(u32_at(60) == 0, "it has snapshots");
        let (bits, count) = (u32_at(20), u32_at(36) as usize);
        ensure!((9..=21).contains(&bits) && count <= 1 << 20, "its header is damaged");
        file.seek(SeekFrom::Start(u64_at(40)))?;
        let mut t = vec![0; count * 8];
        file.read_exact(&mut t)?;
        let tables = t.chunks(8).map(|b| u64::from_be_bytes(b.try_into().unwrap()) & 0x00ff_ffff_ffff_fe00).collect();
        Ok(Self { file, bits, tables, size: u64_at(24) })
    }

    /// Where the cluster of this place is in the file; nothing if it is all zeros.
    fn place(&mut self, at: u64) -> Result<Option<u64>> {
        ensure!(at < self.size, "it falls outside of the disk");
        let per = 1u64 << (self.bits - 3);
        let cluster = at >> self.bits;
        let table = *self.tables.get((cluster / per) as usize).context("its tables are damaged")?;
        if table == 0 {
            return Ok(None);
        }
        let mut e = [0; 8];
        self.file.seek(SeekFrom::Start(table + cluster % per * 8))?;
        self.file.read_exact(&mut e)?;
        let e = u64::from_be_bytes(e);
        ensure!(e & 1 << 62 == 0, "that part of it is compressed");
        let to = e & 0x00ff_ffff_ffff_fe00;
        Ok((e & 1 == 0 && to != 0).then_some(to + (at & ((1 << self.bits) - 1))))
    }

    /// The pieces of one cluster each that a range has.
    fn pieces(&self, at: u64, len: usize) -> Vec<(u64, std::ops::Range<usize>)> {
        let (whole, mut out, mut done) = (1usize << self.bits, vec![], 0);
        while done < len {
            let from = at + done as u64;
            let n = (whole - (from as usize & (whole - 1))).min(len - done);
            out.push((from, done..done + n));
            done += n;
        }
        out
    }

    pub fn read(&mut self, at: u64, len: usize) -> Result<Vec<u8>> {
        let mut out = vec![0; len];
        for (from, r) in self.pieces(at, len) {
            if let Some(p) = self.place(from)? {
                self.file.seek(SeekFrom::Start(p))?;
                self.file.read_exact(&mut out[r])?;
            }
        }
        Ok(out)
    }

    pub fn write(&mut self, at: u64, b: &[u8]) -> Result<()> {
        for (from, r) in self.pieces(at, b.len()) {
            let p = self.place(from)?.context("there is nothing written there")?;
            self.file.seek(SeekFrom::Start(p))?;
            self.file.write_all(&b[r])?;
        }
        Ok(())
    }

    /// The same disk as a plain file, with holes where it has nothing.
    pub fn unfold(&mut self, to: &Path) -> Result<()> {
        let mut out = File::create_new(to)?;
        out.set_len(self.size)?;
        let whole = 1usize << self.bits;
        for at in (0..self.size).step_by(whole) {
            let Some(p) = self.place(at)? else { continue };
            let mut b = vec![0; whole.min((self.size - at) as usize)];
            self.file.seek(SeekFrom::Start(p))?;
            self.file.read_exact(&mut b)?;
            out.seek(SeekFrom::Start(at))?;
            out.write_all(&b)?;
        }
        out.sync_all()?;
        Ok(())
    }

    pub fn partitions(&mut self) -> Result<Vec<Partition>> {
        let h = self.read(512, 512)?;
        ensure!(h.starts_with(b"EFI PART"), "it has no table of partitions");
        let (u32_at, u64_at) = (|b: &[u8], at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap()), |b: &[u8], at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap()));
        let (first, count, long) = (u64_at(&h, 72), u32_at(&h, 80) as usize, u32_at(&h, 84) as usize);
        ensure!(count <= 256 && (128..=512).contains(&long) && first < self.size / 512, "its table of partitions is damaged");
        let all = self.read(first * 512, count * long)?;
        let mut out = vec![];
        for p in all.chunks(long).filter(|p| p[..16] != [0; 16]) {
            let (from, to) = (u64_at(p, 32), u64_at(p, 40));
            ensure!(from <= to && to < self.size / 512, "its table of partitions is damaged");
            let name: Vec<u16> = p[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
            out.push(Partition { name: String::from_utf16_lossy(&name), at: from * 512, len: (to + 1 - from) * 512 });
        }
        Ok(out)
    }

    /// Where the settings of its menu are: a file of one block, which begins where a sector does.
    fn menu(&mut self) -> Result<u64> {
        let p = self.partitions()?.into_iter().find(|p| p.name.eq_ignore_ascii_case("persist")).context("it has no partition for the settings of its menu")?;
        ensure!(p.len <= 64 << 20, "the partition of the settings of its menu is too large");
        let all = self.read(p.at, p.len as usize)?;
        let found: Vec<usize> = (0..all.len()).step_by(512).filter(|k| all[*k..].starts_with(GRUB)).collect();
        let [k] = found[..] else { bail!("the settings of its menu are not where they were expected") };
        Ok(p.at + k as u64)
    }

    /// Changes what the menu reads, as its own page of settings would.
    pub fn set_menu(&mut self, change: &[(&str, &str)]) -> Result<()> {
        let at = self.menu()?;
        let old = String::from_utf8(self.read(at, BLOCK)?).context("the settings of its menu are damaged")?;
        let mut lines: BTreeMap<&str, &str> = old.lines().filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('=')).collect();
        for (k, v) in change {
            ensure!(!v.contains(['\n', '\\']) && !k.contains(['=', '\n']), "a setting of the menu cannot have that");
            lines.insert(k, v);
        }
        let mut new = GRUB.to_vec();
        lines.iter().for_each(|(k, v)| new.extend(format!("{k}={v}\n").bytes()));
        ensure!(new.len() <= BLOCK, "the settings of its menu do not fit");
        new.resize(BLOCK, b'#');
        self.write(at, &new)?;
        self.file.sync_all()?;
        Ok(())
    }

    /// Puts each text in the place of another one of the same length, wherever that is in the partition with this name.
    pub fn replace(&mut self, partition: &str, changes: &[(Vec<u8>, Vec<u8>)]) -> Result<()> {
        const PIECE: usize = 4 << 20;
        let p = self.partitions()?.into_iter().find(|p| p.name.eq_ignore_ascii_case(partition)).with_context(|| format!("it has no partition {partition}"))?;
        let most = changes.iter().map(|(a, _)| a.len()).max().unwrap_or(0);
        ensure!(changes.iter().all(|(a, b)| !a.is_empty() && a.len() == b.len()) && most < PIECE, "what replaces a text has to be as long as it");
        let finders: Vec<_> = changes.iter().map(|(a, _)| memchr::memmem::Finder::new(a)).collect();
        let (mut seen, mut from) = (vec![vec![]; changes.len()], 0);
        while from < p.len {
            // Each piece goes on a little in the next one, for what falls between both.
            let len = (p.len - from).min((PIECE + most) as u64) as usize;
            let piece = self.read(p.at + from, len)?;
            for (f, at) in finders.iter().zip(&mut seen) {
                at.extend(f.find_iter(&piece).take_while(|k| *k < PIECE).map(|k| p.at + from + k as u64));
            }
            from += PIECE as u64;
        }
        ensure!(seen.iter().all(|at| !at.is_empty()), "its system is not the one that was expected");
        for (at, (_, new)) in seen.iter().zip(changes) {
            at.iter().try_for_each(|at| self.write(*at, new))?;
        }
        self.file.sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A qcow2 of 64 KiB clusters with a table of partitions, all of it with its place, and `texts` where they say.
    pub fn image(path: &Path, texts: &[(u64, &[u8])]) {
        const C: usize = 1 << 16;
        let (size, clusters) = (8 << 20, 128);
        let mut raw = vec![0u8; size];
        raw[512..520].copy_from_slice(b"EFI PART");
        raw[512 + 72..512 + 80].copy_from_slice(&2u64.to_le_bytes());
        raw[512 + 80..512 + 84].copy_from_slice(&4u32.to_le_bytes());
        raw[512 + 84..512 + 88].copy_from_slice(&128u32.to_le_bytes());
        for (i, (name, from, to)) in [("super", 2048u64, 10239u64), ("persist", 10240, 12287)].into_iter().enumerate() {
            let e = &mut raw[1024 + 128 * i..][..128];
            e[0] = 1;
            e[32..40].copy_from_slice(&from.to_le_bytes());
            e[40..48].copy_from_slice(&to.to_le_bytes());
            name.encode_utf16().enumerate().for_each(|(k, c)| e[56 + 2 * k..58 + 2 * k].copy_from_slice(&c.to_le_bytes()));
        }
        texts.iter().for_each(|(at, t)| raw[*at as usize..][..t.len()].copy_from_slice(t));
        // Header, table of tables, one table, and the clusters, the last of the disk the first in the file.
        let mut f = vec![0u8; 3 * C];
        f[..4].copy_from_slice(b"QFI\xfb");
        f[4..8].copy_from_slice(&3u32.to_be_bytes());
        f[20..24].copy_from_slice(&16u32.to_be_bytes());
        f[24..32].copy_from_slice(&(size as u64).to_be_bytes());
        f[36..40].copy_from_slice(&1u32.to_be_bytes());
        f[40..48].copy_from_slice(&(C as u64).to_be_bytes());
        f[C..C + 8].copy_from_slice(&((2 * C as u64) | (1 << 63)).to_be_bytes());
        for n in 0..clusters {
            let to = (3 + clusters - 1 - n) * C;
            // Those with nothing do not have a place.
            if raw[n * C..(n + 1) * C].iter().any(|b| *b != 0) {
                f[2 * C + 8 * n..][..8].copy_from_slice(&(to as u64 | 1 << 63).to_be_bytes());
            }
        }
        for n in (0..clusters).rev() {
            f.extend(&raw[n * C..(n + 1) * C]);
        }
        std::fs::write(path, f).unwrap();
    }

    fn folder(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("oxhive-android-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    const SUPER: u64 = 1 << 20;
    const PERSIST: u64 = 5 << 20;

    #[test]
    fn its_menu_and_its_words_change_in_their_place() {
        let dir = folder("image");
        let path = dir.join("a.qcow2");
        let mut env = b"# GRUB Environment Block\n# another line\ngrub_timeout=10\nquiet=0\n".to_vec();
        env.resize(BLOCK, b'#');
        // One of them is between two clusters.
        image(&path, &[(PERSIST + 4096, &env), (SUPER + (1 << 16) - 5, b"\nro.debuggable=0\n")]);
        let mut i = Image::open(&path).unwrap();
        i.set_menu(&[("grub_timeout", "0"), ("new", "a>b")]).unwrap();
        let now = String::from_utf8(i.read(PERSIST + 4096, BLOCK).unwrap()).unwrap();
        assert!(now.starts_with("# GRUB Environment Block\ngrub_timeout=0\nnew=a>b\nquiet=0\n###"), "{now}");
        assert!(i.set_menu(&[("x", &"y".repeat(2000))]).is_err() && i.set_menu(&[("x", "a\nb")]).is_err());
        let change = |a: &str, b: &str| vec![(a.as_bytes().to_vec(), b.as_bytes().to_vec())];
        i.replace("super", &change("\nro.debuggable=0\n", "\nro.debuggable=1\n")).unwrap();
        assert_eq!(i.read(SUPER + (1 << 16) - 5, 17).unwrap(), b"\nro.debuggable=1\n");
        assert!(i.replace("super", &change("\nro.debuggable=0\n", "\nro.debuggable=1\n")).is_err(), "it is not there any more");
        assert!(i.replace("super", &change("ab", "abc")).is_err() && i.replace("other", &[]).is_err());
        assert!(i.write(3 << 20, b"x").is_err(), "what has no place is not given one");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_damaged_is_refused_and_nothing_breaks() {
        let dir = folder("damaged");
        let path = dir.join("a.qcow2");
        image(&path, &[(PERSIST, GRUB)]);
        let good = std::fs::read(&path).unwrap();
        let mut x = 7u32;
        let mut next = move || { x ^= x << 13; x ^= x >> 17; x ^= x << 5; x as usize };
        for _ in 0..60 {
            let mut b = good.clone();
            for _ in 0..1 + next() % 4 {
                let at = [next() % 104, (1 << 16) + next() % 8, (2 << 16) + next() % 1024, b.len() - (1 << 16) + 512 + next() % 1024][next() % 4];
                b[at] = next() as u8;
            }
            std::fs::write(&path, b).unwrap();
            if let Ok(mut i) = Image::open(&path) {
                let _ = i.set_menu(&[("a", "b")]);
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
