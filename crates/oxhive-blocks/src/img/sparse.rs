// From: qemu-img.c
// Copyright (c) 2003-2008 Fabrice Bellard
//! Which part of what was read is worth writing.

pub const SECTOR: usize = 512;

/// Four lines of the cache at a time, so that the compiler can do them together. Most data shows itself in the first bytes.
#[inline(always)]
fn zero(bytes: &[u8]) -> bool {
    if bytes.first_chunk::<16>().is_some_and(|b| u128::from_ne_bytes(*b) != 0) {
        return false;
    }
    let (parts, rest) = bytes.as_chunks::<256>();
    parts.iter().all(|p| p.iter().fold(0, |a, b| a | b) == 0) && rest.iter().all(|&b| b == 0)
}

/// How many sectors from the first one are as it is, zeros or not.
#[inline(always)]
fn alike(buf: &[u8]) -> (bool, usize) {
    let sectors = buf.as_chunks::<SECTOR>().0;
    let first = zero(&sectors[0]);
    (first, sectors.iter().position(|s| zero(s) != first).unwrap_or(sectors.len()))
}

#[cfg(target_arch = "x86_64")]
mod wide {
    #[target_feature(enable = "avx2")]
    pub fn zero(bytes: &[u8]) -> bool {
        super::zero(bytes)
    }

    #[target_feature(enable = "avx2")]
    pub fn alike(buf: &[u8]) -> (bool, usize) {
        super::alike(buf)
    }
}

pub fn is_zero(bytes: &[u8]) -> bool {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has it.
        return unsafe { wide::zero(bytes) };
    }
    zero(bytes)
}

/// The same as `alike`, with what this processor has.
fn stretch(buf: &[u8]) -> (bool, usize) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: the processor has it.
        return unsafe { wide::alike(buf) };
    }
    alike(buf)
}

/// Whether the first sector has something, and for how many it goes on. The end is moved to a multiple of `alignment` where that saves reading
/// before writing.
fn same(buf: &[u8], sector: u64, alignment: usize) -> (bool, usize) {
    let n = buf.len() / SECTOR;
    let (mut zero, mut i) = stretch(buf);
    if i == n {
        return (!zero, i);
    }
    let tail = ((sector + i as u64) % alignment as u64) as usize;
    if tail != 0 {
        // The sector after it has data, and will write this tail again anyway.
        if zero && i <= tail {
            zero = false;
        }
        if zero {
            i -= tail;
        } else {
            i = (i + alignment - tail).min(n);
        }
    }
    (!zero, i)
}

/// The same, where fewer than `least` sectors of zeros in the middle do not cut a stretch of data. `buf` is not empty, and is of whole sectors.
pub fn worth(mut buf: &[u8], least: usize, mut sector: u64, alignment: usize) -> (bool, usize) {
    let least = least.min(buf.len() / SECTOR);
    let (data, mut used) = same(buf, sector, alignment);
    if !data {
        return (false, used);
    }
    let mut checked = used;
    let mut last = used;
    loop {
        buf = &buf[last * SECTOR..];
        sector += last as u64;
        if buf.is_empty() {
            break;
        }
        let (data, n) = same(buf, sector, alignment);
        checked += n;
        last = n;
        if data {
            used = checked;
        } else if n >= least {
            break;
        }
    }
    (true, used)
}

/// The first sector that has something, as offset in bytes.
pub fn first_data(buf: &[u8]) -> Option<usize> {
    buf.chunks(SECTOR).position(|s| !is_zero(s)).map(|i| i * SECTOR)
}

/// Whether the first pieces differ, and for how many bytes the answer is the same.
pub fn differ(a: &[u8], b: &[u8], piece: usize) -> (bool, usize) {
    let mut both = a.chunks(piece).zip(b.chunks(piece));
    let Some((x, y)) = both.next() else { return (false, 0) };
    let first = x != y;
    let more: usize = both.take_while(|(x, y)| (x != y) == first).map(|(x, _)| x.len()).sum();
    (first, x.len() + more)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One letter for each sector.
    fn disk(text: &str) -> Vec<u8> {
        text.bytes().flat_map(|c| [if c == b'.' { 0 } else { c }; SECTOR]).collect()
    }

    #[test]
    fn zeros() {
        let mut v = vec![0; 1000];
        assert!(is_zero(&v) && is_zero(&[]) && zero(&v));
        for at in [0, 255, 256, 767, 768, 999] {
            v[at] = 1;
            assert!(!is_zero(&v) && !zero(&v), "{at}");
            v[at] = 0;
        }
    }

    /// What the processor has and what the compiler does without it say the same.
    #[test]
    fn both_ways_are_one() {
        for (from, to) in [(0, 1), (511, 1), (512, 1), (1300, 900), (0, 0), (4095, 1)] {
            let mut v = vec![0; 8 * SECTOR];
            v[from..from + to].fill(3);
            for at in 0..8 {
                assert_eq!(stretch(&v[at * SECTOR..]), alike(&v[at * SECTOR..]), "{from} {to} {at}");
            }
        }
    }

    #[test]
    fn stretches() {
        assert_eq!(worth(&disk("...."), 8, 0, 1), (false, 4));
        assert_eq!(worth(&disk("..aa"), 8, 0, 1), (false, 2));
        assert_eq!(worth(&disk("a..b...."), 4, 0, 1), (true, 4));
        assert_eq!(worth(&disk("a..b"), 2, 0, 1), (true, 1));
        // Up to a multiple of 4, also when it begins in the middle of one.
        assert_eq!(worth(&disk("a.........a"), 4, 0, 4), (true, 4));
        assert_eq!(worth(&disk("a........."), 4, 3, 4), (true, 1));
        assert_eq!(worth(&disk(".....a"), 4, 0, 4), (false, 4));
        assert_eq!(worth(&disk("..a....."), 4, 0, 4), (true, 4));
    }

    #[test]
    fn differences() {
        assert_eq!(differ(&disk("aabb"), &disk("aacc"), SECTOR), (false, 1024));
        assert_eq!(differ(&disk("bbaa"), &disk("ccaa"), SECTOR), (true, 1024));
        assert_eq!(differ(b"ab", b"ab", SECTOR), (false, 2));
        assert_eq!(first_data(&disk("..a")), Some(1024));
        assert_eq!(first_data(&disk("..")), None);
    }
}
