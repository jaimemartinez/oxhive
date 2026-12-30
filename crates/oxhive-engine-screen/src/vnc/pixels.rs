// Public: RFC 6143, 7.4 and 7.7.5; "The RFB Protocol" of the community, the encoding Tight
//! The points as each client wants them.

/// How a client wants its points. Only [`PixelFormat::of`] makes one, so its numbers fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PixelFormat {
    bytes: u8,
    depth: u8,
    big: bool,
    max: [u32; 3],
    shift: [u8; 3],
}

/// What it asks for is not in the protocol, or is not done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct BadFormat;

impl PixelFormat {
    /// That of the pictures: 0x00RRGGBB, the lowest byte first.
    pub const OURS: PixelFormat = PixelFormat { bytes: 4, depth: 24, big: false, max: [255; 3], shift: [16, 8, 0] };
    /// For whom wants a table of colours: the three first bits are red, the three next green and the two last blue.
    pub const TABLE: PixelFormat = PixelFormat { bytes: 1, depth: 8, big: false, max: [7, 7, 3], shift: [0, 3, 6] };

    /// From the 16 bytes of a message.
    pub fn of(b: &[u8; 16]) -> Result<PixelFormat, BadFormat> {
        if b[3] == 0 {
            return Ok(PixelFormat::TABLE);
        }
        let max = [4, 6, 8].map(|n| u32::from(u16::from_be_bytes([b[n], b[n + 1]])));
        let shift = [b[10], b[11], b[12]];
        if !matches!(b[0], 8 | 16 | 32) || max.iter().any(|m| *m > 255) || shift.iter().any(|s| *s >= b[0]) {
            return Err(BadFormat);
        }
        Ok(PixelFormat { bytes: b[0] / 8, depth: b[1], big: b[2] != 0, max, shift })
    }
    pub fn to_bytes(self) -> [u8; 16] {
        let max = self.max.map(|m| m as u8);
        [self.bytes * 8, self.depth, self.big.into(), 1, 0, max[0], 0, max[1], 0, max[2], self.shift[0], self.shift[1], self.shift[2], 0, 0, 0]
    }
    pub fn bytes(self) -> usize {
        self.bytes.into()
    }
    /// The number that a point is for it.
    pub fn value(self, point: u32) -> u32 {
        if self.max == [255; 3] && self.shift == [16, 8, 0] {
            return point & 0xff_ffff;
        }
        let one = |n: usize, from: u32| (((point >> from & 0xff) * (self.max[n] + 1)) >> 8) << self.shift[n];
        one(0, 16) | one(1, 8) | one(2, 0)
    }
    /// The colour that a value is, of 16 bits each part.
    pub fn colour(self, n: u32) -> [u16; 3] {
        [0, 1, 2].map(|c| ((n >> self.shift[c] & self.max[c]) * 0xffff / self.max[c].max(1)) as u16)
    }
    /// A value in all its bytes.
    pub fn put(self, value: u32, out: &mut Vec<u8>) {
        self.some(value, self.bytes(), out);
    }
    /// The last bytes of a value, in its order.
    fn some(self, value: u32, n: usize, out: &mut Vec<u8>) {
        if self.big { out.extend_from_slice(&value.to_be_bytes()[4 - n..]) } else { out.extend_from_slice(&value.to_le_bytes()[..n]) }
    }
    /// If one of its four bytes does not matter (CPIXEL of ZRLE), how much the value has to be moved for the other three to be the last ones.
    fn short(self) -> Option<u32> {
        let all = (0..3).fold(0, |all, n| all | self.max[n] << self.shift[n]);
        match () {
            () if self.bytes != 4 || self.depth > 24 => None,
            () if all >> 24 == 0 => Some(0),
            () if all & 0xff == 0 => Some(8),
            () => None,
        }
    }
    pub fn compact_bytes(self) -> usize {
        if self.short().is_some() { 3 } else { self.bytes() }
    }
    pub fn put_compact(self, value: u32, out: &mut Vec<u8>) {
        match self.short() {
            Some(by) => self.some(value >> by, 3, out),
            None => self.put(value, out),
        }
    }
    /// Whether Tight sends red, green and blue, a byte each.
    fn is_plain(self) -> bool {
        self.bytes == 4 && self.depth == 24 && self.max == [255; 3]
    }
    pub fn tight_bytes(self) -> usize {
        if self.is_plain() { 3 } else { self.bytes() }
    }
    pub fn put_tight(self, value: u32, out: &mut Vec<u8>) {
        if self.is_plain() { out.extend(self.shift.map(|s| (value >> s) as u8)) } else { self.put(value, out) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(bits: u8, depth: u8, big: u8, max: [u8; 3], shift: [u8; 3]) -> Result<PixelFormat, BadFormat> {
        PixelFormat::of(&[bits, depth, big, 1, 0, max[0], 0, max[1], 0, max[2], shift[0], shift[1], shift[2], 0, 0, 0])
    }
    fn bytes(f: PixelFormat, how: fn(PixelFormat, u32, &mut Vec<u8>), point: u32) -> Vec<u8> {
        let mut out = Vec::new();
        how(f, f.value(point), &mut out);
        out
    }

    #[test]
    fn the_points_of_each_one() {
        assert_eq!(PixelFormat::of(&PixelFormat::OURS.to_bytes()), Ok(PixelFormat::OURS));
        assert_eq!(bytes(PixelFormat::OURS, PixelFormat::put, 0x0a0b0c), [12, 11, 10, 0]);
        assert_eq!(bytes(PixelFormat::OURS, PixelFormat::put_compact, 0x0a0b0c), [12, 11, 10]);
        assert_eq!(bytes(PixelFormat::OURS, PixelFormat::put_tight, 0x0a0b0c), [10, 11, 12]);
        let high = of(32, 24, 1, [255; 3], [8, 16, 24]).unwrap();
        assert_eq!(bytes(high, PixelFormat::put, 0x0a0b0c), [12, 11, 10, 0]);
        assert_eq!(bytes(high, PixelFormat::put_compact, 0x0a0b0c), [12, 11, 10]);
        assert_eq!(bytes(of(32, 32, 0, [255; 3], [16, 8, 0]).unwrap(), PixelFormat::put_compact, 1).len(), 4, "with a depth of 32 all of them are sent");
        let of_16 = of(16, 16, 0, [31, 63, 31], [11, 5, 0]).unwrap();
        assert_eq!(bytes(of_16, PixelFormat::put_tight, 0xff00ff), [0x1f, 0xf8]);
        assert_eq!(PixelFormat::TABLE.value(0xffffff), 0xff);
        assert_eq!(PixelFormat::TABLE.colour(0x07), [0xffff, 0, 0]);
        // A greatest one that is not all ones is never passed.
        assert_eq!(of(8, 8, 0, [5, 0, 1], [0, 3, 7]).unwrap().value(0xffffff), 5 | 0x80);
        for bad in [of(24, 24, 0, [255; 3], [16, 8, 0]), of(8, 8, 0, [7; 3], [0, 3, 8]), PixelFormat::of(&[32, 24, 0, 1, 1, 0, 0, 1, 0, 1, 0, 0, 0, 0, 0, 0])] {
            assert_eq!(bad, Err(BadFormat));
        }
    }
}
