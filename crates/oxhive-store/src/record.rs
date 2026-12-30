//! Format of the log records. Every size is a multiple of 128 bytes, so the next record can
//! be found again after an unreadable one.

use crate::BLOCK;

pub const HEAD: usize = 128;
const MAGIC: [u8; 4] = *b"OXS1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Start of a segment. a: key, b: 1 if compacted, c: suspicion level, d: previous segment, e: 1, as what is
    /// confirmed is also written down apart.
    Segment = 1,
    /// a: block, b: epoch, c: version. The 4 KiB follow.
    Data = 2,
    /// Like `Data`, but this replica knows it is missing the data.
    Lost = 3,
    /// a: blocks, b: promised epoch, c: its writer, d: sealed epoch, e: suspicion overcome, f: guard.
    Meta = 4,
    /// Only records how far the segment is fsynced. Apart from the log, a: number, b: segment, c: up to where.
    Mark = 5,
    /// Last record of a sealed segment.
    Seal = 6,
    /// Like `Data`, but the block is all zeros and nothing follows.
    Zero = 7,
    /// a: first segment still in use. Everything older was copied further on.
    Tail = 8,
}

impl Kind {
    fn from(b: u8) -> Option<Self> {
        [Self::Segment, Self::Data, Self::Lost, Self::Meta, Self::Mark, Self::Seal, Self::Zero, Self::Tail].into_iter().find(|k| *k as u8 == b)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Record {
    pub kind: Kind,
    pub vol: u64,
    /// Fields a, b, c, d, e and f, depending on the kind.
    pub f: [u64; 6],
    /// How far this segment was fsynced when the record was written.
    pub synced: u64,
    pub off: u64,
    pub seg: u64,
}

impl Record {
    pub fn size(&self) -> u64 {
        (HEAD + self.payload_len()) as u64
    }

    pub fn payload_len(&self) -> usize {
        if self.kind == Kind::Data { BLOCK } else { 0 }
    }

    pub fn encode(&self, salt: u64, payload: &[u8], out: &mut Vec<u8>) {
        self.encode_with(salt, payload, sum(salt, payload), out);
    }

    /// With the sum of its payload, for whoever has it already.
    pub fn encode_with(&self, salt: u64, payload: &[u8], of_payload: [u8; 16], out: &mut Vec<u8>) {
        assert_eq!(payload.len(), self.payload_len());
        let mut h = [0; HEAD];
        h[..4].copy_from_slice(&MAGIC);
        h[4] = self.kind as u8;
        let fields = [self.vol, self.f[0], self.f[1], self.f[2], self.f[3], self.f[4], self.synced, self.off, self.seg, self.f[5]];
        for (i, v) in fields.iter().enumerate() {
            h[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
        }
        h[96..112].copy_from_slice(&of_payload);
        let s = sum(self.head_salt(salt), &h[..112]);
        h[112..].copy_from_slice(&s);
        out.extend_from_slice(&h);
        out.extend_from_slice(payload);
    }

    /// `None` unless it is an intact header for this offset of this segment.
    pub fn decode(h: &[u8], salt: u64, seg: u64, off: u64) -> Option<Self> {
        let h: &[u8; HEAD] = h.try_into().ok()?;
        if h[..4] != MAGIC {
            return None;
        }
        let kind = Kind::from(h[4])?;
        let v = |i: usize| u64::from_le_bytes(h[8 + i * 8..16 + i * 8].try_into().expect("8 bytes"));
        let r = Self { kind, vol: v(0), f: [v(1), v(2), v(3), v(4), v(5), v(9)], synced: v(6), off: v(7), seg: v(8) };
        let ok = r.off == off && r.seg == seg && (kind == Kind::Segment) == (off == 0) && h[112..] == sum(r.head_salt(salt), &h[..112]);
        ok.then_some(r)
    }

    pub fn payload_ok(h: &[u8], salt: u64, payload: &[u8]) -> bool {
        Self::payload_is(h, sum(salt, payload))
    }

    /// Whether the header is of a payload with this sum.
    pub fn payload_is(h: &[u8], of_payload: [u8; 16]) -> bool {
        h[96..112] == of_payload
    }

    /// The first header holds the key, so it cannot depend on it.
    fn head_salt(&self, salt: u64) -> u64 {
        if self.kind == Kind::Segment { 0 } else { salt }
    }
}

fn sum(salt: u64, data: &[u8]) -> [u8; 16] {
    let mut key = [0; 32];
    key[..8].copy_from_slice(&salt.to_le_bytes());
    blake3::keyed_hash(&key, data).as_bytes()[..16].try_into().expect("16 bytes")
}

/// The sum of each block, the same that `sum` gives. BLAKE3 cuts what it is given in pieces of 1 KiB, and the processor can do 8 or 16
/// of them side by side, but a block only has 4. So here the first pieces of several blocks go together, then the second ones, and so on.
pub fn sums(salt: u64, blocks: &[&[u8; BLOCK]]) -> Vec<[u8; 16]> {
    let mut out = Vec::with_capacity(blocks.len());
    let mut left = blocks;
    for side in [16, 8] {
        while let Some((some, rest)) = left.split_at_checked(side) {
            side_by_side(salt, some, &mut out);
            left = rest;
        }
    }
    out.extend(left.iter().map(|b| sum(salt, &b[..])));
    out
}

/// Up to `SIDE` of them.
fn side_by_side(salt: u64, blocks: &[&[u8; BLOCK]], out: &mut Vec<[u8; 16]>) {
    use blake3::IncrementCounter::No;
    const SIDE: usize = 16;
    const PIECE: usize = 1024;
    const PIECES: usize = BLOCK / PIECE;
    // As BLAKE3 calls them: the first and the last part of a piece, two that are joined, the last join, and that there is a key.
    let (start, end, parent, root, keyed) = (1, 2, 4, 8, 16);
    let platform = blake3::platform::Platform::detect();
    let key = [salt as u32, (salt >> 32) as u32, 0, 0, 0, 0, 0, 0];
    let n = blocks.len();
    // What came of each piece of each block, in order.
    let mut parts = [[[0; 32]; PIECES]; SIDE];
    let mut done = [0; 2 * SIDE * 32];
    for piece in 0..PIECES {
        let mut all = [&[0; PIECE]; SIDE];
        for (a, b) in all.iter_mut().zip(blocks) {
            *a = b[piece * PIECE..][..PIECE].try_into().expect("a piece");
        }
        platform.hash_many(&all[..n], &key, piece as u64, No, keyed, start, end, &mut done);
        for (p, d) in parts.iter_mut().zip(done.as_chunks().0).take(n) {
            p[piece] = *d;
        }
    }
    let mut pairs = [&[0; 64]; 2 * SIDE];
    for (p, two) in pairs.iter_mut().zip(parts[..n].as_flattened().as_chunks::<2>().0) {
        *p = two.as_flattened().try_into().expect("64 bytes");
    }
    platform.hash_many(&pairs[..2 * n], &key, 0, No, keyed | parent, 0, 0, &mut done);
    let halves = done;
    let mut last = [&[0; 64]; SIDE];
    for (l, two) in last.iter_mut().zip(halves.as_chunks().0).take(n) {
        *l = two;
    }
    platform.hash_many(&last[..n], &key, 0, No, keyed | parent | root, 0, 0, &mut done);
    out.extend(done.as_chunks::<32>().0.iter().take(n).map(|d| *d.first_chunk().expect("16 bytes")));
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sums` uses a part of BLAKE3 that its authors may change, so each number of blocks is compared with what BLAKE3 says.
    #[test]
    fn side_by_side_is_the_same_as_one_by_one() {
        let data: Vec<[u8; BLOCK]> = (0..41u64).map(|b| std::array::from_fn(|i| (b * 31 + i as u64 * 7 + (i as u64 >> 8) * 13) as u8)).collect();
        for salt in [0, 1, 0x0123_4567_89ab_cdef, u64::MAX] {
            for n in 0..=data.len() {
                let some: Vec<&[u8; BLOCK]> = data[..n].iter().collect();
                assert_eq!(sums(salt, &some), some.iter().map(|b| sum(salt, &b[..])).collect::<Vec<_>>(), "{n} blocks");
            }
        }
    }

    /// Only measures: what checking blocks takes, one by one and side by side.
    #[test]
    #[ignore = "only measures"]
    fn what_checking_costs() {
        let data: Vec<[u8; BLOCK]> = (0..256).map(|i| [i as u8; BLOCK]).collect();
        let all: Vec<&[u8; BLOCK]> = data.iter().collect();
        println!("{:?}", blake3::platform::Platform::detect());
        for round in 0..8 {
            for (what, n) in [("one by one", 0), ("8 at once", 8), ("16 at once", 16), ("64 at once", 64)] {
                let t = std::time::Instant::now();
                for _ in 0..1000 {
                    if n == 0 {
                        all.iter().for_each(|b| _ = std::hint::black_box(sum(7, &b[..])));
                    } else {
                        all.chunks(n).for_each(|c| _ = std::hint::black_box(sums(7, c)));
                    }
                }
                println!("round {round}, {what}: {:.0} MiB each second", 1000.0 / t.elapsed().as_secs_f64());
            }
        }
    }
}
