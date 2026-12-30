// Own
//! The memory of a transfer.

/// Drives that are read around the memory of the system want it aligned like this.
const ALIGNED: usize = 4096;
const MISALIGNED: usize = 16;

/// Bytes that begin at an aligned address, or a little after one if that is what is to be tried.
pub struct Buffer {
    whole: Vec<u8>,
    from: usize,
    len: usize,
}

impl Buffer {
    /// With zeros, which cost nothing until they are touched.
    pub fn new(len: usize, misaligned: bool) -> Self {
        let whole = vec![0; len + ALIGNED + MISALIGNED];
        // It is larger than any alignment only if the address cannot be told, and then any place is as good.
        let aligned = Some(whole.as_ptr().align_offset(ALIGNED)).filter(|&at| at < ALIGNED).unwrap_or(0);
        let from = aligned + if misaligned { MISALIGNED } else { 0 };
        Self { whole, from, len }
    }

    pub fn filled(len: usize, misaligned: bool, with: u8) -> Self {
        let mut new = Self::new(len, misaligned);
        if with != 0 {
            new.bytes().fill(with);
        }
        new
    }

    /// `with` again and again until it is full.
    pub fn repeated(len: usize, misaligned: bool, with: &[u8]) -> Self {
        let mut new = Self::new(len, misaligned);
        if !with.is_empty() {
            for piece in new.bytes().chunks_mut(with.len()) {
                piece.copy_from_slice(&with[..piece.len()]);
            }
        }
        new
    }

    pub fn bytes(&mut self) -> &mut [u8] {
        &mut self.whole[self.from..self.from + self.len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn where_it_begins() {
        for len in [0, 1, 511, 70000] {
            for (misaligned, rest) in [(false, 0), (true, 16)] {
                let mut b = Buffer::filled(len, misaligned, 7);
                assert_eq!(b.bytes().as_ptr() as usize % ALIGNED, rest);
                assert_eq!(b.bytes(), vec![7; len]);
            }
        }
        assert_eq!(Buffer::repeated(7, false, b"abc").bytes(), b"abcabca");
        assert_eq!(Buffer::repeated(2, false, b"abc").bytes(), b"ab");
    }
}
