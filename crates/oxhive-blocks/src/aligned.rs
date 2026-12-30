// Own
//! Memory that begins where a drive wants it: what is read or written past the memory of the system has to, or it is copied once more.

use std::ops::{Deref, DerefMut};

/// No drive asks for more than a page.
pub const PAGE: usize = 4096;

#[derive(Default)]
pub struct Room {
    bytes: Vec<u8>,
    from: usize,
    len: usize,
}

impl Room {
    /// Zeros. `align` is a power of two.
    pub fn new(len: usize, align: usize) -> Self {
        let bytes = vec![0; len + align];
        let from = (align - bytes.as_ptr() as usize % align) % align;
        Self { bytes, from, len }
    }
}

impl Room {
    /// For any drive, with all its bytes like that.
    pub fn filled(len: usize, with: u8) -> Self {
        let mut r = Self::new(len, PAGE);
        r.fill(with);
        r
    }
}

impl Deref for Room {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[self.from..self.from + self.len]
    }
}

impl DerefMut for Room {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes[self.from..self.from + self.len]
    }
}

#[test]
fn it_begins_where_it_is_asked() {
    for align in [1, 512, PAGE] {
        for len in [0, 1, 5000, 3 << 20] {
            let r = Room::new(len, align);
            assert!(r.len() == len && (r.is_empty() || (r.as_ptr() as usize).is_multiple_of(align)));
        }
    }
    assert!(Room::default().is_empty());
}
