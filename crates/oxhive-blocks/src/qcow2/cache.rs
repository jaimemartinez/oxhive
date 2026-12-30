// Own
//! The pieces of tables that are in memory, up to a limit. A piece that has changed stays until it is written, so the limit can be exceeded by those:
//! whoever changes them looks at [`Pages::many`].

use crate::bytes::Bytes;
use crate::error::code::EIO;
use crate::{Error, Result};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;

/// Offsets of pieces need no better mixing than this, and it is asked on every operation.
#[derive(Default)]
pub(crate) struct Quick(u64);

impl Hasher for Quick {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.write_u64(b.into());
        }
    }
    fn write_u64(&mut self, n: u64) {
        let x = (self.0 ^ n).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        self.0 = x ^ x >> 32;
    }
}

pub(crate) type QuickMap<V> = HashMap<u64, V, BuildHasherDefault<Quick>>;

const NOWHERE: u64 = u64::MAX;
/// Pieces that are read together when the tables are gone through in order.
const AHEAD: u64 = 16;

struct Slot {
    at: u64,
    data: Arc<[u8]>,
    used: bool,
    dirty: bool,
    /// On its way to the drive: read again now, it would be the old one.
    going: bool,
}

pub(crate) struct Pages {
    /// How a fault on purpose calls the moment of reading one.
    moment: &'static str,
    size: usize,
    most: usize,
    slots: Vec<Slot>,
    index: QuickMap<usize>,
    hand: usize,
    dirty: usize,
    /// Where the next one would be missed if they are gone through in order.
    next: u64,
}

impl Pages {
    pub fn new(moment: &'static str, cluster: u64, bytes: usize) -> Self {
        let size = cluster.min(4096) as usize;
        Self { moment, size, most: (bytes / size).max(8), slots: Vec::new(), index: QuickMap::default(), hand: 0, dirty: 0, next: NOWHERE }
    }

    /// How much it may grow from now on.
    pub fn resize(&mut self, bytes: usize) {
        self.most = (bytes / self.size).max(8);
    }

    /// The room that it has, in bytes.
    pub fn most(&self) -> usize {
        self.most * self.size
    }

    /// Bytes of a piece.
    pub fn size(&self) -> u64 {
        self.size as u64
    }

    /// Half of the room has changes: it is time to write them.
    pub fn many(&self) -> bool {
        self.dirty > self.most / 2
    }

    pub fn changed(&self) -> bool {
        self.dirty > 0
    }

    /// Where the pieces that changed go.
    pub fn changes(&self) -> Vec<u64> {
        self.slots.iter().filter(|s| s.dirty).map(|s| s.at).collect()
    }

    /// The piece at `at`, a multiple of its size.
    pub fn get(&mut self, file: &dyn Bytes, at: u64) -> Result<&[u8]> {
        let i = self.find(file, at)?;
        Ok(&self.slots[i].data)
    }

    /// Whether it can be had without reading the file.
    pub fn has(&self, at: u64) -> bool {
        self.index.contains_key(&at)
    }

    /// The same, to change it.
    pub fn change(&mut self, file: &dyn Bytes, at: u64) -> Result<&mut [u8]> {
        let i = self.find(file, at)?;
        Ok(self.touch(i))
    }

    /// A piece that is new: what the file has there is not looked at.
    pub fn fresh(&mut self, at: u64) -> &mut [u8] {
        let i = match self.index.get(&at) {
            Some(&i) => i,
            None => {
                let i = self.room();
                self.put(i, at);
                i
            }
        };
        let b = self.touch(i);
        b.fill(0);
        b
    }

    fn touch(&mut self, i: usize) -> &mut [u8] {
        let s = &mut self.slots[i];
        if !s.dirty {
            s.dirty = true;
            self.dirty += 1;
        }
        // One that is on its way is copied here, and the drive gets it as it was.
        Arc::make_mut(&mut s.data)
    }

    fn put(&mut self, i: usize, at: u64) {
        self.slots[i].at = at;
        self.slots[i].used = true;
        self.index.insert(at, i);
    }

