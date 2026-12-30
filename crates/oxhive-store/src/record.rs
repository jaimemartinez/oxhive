//! Format of the log records. Every size is a multiple of 128 bytes, so the next record can
//! be found again after an unreadable one.

use crate::BLOCK;

pub const HEAD: usize = 128;
const MAGIC: [u8; 4] = *b"OXS1";
/// Of the folder, as the start of each segment says it. A later version that writes what this one would not read has to say a higher
/// one there, and to leave that header as it is: that is how this one knows, and touches nothing.
pub const FORMAT: u64 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Start of a segment. a: key, b: 1 if compacted, c: suspicion level, d: previous segment, e: 1, as what is
    /// confirmed is also written down apart, f: the format, or 0 if it is the first one.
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
        assert_eq!(payload.len(), self.payload_len());
        let mut h = [0; HEAD];
        h[..4].copy_from_slice(&MAGIC);
        h[4] = self.kind as u8;
        let fields = [self.vol, self.f[0], self.f[1], self.f[2], self.f[3], self.f[4], self.synced, self.off, self.seg, self.f[5]];
        for (i, v) in fields.iter().enumerate() {
            h[8 + i * 8..16 + i * 8].copy_from_slice(&v.to_le_bytes());
        }
        h[96..112].copy_from_slice(&sum(salt, payload));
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
        h[96..112] == sum(salt, payload)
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
