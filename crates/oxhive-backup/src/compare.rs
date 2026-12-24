//! What changed from one backup to the next, and what the new data looks like.
//!
//! Only numbers about blocks: which file they are of is not known here. Data that looks random
//! is encrypted or compressed, and nothing tells one from the other. What does say something is
//! that a place which had readable data has random data now.

use crate::repo::{Backup, CHUNK, Id, Repo};
use anyhow::Result;
use serde::{Deserialize, Serialize};

const BLOCK: usize = 4096;
/// Random data of this length has 7.95 bits for each byte, and text or programs less than 7.
const RANDOM: f64 = 7.9;

/// Everything in bytes. What was not read is estimated from what was.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Changes {
    /// With data, in the new one.
    pub data: u64,
    /// Different from what the one before had there.
    pub changed: u64,
    /// Of what changed, what looks random now.
    pub random: u64,
    /// Of what changed, what was readable before and looks random now.
    pub turned: u64,
    /// Of what was there before in those places, what looked random already.
    pub random_before: u64,
    /// Pieces that differ, and how many of them were read to know the rest.
    pub pieces: u64,
    pub read: u64,
}

fn looks_random(b: &[u8]) -> bool {
    let mut n = [0u32; 256];
    b.iter().for_each(|x| n[*x as usize] += 1);
    let len = b.len() as f64;
    let bits: f64 = n.iter().filter(|n| **n > 0).map(|n| { let p = f64::from(*n) / len; -p * p.log2() }).sum();
    bits > RANDOM
}

impl Repo {
    /// Compares the disks of two backups of the same machine, reading at most `most` pieces of each.
    pub fn compare(&self, old: &Backup, new: &Backup, most: usize) -> Result<Changes> {
        let _lock = self.shared()?;
        let mut c = Changes::default();
        let mut differ: Vec<(Id, Id)> = vec![];
        for d in new.disks.iter().filter(|d| d.name.starts_with("disk-")) {
            let now = self.index(d)?;
            // A disk that is new has nothing to be compared with: its data counts as added to nothing.
            let before = old.disks.iter().find(|o| o.name == d.name).map(|o| self.index(o)).transpose()?.unwrap_or_default();
            for (i, id) in now.iter().enumerate() {
                c.data += if *id == Id::ZERO { 0 } else { CHUNK as u64 };
                let was = before.get(i).copied().unwrap_or(Id::ZERO);
                // What was emptied is not what an attack leaves.
                if was != *id && *id != Id::ZERO {
                    differ.push((was, *id));
                }
            }
        }
        c.pieces = differ.len() as u64;
        let step = differ.len().div_ceil(most.max(1)).max(1);
        let load = |id: &Id| if *id == Id::ZERO { Ok(vec![]) } else { self.load(id) };
        for (was, now) in differ.iter().step_by(step) {
            // One that is damaged is the business of whoever verifies.
            let (Ok(was), Ok(now)) = (load(was), load(now)) else { continue };
            c.read += 1;
            for (n, b) in now.chunks(BLOCK).enumerate() {
                let old = was.get(n * BLOCK..(n * BLOCK + b.len()).min(was.len())).unwrap_or_default();
                if old == b || b.iter().all(|x| *x == 0) {
                    continue;
                }
                let len = b.len() as u64;
                let (is, was_random) = (looks_random(b), looks_random(old));
                c.changed += len;
                c.random += if is { len } else { 0 };
                c.random_before += if was_random { len } else { 0 };
                c.turned += if is && !was_random && old.iter().any(|x| *x != 0) { len } else { 0 };
            }
        }
        if c.read > 0 {
            for v in [&mut c.changed, &mut c.random, &mut c.turned, &mut c.random_before] {
                *v = (*v as u128 * c.pieces as u128 / c.read as u128) as u64;
            }
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_not_random_and_noise_is() {
        let text: Vec<u8> = b"The quick brown fox jumps over the lazy dog. ".iter().copied().cycle().take(BLOCK).collect();
        let mut x = 3u64;
        let noise: Vec<u8> = (0..BLOCK).map(|_| { x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407); (x >> 33) as u8 }).collect();
        assert!(!looks_random(&text) && looks_random(&noise) && !looks_random(&[]));
    }
}
