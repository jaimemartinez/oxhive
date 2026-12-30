//! How much of a disk only its snapshots keep, read from the tables of its qcow2 file.
//!
//! `qemu-img` does not say it. Only whole tables are read, never the data. The file was written by a
//! QEMU that its guest may control, so nothing in it is believed: what does not make sense is
//! left out, and what would take too long or too much memory is not known.

use anyhow::{Context, Result, ensure};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

/// Of the entries of the tables, where the offset is.
const OFFSET: u64 = 0x00ff_ffff_ffff_fe00;
const COMPRESSED: u64 = 1 << 62;
const MAX_TABLE: u64 = 64 << 20;
/// Two bytes for each: 4 TiB of file with clusters of 64 KiB.
const MAX_CLUSTERS: u64 = 64 << 20;

struct Image {
    file: File,
    bits: u32,
    clusters: u64,
    until: Instant,
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().unwrap())
}

impl Image {
    fn read(&mut self, at: u64, len: u64) -> Result<Vec<u8>> {
        ensure!(Instant::now() < self.until, "it takes too long");
        ensure!(len <= MAX_TABLE, "a table is too large");
        self.file.seek(SeekFrom::Start(at))?;
        let mut b = vec![0; len as usize];
        self.file.read_exact(&mut b)?;
        Ok(b)
    }

    /// Where the tables of the second level are.
    fn first_level(&mut self, at: u64, entries: u32) -> Result<Vec<u64>> {
        let b = self.read(at, u64::from(entries) * 8)?;
        Ok(b.as_chunks::<8>().0.iter().map(|c| u64::from_be_bytes(*c) & OFFSET).filter(|o| *o != 0).collect())
    }
}

/// Bytes that go when the snapshots do, in the order given by `rank`: the n-th figure is what is
/// free once all those with rank n or lower are deleted, and not before. What the disk uses now
/// is not counted.
pub(super) fn held_by(path: &Path, ranks: usize, rank: impl Fn(&str) -> usize, until: Instant) -> Result<Vec<u64>> {
    let mut file = File::open(path)?;
    let len = file.seek(SeekFrom::End(0))?;
    let mut i = Image { file, bits: 0, clusters: 0, until };
    let head = i.read(0, 104)?;
    ensure!(head.starts_with(b"QFI\xfb"), "it is not a qcow2 disk");
    let (version, bits) = (u32_at(&head, 4), u32_at(&head, 20));
    ensure!((2..=3).contains(&version) && (9..=21).contains(&bits), "it is of a kind that is not known");
    // Data in another file, or entries of another size.
    ensure!(version == 2 || u64_at(&head, 72) & 0b1_0100 == 0, "it is of a kind that is not known");
    (i.bits, i.clusters) = (bits, len.div_ceil(1 << bits));
    ensure!(i.clusters <= MAX_CLUSTERS, "it is too large");
    let size = 1u64 << bits;

    // The disk as it is now goes first: what it uses is of nobody else.
    let mut tables = vec![(ranks, u64_at(&head, 40), u32_at(&head, 36))];
    let mut at = u64_at(&head, 64);
    for _ in 0..u32_at(&head, 60).min(65536) {
        let b = i.read(at, 40)?;
        let (id, name, extra) = (u16::from_be_bytes([b[12], b[13]]), u16::from_be_bytes([b[14], b[15]]), u32_at(&b, 36));
        ensure!(extra <= 1024, "the list of snapshots is damaged");
        let start = at + 40 + u64::from(extra) + u64::from(id);
        let text = i.read(start, u64::from(name))?;
        tables.push((rank(&String::from_utf8_lossy(&text)).min(ranks), u64_at(&b, 0), u32_at(&b, 8)));
        at = (start + u64::from(name)).next_multiple_of(8);
    }
    tables.sort_by_key(|t| std::cmp::Reverse(t.0));

    // Whoever comes first keeps a cluster, so each table is read once, for the last that will need it.
    let mut taken = vec![false; i.clusters as usize];
    let mut held = vec![0; ranks + 1];
    let mut take = |at: u64, r: usize| {
        let new = taken.get_mut((at >> bits) as usize).is_some_and(|t| !std::mem::replace(t, true));
        if new { held[r] += size }
        new
    };
    for (r, at, entries) in tables {
        for second in i.first_level(at, entries).context("the first table cannot be read")? {
            if second & (size - 1) != 0 || !take(second, r) {
                continue;
            }
            let b = i.read(second, size)?;
            for e in b.as_chunks::<8>().0.iter().map(|c| u64::from_be_bytes(*c)) {
                if e & COMPRESSED != 0 {
                    // Its size is in units of 512 bytes, above the offset.
                    let shift = 62 - (bits - 8);
                    let from = e & ((1 << shift) - 1);
                    let end = (from & !511) + (((e & (COMPRESSED - 1)) >> shift) + 1) * 512;
                    (from >> bits..=(end - 1) >> bits).for_each(|c| _ = take(c << bits, r));
                } else if e & OFFSET != 0 {
                    take(e & OFFSET, r);
                }
            }
        }
    }
    held.pop();
    Ok(held)
}

