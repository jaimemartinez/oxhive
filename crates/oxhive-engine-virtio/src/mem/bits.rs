// Own
//! Which blocks the guest has. After a call only the words that changed are copied.
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Refused, Value};
use std::ops::Range;

#[derive(Debug)]
pub struct Bits {
    words: Vec<u64>,
    count: u64,
    /// All those that changed are among these.
    changed: Range<usize>,
}

impl Clone for Bits {
    fn clone(&self) -> Self {
        // It may take the place of another one.
        Bits { words: self.words.clone(), count: self.count, changed: 0..self.words.len() }
    }
}
impl PartialEq for Bits {
    fn eq(&self, other: &Self) -> bool {
        self.words == other.words
    }
}

impl Bits {
    pub fn new(blocks: u64) -> Bits {
        let len = blocks.div_ceil(64) as usize;
        Bits { words: vec![0; len], count: 0, changed: 0..len }
    }
    pub fn count(&self) -> u64 {
        self.count
    }
    pub fn good(&self, blocks: u64) -> bool {
        let over = blocks % 64;
        self.words.len() as u64 == blocks.div_ceil(64) && (over == 0 || self.words.last().is_none_or(|w| w >> over == 0))
    }
    /// Each word with bits of those blocks, and which ones.
    fn parts(first: u64, count: u64) -> impl Iterator<Item = (usize, u64)> {
        let end = first + count;
        (first / 64..end.div_ceil(64)).map(move |n| {
            let (from, to) = (first.max(64 * n) - 64 * n, end.min(64 * n + 64) - 64 * n);
            (n as usize, !0 >> (64 - (to - from)) << from)
        })
    }
    /// How many of those the guest has. They are all of here, and at least one.
    pub fn among(&self, first: u64, count: u64) -> u64 {
        Bits::parts(first, count).map(|(n, mask)| u64::from((self.words[n] & mask).count_ones())).sum()
    }
    pub fn set(&mut self, first: u64, count: u64, on: bool) {
        for (n, mask) in Bits::parts(first, count) {
            let w = &mut self.words[n];
            let before = u64::from(w.count_ones());
            if on { *w |= mask } else { *w &= !mask }
            self.count = self.count + u64::from(w.count_ones()) - before;
        }
        let new = (first / 64) as usize..(first + count).div_ceil(64) as usize;
        self.changed = if self.changed.is_empty() { new } else { self.changed.start.min(new.start)..self.changed.end.max(new.end) };
    }
}

impl Value for Bits {
    fn kind(out: &mut String) {
        Vec::<u64>::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.words.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let words = Vec::<u64>::get(from)?;
        Ok(Bits { count: words.iter().map(|w| u64::from(w.count_ones())).sum(), changed: 0..words.len(), words })
    }
    #[inline]
    fn keep(&mut self, kept: &mut Self) {
        if self.words.len() != kept.words.len() {
            kept.words.clone_from(&self.words);
        }
        let these = std::mem::take(&mut self.changed);
        kept.words[these.clone()].copy_from_slice(&self.words[these]);
        kept.count = self.count;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_counted_across_words() {
        let mut b = Bits::new(200);
        for (first, count, on, all) in [(0, 1, true, 1), (60, 10, true, 11), (0, 200, true, 200), (63, 130, false, 70), (199, 1, false, 69), (64, 64, true, 133)] {
            b.set(first, count, on);
            assert_eq!((b.count(), b.among(0, 200)), (all, all));
            assert_eq!(b.among(first, count), if on { count } else { 0 });
        }
        assert!(b.good(200) && !b.good(192) && !b.good(300));
        // What is kept is always as it is.
        let mut kept = b.clone();
        b.keep(&mut kept);
        b.set(130, 3, true);
        b.set(5, 1, false);
        b.keep(&mut kept);
        assert_eq!((&kept, kept.count()), (&b, b.count()));
    }
}
