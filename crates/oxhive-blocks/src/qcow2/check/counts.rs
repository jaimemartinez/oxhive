// Own
//! How many times each cluster of a file is used, in as little memory as it takes: nearly all of them are used once or not at all, so one bit says it, and only
//! the stretches where some are used more take 2, 4, 8... bits for each. A stretch where none is used takes nothing.

/// Clusters of a stretch.
pub(crate) const CHUNK: u64 = 4096;
/// Words of a stretch for each bit of its counts.
const WORDS: usize = CHUNK as usize / 64;

pub(crate) struct Counts {
    /// Empty: all are 0. The number of words says how wide the counts are.
    chunks: Vec<Box<[u64]>>,
    len: u64,
    max: u64,
}

fn mask(width: usize) -> u64 {
    u64::MAX >> (64 - width)
}

fn get(chunk: &[u64], i: usize) -> u64 {
    if chunk.is_empty() {
        return 0;
    }
    let width = chunk.len() / WORDS;
    let bit = i * width;
    chunk[bit / 64] >> (bit % 64) & mask(width)
}

impl Counts {
    /// Of `len` clusters, none of which is counted above `max`.
    pub fn new(len: u64, max: u64) -> Self {
        let mut c = Self { chunks: Vec::new(), len: 0, max };
        c.grow(len);
        c
    }