/// Whether it leaves for later the note of which of its places are in use. After a power cut one of those may name a piece whose
/// data never got there (packaging/trial/arrive-qemu.py), so none of ours is of this kind.
#[cfg(test)]
pub(super) fn is_lazy(path: &Path) -> bool {
    let mut head = [0; 88];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head.starts_with(b"QFI\xfb") && u32_at(&head, 4) >= 3 && u64_at(&head, 80) & 1 != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::qemu::Tools;
    use std::process::Command;
    use std::time::Duration;

    const MIB: u64 = 1 << 20;

    #[test]
    fn says_what_goes_with_each_snapshot() {
        let dir = std::env::temp_dir().join(format!("oxhive-held-{}", crate::auth::random_hex(6).unwrap()));
        std::fs::create_dir(&dir).unwrap();
        let (img, disk) = (Tools::find(None).unwrap().img, dir.join("d.qcow2"));
        let run = |args: &[&str]| assert!(Command::new(&img).args(args).arg(&disk).status().unwrap().success(), "{args:?}");
        let made = Command::new(&img).args(["create", "-q", "-f", "qcow2"]).arg(&disk).arg("1G").status().unwrap();
        assert!(made.success());
        let io = img.with_file_name(format!("qemu-io{}", std::env::consts::EXE_SUFFIX));
        let write = |what: &str| assert!(Command::new(&io).args(["-c", &format!("write -q {what}")]).arg(&disk).status().unwrap().success());
        // Each one keeps 8 MiB that nobody else has, and the first two share 4.
        write("-P 1 0 12M");
        run(&["snapshot", "-c", "a"]);
        write("-P 2 0 8M");
        run(&["snapshot", "-c", "b"]);
        write("-P 3 0 12M");
        run(&["snapshot", "-c", "c"]);
        let soon = || Instant::now() + Duration::from_secs(60);
        let order = |names: &'static [&'static str]| held_by(&disk, names.len(), |n| names.iter().position(|x| *x == n).unwrap_or(names.len()), soon()).unwrap();
        // Beside the data there is a table for each.
        let near = |got: &[u64], want: &[u64]| assert!(got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (w * MIB..w * MIB + MIB).contains(g)), "{got:?} is not {want:?} MiB");
        near(&order(&["a", "b", "c"]), &[8, 12, 0]);
        near(&order(&["b", "a"]), &[8, 12]);
        near(&order(&["b"]), &[8]);
        near(&order(&["none"]), &[0]);
        // And it is so.
        let size = || std::fs::metadata(&disk).unwrap().len();
        let before = order(&["a", "b", "c"]).iter().sum::<u64>();
        for s in ["a", "b", "c"] {
            run(&["snapshot", "-d", s]);
        }
        assert_eq!(order(&["a"]), [0]);
        assert!(before > 20 * MIB && size() > 0);

        assert!(held_by(&disk, 1, |_| 0, Instant::now()).unwrap_err().to_string().contains("too long"));
        // Whatever is in it, it neither hangs nor fails in a worse way.
        let good = std::fs::read(&disk).unwrap();
        for i in 0..104 {
            for v in [0, 0x7f, 0xff] {
                let mut bad = good[..good.len().min(1 << 20)].to_vec();
                bad[i] = v;
                std::fs::write(dir.join("bad"), &bad).unwrap();
                let _ = held_by(&dir.join("bad"), 1, |_| 0, Instant::now() + Duration::from_secs(5));
            }
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
