// Own
//! A file in memory, which can lose what a power cut would lose. For the tests and the proofs.

use crate::bytes::{Bytes, Stretch, Zeros};
use crate::error::code::{EIO, ENOSPC};
use crate::{Error, Result};
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

const SECTOR: usize = 512;
type Sector = [u8; SECTOR];

#[derive(Default, Clone)]
struct State {
    now: BTreeMap<u64, Sector>,
    len: u64,
    kept: BTreeMap<u64, Sector>,
    kept_len: u64,
    /// Sectors written since the last `sync`, each with all that it has been in between. None: a hole.
    pending: BTreeMap<u64, Vec<Option<Sector>>>,
    lens: Vec<u64>,
    calls: u64,
    fail_at: Option<u64>,
    broken: bool,
    room: Option<u64>,
    once: Option<u64>,
    /// The call that failed once was a `sync`.
    unkept: bool,
}

#[derive(Default)]
pub struct Memory {
    state: Mutex<State>,
}

impl Memory {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_vec(bytes: &[u8]) -> Self {
        let m = Self::new();
        m.write(0, bytes).expect("memory takes it");
        m.sync().expect("memory keeps it");
        m
    }

    pub fn to_vec(&self) -> Vec<u8> {
        let mut v = vec![0; self.lock().len as usize];
        self.read(0, &mut v).expect("memory gives it");
        v
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// How many calls that change something there have been, `sync` too.
    pub fn calls(&self) -> u64 {
        self.lock().calls
    }

    /// From the call number `n` on, nothing is done any more and every call fails: the power is gone.
    pub fn fail_at(&self, n: u64) {
        self.lock().fail_at = Some(n);
    }

    /// The call number `n` fails, and those after it do not.
    pub fn fail_once(&self, n: u64) {
        self.lock().once = Some(n);
    }

    /// Whether the call that failed so was a `sync`.
    pub fn unkept(&self) -> bool {
        self.lock().unkept
    }

    /// The drive ends there, and nothing goes beyond.
    pub fn ends_at(&self, end: Option<u64>) {
        self.lock().room = end;
    }

    /// The file as a power cut now could leave it: each sector that no `sync` kept is any of those that it has been, and so is the length.
    pub fn cut(&self, seed: u64) -> Self {
        let mut s = self.lock().clone();
        let mut x = seed.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        let mut dice = |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 33) as usize % n
        };
        // Some seeds lose everything or nothing, which a die for each sector would hardly ever do.
        let mode = dice(4);
        for (at, was) in std::mem::take(&mut s.pending) {
            let n = match mode {
                0 => 0,
                1 => was.len(),
                _ => dice(was.len() + 1),
            };
            if n > 0 {
                match was[n - 1] {
                    Some(b) => s.kept.insert(at, b),
                    None => s.kept.remove(&at),
                };
            }
        }
        let len = match mode {
            0 => s.kept_len,
            1 => s.len,
            _ => match dice(s.lens.len() + 1) {
                0 => s.kept_len,
                n => s.lens[n - 1],
            },
        };
        s.kept.retain(|&at, _| at < len);
        let state = State { now: s.kept.clone(), len, kept: s.kept, kept_len: len, ..State::default() };
        Self { state: Mutex::new(state) }
    }
}

impl State {
    fn change(&mut self) -> Result<()> {
        if self.broken || self.fail_at.is_some_and(|n| self.calls >= n) {
            self.broken = true;
            return Err(Error::code(EIO));
        }
        self.calls += 1;
        if self.once == Some(self.calls - 1) {
            self.once = None;
            return Err(Error::code(EIO));
        }
        Ok(())
    }

    fn fits(&self, end: u64) -> Result<()> {
        if self.room.is_some_and(|r| end > r) { Err(Error::code(ENOSPC)) } else { Ok(()) }
    }

    fn put(&mut self, at: u64, b: Option<Sector>) {
        match b {
            Some(b) => self.now.insert(at, b),
            None => self.now.remove(&at),
        };
        let was = self.pending.entry(at).or_default();
        if was.last() != Some(&b) {
            was.push(b);
        }
    }

    fn resize(&mut self, len: u64) {
        if len != self.len {
            self.len = len;
            self.lens.push(len);
        }
    }

    /// The sectors that have something, from the one of `at` to `end`.
    fn there(&self, at: u64, end: u64) -> Vec<u64> {
        self.now.range(at - at % SECTOR as u64..end).map(|(&k, _)| k).collect()
    }
}

/// Each sector that the bytes touch: (its offset, where in it, where in the buffer, how many).
fn sectors(at: u64, len: usize) -> impl Iterator<Item = (u64, usize, usize, usize)> {
    let mut done = 0;
    std::iter::from_fn(move || {
        if done == len {
            return None;
        }
        let place = at + done as u64;
        let skip = (place % SECTOR as u64) as usize;
        let n = (SECTOR - skip).min(len - done);
        done += n;
        Some((place - skip as u64, skip, done - n, n))
    })
}