    /// Who calls has set a limit to `len`.
    pub fn grow(&mut self, len: u64) {
        self.len = self.len.max(len);
        self.chunks.resize_with(self.len.div_ceil(CHUNK) as usize, Default::default);
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn clear(&mut self) {
        self.chunks.fill_with(Default::default);
    }

    /// 0 also beyond the end.
    pub fn get(&self, i: u64) -> u64 {
        self.chunks.get((i / CHUNK) as usize).map_or(0, |c| get(c, (i % CHUNK) as usize))
    }

    /// `i` is below `len`.
    pub fn set(&mut self, i: u64, n: u64) {
        let chunk = &mut self.chunks[(i / CHUNK) as usize];
        let i = (i % CHUNK) as usize;
        let need = (64 - n.leading_zeros() as usize).next_power_of_two();
        if chunk.len() < need * WORDS {
            if n == 0 {
                return;
            }
            let mut wide = vec![0; need * WORDS].into_boxed_slice();
            if !chunk.is_empty() {
                for j in 0..CHUNK as usize {
                    let bit = j * need;
                    wide[bit / 64] |= get(chunk, j) << (bit % 64);
                }
            }
            *chunk = wide;
        }
        let width = chunk.len() / WORDS;
        let bit = i * width;
        let word = &mut chunk[bit / 64];
        *word = *word & !(mask(width) << (bit % 64)) | n << (bit % 64);
    }

    /// `times` more. Returns how many of them did not fit.
    pub fn add(&mut self, i: u64, times: u64) -> u64 {
        let was = self.get(i);
        let fit = times.min(self.max - was);
        if fit > 0 {
            self.set(i, was + fit);
        }
        times - fit
    }

    /// `times` more for each of `n` in a row. `full` is told of each one where some did not fit, and how many.
    pub fn add_run(&mut self, mut i: u64, n: u64, times: u64, full: &mut dyn FnMut(u64, u64)) {
        let end = i + n;
        while i < end {
            let to = end.min((i / 64 + 1) * 64);
            let chunk = &mut self.chunks[(i / CHUNK) as usize];
            if times == 1 && chunk.is_empty() {
                *chunk = vec![0; WORDS].into_boxed_slice();
            }
            if times == 1 && chunk.len() == WORDS {
                let word = &mut chunk[(i % CHUNK / 64) as usize];
                let bits = mask((to - i) as usize) << (i % 64);
                if *word & bits == 0 {
                    *word |= bits;
                    i = to;
                    continue;
                }
            }
            for j in i..to {
                let over = self.add(j, times);
                if over > 0 {
                    full(j, over);
                }
            }
            i = to;
        }
    }

    /// The counts of the 64 clusters from `i`, which is a multiple of 64. None: all are 0.
    pub fn group(&self, i: u64) -> Option<[u64; 64]> {
        let chunk = self.chunks.get((i / CHUNK) as usize).filter(|c| !c.is_empty())?;
        let i = (i % CHUNK) as usize;
        if chunk.len() == WORDS {
            let word = chunk[i / 64];
            return (word != 0).then(|| std::array::from_fn(|j| word >> j & 1));
        }
        Some(std::array::from_fn(|j| get(chunk, i + j)))
    }

    /// The first that is used, from `i` on and below `end`.
    pub fn next(&self, mut i: u64, end: u64) -> Option<u64> {
        let end = end.min(self.len);
        while i < end {
            let chunk = &self.chunks[(i / CHUNK) as usize];
            if chunk.is_empty() {
                i = (i / CHUNK + 1) * CHUNK;
                continue;
            }
            if chunk.len() == WORDS {
                let word = chunk[(i % CHUNK / 64) as usize] >> (i % 64);
                if word != 0 {
                    return Some(i + u64::from(word.trailing_zeros())).filter(|&n| n < end);
                }
                i = (i / 64 + 1) * 64;
                continue;
            }
            if get(chunk, (i % CHUNK) as usize) != 0 {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// Takes away what both have.
    pub fn cancel(&mut self, other: &mut Self) {
        let mut at = 0;
        while let Some(i) = self.next(at, self.len.min(other.len)) {
            let (a, b) = (self.get(i), other.get(i));
            let both = a.min(b);
            if both > 0 {
                self.set(i, a - both);
                other.set(i, b - both);
            }
            at = i + 1;
        }
    }

    /// Whether all that are in `these` (which says only yes or no) are used exactly once (`once`), or none of them is.
    pub fn all_once(&self, these: &Self, once: bool) -> bool {
        these.chunks.iter().enumerate().filter(|(_, c)| !c.is_empty()).all(|(n, asked)| {
            let empty = Box::default();
            let have = self.chunks.get(n).unwrap_or(&empty);
            asked.iter().enumerate().all(|(w, &asked)| {
                let ones = match have.len() {
                    0 => 0,
                    WORDS => have[w],
                    _ if asked == 0 => 0,
                    _ => (0..64).filter(|j| get(have, w * 64 + j) == 1).fold(0, |bits, j| bits | 1 << j),
                };
                let wrong = if once { !ones } else { ones };
                asked & wrong == 0
            })
        })
    }

    /// Bytes that it takes.
    #[cfg(test)]
    pub fn memory(&self) -> usize {
        self.chunks.capacity() * size_of::<Box<[u64]>>() + self.chunks.iter().map(|c| c.len() * 8).sum::<usize>()
    }
}

/// The refcount number `i` of a block, each of `1 << order` bits.
pub(crate) fn refcount(block: &[u8], order: u32, i: usize) -> u64 {
    match order {
        0..=2 => {
            let per = 8 >> order;
            u64::from(block[i / per]) >> ((i % per) << order) & mask(1 << order)
        }
        3 => block[i].into(),
        4 => u16::from_be_bytes([block[2 * i], block[2 * i + 1]]).into(),
        5 => u32::from_be_bytes(block[4 * i..][..4].try_into().expect("four bytes")).into(),
        _ => u64::from_be_bytes(block[8 * i..][..8].try_into().expect("eight bytes")),
    }
}

/// `n` fits.
pub(crate) fn set_refcount(block: &mut [u8], order: u32, i: usize, n: u64) {
    match order {
        0..=2 => {
            let per = 8 >> order;
            let shift = (i % per) << order;
            let b = &mut block[i / per];
            *b = *b & !((mask(1 << order) as u8) << shift) | (n as u8) << shift;
        }
        3 => block[i] = n as u8,
        4 => block[2 * i..][..2].copy_from_slice(&(n as u16).to_be_bytes()),
        5 => block[4 * i..][..4].copy_from_slice(&(n as u32).to_be_bytes()),
        _ => block[8 * i..][..8].copy_from_slice(&n.to_be_bytes()),
    }
}

/// The 64 from `i`, a multiple of 64.
pub(crate) fn refcounts(block: &[u8], order: u32, i: usize) -> [u64; 64] {
    if order == 4 {
        let b: &[u8; 128] = block[2 * i..][..128].try_into().expect("64 of them");
        return std::array::from_fn(|j| u16::from_be_bytes([b[2 * j], b[2 * j + 1]]).into());
    }
    std::array::from_fn(|j| refcount(block, order, i + j))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_as_a_plain_table_does() {
        let mut x = 7u64;
        let mut dice = |n: u64| {
            x = x.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(0x1405_7b7e_f767_814f);
            (x >> 33) % n
        };
        for max in [1, 3, 15, 255, 65535, u64::MAX] {
            let len = 3 * CHUNK + 100;
            let (mut c, mut plain) = (Counts::new(len, max), vec![0u64; len as usize]);
            let (mut lost, mut plain_lost) = (0, 0);
            for _ in 0..600 {
                let at = if dice(2) == 0 { dice(300) } else { dice(len) };
                let n = dice(200).min(len - at);
                let times = if dice(3) == 0 { dice(400) + 1 } else { 1 };
                c.add_run(at, n, times, &mut |_, over| lost += over);
                for p in &mut plain[at as usize..(at + n) as usize] {
                    let fit = times.min(max - *p);
                    *p += fit;
                    plain_lost += times - fit;
                }
            }
            assert_eq!(lost, plain_lost);
            for (i, &p) in plain.iter().enumerate() {
                assert_eq!(c.get(i as u64), p);
            }
            for g in (0..len).step_by(64) {
                let group = c.group(g).unwrap_or([0; 64]);
                assert!((0..64).all(|j| group[j] == plain.get(g as usize + j).copied().unwrap_or(0)));
            }
            let mut at = 0;
            for (i, _) in plain.iter().enumerate().filter(|(_, p)| **p != 0) {
                assert_eq!(c.next(at, len), Some(i as u64));
                at = i as u64 + 1;
            }
            assert_eq!(c.next(at, len), None);
            let (mut once, mut other) = (Counts::new(len, 1), Counts::new(len, 1));
            for (i, &p) in plain.iter().enumerate() {
                let which = if p == 1 { &mut once } else { &mut other };
                which.set(i as u64, 1);
            }
            assert!(c.all_once(&once, true) && c.all_once(&other, false));
            if let Some(i) = other.next(0, len) {
                once.set(i, 1);
                assert!(!c.all_once(&once, true));
            }
        }
    }

    #[test]
    fn what_both_have_goes_away() {
        let (mut a, mut b) = (Counts::new(9000, 100), Counts::new(9000, 100));
        for (i, x, y) in [(1, 1, 1), (5, 3, 1), (4097, 2, 7), (8999, 0, 4)] {
            a.set(i, x);
            b.set(i, y);
        }
        a.cancel(&mut b);
        assert_eq!([1, 5, 4097, 8999].map(|i| (a.get(i), b.get(i))), [(0, 0), (2, 0), (0, 5), (0, 4)]);
    }

    #[test]
    fn a_tebibyte_takes_a_bit_for_each_cluster() {
        let n = 1 << 24;
        let mut c = Counts::new(n, 65535);
        c.add_run(0, n, 1, &mut |_, _| panic!("they fit"));
        assert!(c.memory() < (2 << 20) + (100 << 10), "{}", c.memory());
    }

    #[test]
    fn refcounts_of_every_width() {
        for order in 0..=6 {
            let mut block = vec![0; 512];
            let n = 4096 >> order;
            let value = |i: usize| (i as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) & mask(1 << order);
            for i in 0..n {
                set_refcount(&mut block, order, i, value(i));
            }
            assert!((0..n).all(|i| refcount(&block, order, i) == value(i)));
            for g in (0..n).step_by(64) {
                assert!(refcounts(&block, order, g).iter().enumerate().all(|(j, &v)| v == value(g + j)));
            }
        }
        // Below a byte, the first one is in its lowest bits.
        let mut block = [0; 512];
        set_refcount(&mut block, 1, 1, 3);
        assert_eq!(block[0], 0b1100);
    }
}
