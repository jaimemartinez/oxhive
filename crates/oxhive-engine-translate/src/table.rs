// Own
//! Reads instructions of a fixed size from a table: each line has the bits that have to be so, and who does it.
//!
//! A pattern is written as the manuals do: `0` and `1` are those bits, a letter is a bit of something with a name, `.` and spaces are only to see it better, and `x` is a bit that is not looked at.

/// A line: its pattern, and what is done with it.
#[derive(Clone, Copy)]
pub struct Row<T: Copy> {
    pub mask: u32,
    pub value: u32,
    pub what: T,
}

const fn bits(pattern: &str, ones: bool) -> u32 {
    let p = pattern.as_bytes();
    let (mut i, mut n, mut out) = (0, 0, 0u32);
    while i < p.len() {
        let c = p[i];
        i += 1;
        if c == b' ' || c == b'.' || c == b'_' {
            continue;
        }
        n += 1;
        out = out << 1 | (c == b'1' || (!ones && c == b'0')) as u32;
    }
    assert!(n == 32, "a pattern has 32 bits");
    out
}

pub const fn row<T: Copy>(pattern: &str, what: T) -> Row<T> {
    Row { mask: bits(pattern, false), value: bits(pattern, true), what }
}

/// The lines, with a list of the few that each group of instructions may be. The first one that fits is the one.
pub struct Table<T: Copy + 'static> {
    rows: &'static [Row<T>],
    /// By eleven bits, from 21 up, those that say most in the architectures of 32 bits: where its list begins.
    starts: Vec<u32>,
    lists: Vec<u16>,
}

const LOW: u32 = 21;

impl<T: Copy> Table<T> {
    pub fn new(rows: &'static [Row<T>]) -> Table<T> {
        let (mut starts, mut lists) = (Vec::with_capacity(2049), Vec::new());
        for top in 0..1u32 << (32 - LOW) {
            starts.push(lists.len() as u32);
            for (i, r) in rows.iter().enumerate() {
                if (top << LOW ^ r.value) & r.mask >> LOW << LOW == 0 {
                    lists.push(i as u16);
                }
            }
        }
        starts.push(lists.len() as u32);
        Table { rows, starts, lists }
    }

    pub fn find(&self, code: u32) -> Option<T> {
        let top = (code >> LOW) as usize;
        self.lists[self.starts[top] as usize..self.starts[top + 1] as usize].iter().map(|i| &self.rows[*i as usize]).find(|r| code & r.mask == r.value).map(|r| r.what)
    }

    /// Two lines that could be the same instruction, when neither is a case of the other: a fault of the table.
    pub fn quarrels(&self) -> Option<(usize, usize)> {
        for (i, a) in self.rows.iter().enumerate() {
            for (j, b) in self.rows.iter().enumerate().skip(i + 1) {
                if (a.value ^ b.value) & a.mask & b.mask == 0 && a.mask & b.mask != b.mask {
                    return Some((i, j));
                }
            }
        }
        None
    }
}

/// `len` bits from `at`.
pub const fn field(code: u32, at: u32, len: u32) -> u32 {
    code >> at & ((1 << len) - 1)
}

/// The same, with sign.
pub const fn field_s(code: u32, at: u32, len: u32) -> i64 {
    ((code << (32 - at - len)) as i32 >> (32 - len)) as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_that_fits() {
        static ROWS: [Row<u8>; 3] = [row("0001 0000 0000 0000 0000 0000 0000 0000", 1), row("0001 xxxx xxxx xxxx xxxx xxxx xxxx xxxx", 2), row("sf10 rrrr rrrr rrrr rrrr rrrr rrrr rrr1", 3)];
        let t = Table::new(&ROWS);
        assert_eq!(t.find(0x1000_0000), Some(1));
        assert_eq!(t.find(0x1000_0001), Some(2));
        assert_eq!(t.find(0xe000_0001), Some(3));
        assert_eq!(t.find(0xe000_0000), None);
        assert_eq!(t.quarrels(), None);
        assert_eq!(field_s(0x0000_01f0, 4, 5), -1);
        assert_eq!(field(0x0000_01f0, 4, 4), 15);
    }
}