impl Bytes for Memory {
    fn len(&self) -> Result<u64> {
        Ok(self.lock().len)
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let s = self.lock();
        if s.broken {
            return Err(Error::code(EIO));
        }
        for (sector, skip, to, n) in sectors(at, into.len()) {
            match s.now.get(&sector) {
                Some(b) => into[to..to + n].copy_from_slice(&b[skip..skip + n]),
                None => into[to..to + n].fill(0),
            }
        }
        Ok(())
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let mut s = self.lock();
        s.change()?;
        s.fits(at + from.len() as u64)?;
        for (sector, skip, to, n) in sectors(at, from.len()) {
            let mut b = s.now.get(&sector).copied().unwrap_or([0; SECTOR]);
            b[skip..skip + n].copy_from_slice(&from[to..to + n]);
            s.put(sector, Some(b));
        }
        let len = s.len.max(at + from.len() as u64);
        s.resize(len);
        Ok(())
    }

    fn zero(&self, at: u64, len: u64, _how: Zeros) -> Result<()> {
        let mut s = self.lock();
        s.change()?;
        let end = at + len;
        s.fits(end)?;
        for sector in s.there(at, end) {
            let mut b = s.now[&sector];
            let (from, to) = ((at.max(sector) - sector) as usize, (end - sector).min(SECTOR as u64) as usize);
            b[from..to].fill(0);
            s.put(sector, (to - from < SECTOR).then_some(b));
        }
        let len = s.len.max(end);
        s.resize(len);
        Ok(())
    }

    /// The worst that a drive may do: what was discarded reads as something else.
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        let mut s = self.lock();
        s.change()?;
        let end = at + len;
        for sector in s.there(at, end) {
            if sector >= at && sector + SECTOR as u64 <= end {
                s.put(sector, Some([0xdd; SECTOR]));
            }
        }
        Ok(())
    }

    fn set_len(&self, len: u64) -> Result<()> {
        let mut s = self.lock();
        s.change()?;
        s.fits(len)?;
        for sector in s.there(len, u64::MAX) {
            let mut b = s.now[&sector];
            let from = len.saturating_sub(sector) as usize;
            b[from.min(SECTOR)..].fill(0);
            s.put(sector, (from > 0).then_some(b));
        }
        s.resize(len);
        Ok(())
    }

    fn reserve(&self, _from: u64, len: u64, _written: bool) -> Result<()> {
        let mut s = self.lock();
        s.change()?;
        s.fits(len)?;
        let len = s.len.max(len);
        s.resize(len);
        Ok(())
    }

    fn sync(&self) -> Result<()> {
        let mut s = self.lock();
        if let Err(e) = s.change() {
            s.unkept = !s.broken;
            return Err(e);
        }
        for (at, was) in std::mem::take(&mut s.pending) {
            match was.last().copied().flatten() {
                Some(b) => s.kept.insert(at, b),
                None => s.kept.remove(&at),
            };
        }
        s.kept_len = s.len;
        s.lens.clear();
        Ok(())
    }

    fn stretch(&self, at: u64, len: u64) -> Result<(Stretch, u64)> {
        let s = self.lock();
        let sector = at - at % SECTOR as u64;
        if s.now.contains_key(&sector) {
            let mut end = sector + SECTOR as u64;
            while end < at + len && s.now.contains_key(&end) {
                end += SECTOR as u64;
            }
            return Ok((Stretch::Data, len.min(end - at)));
        }
        let end = s.now.range(sector..).next().map_or(u64::MAX, |(&k, _)| k);
        Ok((Stretch::Hole, len.min(end - at)))
    }

    fn stored(&self) -> Option<u64> {
        Some((self.lock().now.len() * SECTOR) as u64)
    }

    fn name(&self) -> &str {
        "memory"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn what_was_synced_survives_every_cut() {
        let m = Memory::new();
        m.write(100, &[1; 1000]).unwrap();
        m.sync().unwrap();
        m.write(600, &[2; 1000]).unwrap();
        let mut seen = BTreeSet::new();
        for seed in 0..64 {
            let v = m.cut(seed).to_vec();
            assert!(v.len() == 1100 || v.len() == 1600, "{}", v.len());
            assert!(v[100..600].iter().all(|&b| b == 1));
            assert!(v[600..1100].iter().all(|&b| b == 1 || b == 2));
            seen.insert(v);
        }
        assert!(seen.len() > 3, "the cuts have to differ");
    }

    #[test]
    fn after_the_power_is_gone_nothing_is_written() {
        let m = Memory::new();
        m.write(0, &[1; 512]).unwrap();
        m.fail_at(1);
        assert!(m.write(0, &[2; 512]).is_err());
        assert!(m.sync().is_err());
        assert!(m.cut(1).to_vec().iter().all(|&b| b < 2));
    }
}
