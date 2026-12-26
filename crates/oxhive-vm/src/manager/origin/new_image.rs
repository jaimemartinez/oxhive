//! A qcow2 file written from its beginning to its end while what goes in it arrives in any order, so
//! that a disk is not kept twice. As `docs/interop/qcow2` of QEMU describes the format, version 3.

use anyhow::{Result, ensure};
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

const CLUSTER: u64 = 64 << 10;
/// Places in a table of the second level.
const PLACES: u64 = CLUSTER / 8;
/// Counts in a block of them, of two bytes.
const COUNTS: u64 = CLUSTER / 2;
const COPIED: u64 = 1 << 63;

pub struct NewImage {
    out: BufWriter<File>,
    size: u64,
    /// Which cluster of the disk is in each one of the file, after the first.
    order: Vec<u32>,
}

impl NewImage {
    pub fn create(path: &Path, size: u64) -> Result<Self> {
        ensure!(size.div_ceil(CLUSTER) <= u32::MAX.into(), "the disk is too large");
        let mut out = BufWriter::with_capacity(1 << 20, File::options().write(true).create_new(true).open(path)?);
        out.write_all(&[0; CLUSTER as usize])?;
        Ok(Self { out, size: size.next_multiple_of(512), order: vec![] })
    }

    /// Up to a cluster, from where one begins.
    pub fn put(&mut self, at: u64, data: &[u8]) -> Result<()> {
        let end = at.checked_add(data.len() as u64);
        ensure!(at.is_multiple_of(CLUSTER) && data.len() as u64 <= CLUSTER && end.is_some_and(|e| e <= self.size), "something is outside of its disk");
        self.out.write_all(data)?;
        self.out.write_all(&vec![0; CLUSTER as usize - data.len()])?;
        self.order.push((at / CLUSTER) as u32);
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        let mut places: Vec<(u32, u32)> = self.order.iter().enumerate().map(|(i, c)| (*c, i as u32 + 1)).collect();
        places.sort_unstable();
        ensure!(places.windows(2).all(|w| w[0].0 != w[1].0), "a piece of a disk came twice");
        let mut used = 1 + places.len() as u64;
        let mut first = vec![0u64; self.size.div_ceil(CLUSTER * PLACES) as usize];
        for part in places.chunk_by(|a, b| u64::from(a.0) / PLACES == u64::from(b.0) / PLACES) {
            let mut table = vec![0u8; CLUSTER as usize];
            for (cluster, there) in part {
                let at = (u64::from(*cluster) % PLACES) as usize * 8;
                table[at..at + 8].copy_from_slice(&((u64::from(*there) * CLUSTER) | COPIED).to_be_bytes());
            }
            self.out.write_all(&table)?;
            first[(u64::from(part[0].0) / PLACES) as usize] = (used * CLUSTER) | COPIED;
            used += 1;
        }
        let first_at = used * CLUSTER;
        used += self.whole(first.iter().flat_map(|e| e.to_be_bytes()).collect())?;

        // The counts are counted too.
        let (mut blocks, mut tables) = (0, 0);
        loop {
            let b = (used + blocks + tables).div_ceil(COUNTS);
            let t = (b * 8).div_ceil(CLUSTER);
            if (b, t) == (blocks, tables) {
                break;
            }
            (blocks, tables) = (b, t);
        }
        let all = used + blocks + tables;
        for b in 0..blocks {
            let mut block = vec![0u8; CLUSTER as usize];
            block.as_chunks_mut::<2>().0.iter_mut().take((all - b * COUNTS).min(COUNTS) as usize).for_each(|c| c[1] = 1);
            self.out.write_all(&block)?;
        }
        self.whole((0..blocks).flat_map(|b| ((used + b) * CLUSTER).to_be_bytes()).collect())?;

        let mut head = b"QFI\xfb\0\0\0\x03".to_vec();
        head.extend([0; 12]);
        head.extend(16u32.to_be_bytes());
        head.extend(self.size.to_be_bytes());
        head.extend(0u32.to_be_bytes());
        head.extend((first.len() as u32).to_be_bytes());
        head.extend(first_at.to_be_bytes());
        head.extend(((used + blocks) * CLUSTER).to_be_bytes());
        head.extend((tables as u32).to_be_bytes());
        // Without snapshots, nor anything that a reader has to know besides.
        head.extend([0; 12 + 24]);
        head.extend(4u32.to_be_bytes());
        head.extend(104u32.to_be_bytes());
        self.out.seek(SeekFrom::Start(0))?;
        self.out.write_all(&head)?;
        self.out.flush()?;
        Ok(self.out.get_ref().sync_all()?)
    }

    /// Writes it up to the end of its last cluster, and says how many it took.
    fn whole(&mut self, mut b: Vec<u8>) -> Result<u64> {
        b.resize(b.len().next_multiple_of(CLUSTER as usize), 0);
        self.out.write_all(&b)?;
        Ok(b.len() as u64 / CLUSTER)
    }
}