    fn find(&mut self, file: &dyn Bytes, at: u64) -> Result<usize> {
        if let Some(&i) = self.index.get(&at) {
            self.slots[i].used = true;
            return Ok(i);
        }
        let size = self.size as u64;
        // An image may say anything of where its tables are.
        if at > i64::MAX as u64 - AHEAD * size {
            return Err(Error::code(EIO));
        }
        file.event(self.moment)?;
        if at == self.next && self.most as u64 > 2 * AHEAD {
            // To the end of the group. Tables shorter than a group have others after them, or data that nobody will ask here for.
            let n = AHEAD - at / size % AHEAD;
            let mut many = vec![0; n as usize * self.size];
            file.read(at, &mut many)?;
            self.next = at + n * size;
            for (j, b) in many.chunks_exact(self.size).enumerate().rev() {
                let at = at + j as u64 * size;
                if !self.index.contains_key(&at) {
                    let i = self.room();
                    Arc::make_mut(&mut self.slots[i].data).copy_from_slice(b);
                    self.put(i, at);
                }
            }
            return Ok(self.index[&at]);
        }
        let i = self.room();
        file.read(at, Arc::make_mut(&mut self.slots[i].data))?;
        self.next = at + size;
        self.put(i, at);
        Ok(i)
    }

    /// One that is free, and nobody else has.
    fn room(&mut self) -> usize {
        // With changes in most of them, to look for another one each time would be to go through all of them each time.
        if self.slots.len() >= self.most && self.dirty <= self.slots.len() / 2 {
            for _ in 0..2 * self.slots.len() {
                let i = self.hand;
                self.hand = (i + 1) % self.slots.len();
                let s = &mut self.slots[i];
                if s.dirty || s.going {
                    continue;
                }
                if s.used && s.at != NOWHERE {
                    s.used = false;
                    continue;
                }
                if s.at != NOWHERE {
                    self.index.remove(&s.at);
                    s.at = NOWHERE;
                }
                return i;
            }
        }
        self.slots.push(Slot { at: NOWHERE, data: vec![0; self.size].into(), used: false, dirty: false, going: false });
        self.slots.len() - 1
    }

    /// Those between `at` and `at + len` are no longer of any table, changed or not.
    pub fn drop_range(&mut self, at: u64, len: u64) {
        for at in (at..at + len).step_by(self.size) {
            if let Some(i) = self.index.remove(&at) {
                let s = &mut self.slots[i];
                self.dirty -= usize::from(s.dirty);
                (s.at, s.dirty, s.going) = (NOWHERE, false, false);
            }
        }
    }

    /// All that has changed, in the order of the file, to be written. Until [`Self::written`] they are not let go.
    pub fn take(&mut self) -> Vec<(u64, Arc<[u8]>)> {
        let mut v = Vec::with_capacity(self.dirty);
        if self.dirty > 0 {
            for s in self.slots.iter_mut().filter(|s| s.dirty) {
                (s.dirty, s.going) = (false, true);
                v.push((s.at, s.data.clone()));
            }
        }
        self.dirty = 0;
        v.sort_unstable_by_key(|p| p.0);
        v
    }

    /// What was taken is on the drive, or not (`ok`), and then it has to be taken again.
    pub fn written(&mut self, ok: bool) {
        for s in self.slots.iter_mut().filter(|s| s.going) {
            s.going = false;
            if !ok && !s.dirty {
                s.dirty = true;
                self.dirty += 1;
            }
        }
    }

    pub fn forget(&mut self) {
        self.slots.clear();
        self.index.clear();
        (self.hand, self.dirty, self.next) = (0, 0, NOWHERE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;

    #[test]
    fn what_changed_is_never_let_go() {
        let file = Memory::from_vec(&vec![7; 4096 * 64]);
        let mut p = Pages::new("l2_load", 65536, 8 * 4096);
        for i in 0..64 {
            p.change(&file, i * 4096).unwrap()[0] = i as u8;
        }
        assert!(p.many());
        let all = p.take();
        assert_eq!(all.len(), 64);
        assert!(all.iter().enumerate().all(|(i, (at, b))| *at == i as u64 * 4096 && b[0] == i as u8 && b[1] == 7));
        // Changed while it goes: the one that goes is as it was, and it goes again later.
        p.change(&file, 0).unwrap()[0] = 99;
        assert_eq!(all[0].1[0], 0);
        p.written(true);
        let again = p.take();
        assert_eq!((again.len(), again[0].1[0]), (1, 99));
        p.written(false);
        assert_eq!(p.take().len(), 1);
        p.written(true);
        // All are clean, so the file is what counts again, and the room does not grow.
        let slots = p.slots.len();
        for i in 0..64 {
            p.get(&file, i * 4096).unwrap();
        }
        assert_eq!(p.slots.len(), slots);
    }

    #[test]
    fn many_changes_do_not_make_each_one_slower() {
        let file = Memory::new();
        let mut p = Pages::new("l2_load", 512, 8 * 512);
        let begun = std::time::Instant::now();
        for i in 0..60_000 {
            p.change(&file, i * 512).unwrap()[0] = 1;
        }
        assert!(begun.elapsed().as_secs() < 10, "{:?}", begun.elapsed());
        assert_eq!((p.take().len(), p.slots.len()), (60_000, 60_000));
    }
}
