// Spec: docs/engine-specs/s390x-virtio-ccw.md
// Public: z/Architecture Principles of Operation (SA22-7832), chapter 15
//! A channel program: words of 8 bytes, each one with an order, how much it moves and where. All that is read of the guest is looked at here before anybody uses it.
use crate::words::{ccw, orb};
use oxhive_engine_base::Memory;

/// Why an order was not done.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Bad {
    /// Program check: an address, a code or a length that cannot be.
    Program,
    /// The device refuses it (unit check), with this first byte of sense.
    Refused(u8),
}

/// How the program is written, as the order that started it says.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Form(pub u32);

impl Form {
    fn one(self) -> bool {
        self.0 & orb::FORM_1 != 0
    }
    /// The highest address of a word and of its data.
    fn most(self) -> u32 {
        if self.one() { 0x7fff_ffff } else { 0x00ff_ffff }
    }
    pub fn may_suspend(self) -> bool {
        self.0 & orb::SUSPENDS != 0
    }
}

/// One of its words.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Word {
    pub code: u8,
    pub marks: u8,
    pub count: u16,
    pub at: u32,
}
/// The code of the jump, in its low half.
const JUMP: u8 = 8;

impl Word {
    /// The one at `at`, if there can be one there.
    pub fn read(memory: &Memory, form: Form, at: u32) -> Result<Word, Bad> {
        if !at.is_multiple_of(8) || at > form.most() {
            return Err(Bad::Program);
        }
        let mut b = [0; 8];
        memory.read(at.into(), &mut b).map_err(|_| Bad::Program)?;
        let two = |n: usize| u16::from_be_bytes([b[n], b[n + 1]]);
        let word = if form.one() {
            Word { code: b[0], marks: b[1], count: two(2), at: u32::from_be_bytes([b[4], b[5], b[6], b[7]]) }
        } else {
            Word { code: b[0], marks: b[4], count: two(6), at: u32::from_be_bytes([0, b[1], b[2], b[3]]) }
        };
        if word.jumps() {
            // In form 1 there is nothing else in it.
            let clean = !form.one() || word.code == JUMP && word.marks == 0 && word.count == 0;
            return if clean && word.at.is_multiple_of(8) && word.at <= form.most() { Ok(word) } else { Err(Bad::Program) };
        }
        if word.code & 0xf == 0 || word.count == 0 && !form.one() || word.at > form.most() || word.marks & ccw::PIECES != 0 {
            return Err(Bad::Program);
        }
        Ok(word)
    }
    pub fn jumps(self) -> bool {
        self.code & 0xf == JUMP
    }
    pub fn has(self, mark: u8) -> bool {
        self.marks & mark != 0
    }
}

/// The most pieces of the data of one order. The longest list of addresses of a word has 33.
pub const MOST: usize = 4096;

/// The data of an order: the pieces of the memory where it is, that are taken or given from the first byte on.
#[derive(Default)]
pub struct Data {
    pieces: Vec<Piece>,
    /// What was moved so far.
    done: u32,
    any_length: bool,
}
#[derive(Clone, Copy)]
struct Piece {
    at: u64,
    len: u32,
    /// Nothing is written there.
    skip: bool,
}

impl Data {
    /// The memory that this word speaks of comes after what there was.
    pub fn add(&mut self, memory: &Memory, form: Form, word: Word) -> Result<(), Bad> {
        self.any_length = word.has(ccw::ANY_LENGTH);
        let skip = word.has(ccw::SKIP);
        let mut left = u32::from(word.count);
        if left == 0 {
            return Ok(());
        }
        if !word.has(ccw::LIST) {
            let end = word.at.checked_add(left - 1).ok_or(Bad::Program)?;
            if end > form.most() {
                return Err(Bad::Program);
            }
            return self.piece(memory, Piece { at: word.at.into(), len: left, skip });
        }
        // A list of addresses, each one of a block; only the first one may be inside of its block.
        let long = form.0 & orb::LONG_LIST != 0;
        let (each, block) = match (long, form.0 & orb::SMALL_BLOCKS != 0) {
            (false, _) => (4, 2048),
            (true, small) => (8, if small { 2048 } else { 4096u64 }),
        };
        if !word.at.is_multiple_of(each) {
            return Err(Bad::Program);
        }
        let mut entry = u64::from(word.at);
        while left > 0 {
            if entry > form.most().into() {
                return Err(Bad::Program);
            }
            let mut b = [0; 8];
            memory.read(entry, &mut b[8 - each as usize..]).map_err(|_| Bad::Program)?;
            let at = u64::from_be_bytes(b);
            let first = entry == u64::from(word.at);
            if !long && at > 0x7fff_ffff || !first && !at.is_multiple_of(block) {
                return Err(Bad::Program);
            }
            let len = left.min((block - at % block) as u32);
            self.piece(memory, Piece { at, len, skip })?;
            left -= len;
            entry += u64::from(each);
        }
        Ok(())
    }
    fn piece(&mut self, memory: &Memory, p: Piece) -> Result<(), Bad> {
        // Where there is no memory, whatever is done with it, it is wrong.
        if !p.skip && !memory.inside(p.at, p.len.into(), false) {
            return Err(Bad::Program);
        }
        // A chain of data has no limit in the book, and here it needs one: what it says is held at once.
        if self.pieces.len() == MOST {
            return Err(Bad::Program);
        }
        self.pieces.push(p);
        Ok(())
    }

    /// How many bytes there are in all.
    /// The bytes that are not to be moved count too.
    pub fn len(&self) -> u32 {
        self.pieces.iter().map(|p| p.len).sum()
    }
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }
    /// What was not moved.
    pub fn left(&self) -> u32 {
        self.len() - self.done
    }
    /// It says that an order which moves `len` bytes can go on: there is room for all of them, and there is no more, or the program does not mind.
    pub fn needs(&self, len: u32) -> Result<(), Bad> {
        if self.len() == len || self.any_length && self.len() > len { Ok(()) } else { Err(Bad::Program) }
    }
    /// The same of one that can do with less: gives how many of them.
    pub fn up_to(&self, len: u32) -> Result<u32, Bad> {
        if self.len() == len || self.any_length { Ok(len.min(self.len())) } else { Err(Bad::Program) }
    }

    /// The pieces that come next, for `len` bytes, one for each time that `each` is called with what it is of the whole.
    fn next(&mut self, len: usize, mut each: impl FnMut(Piece, std::ops::Range<usize>) -> Result<(), Bad>) -> Result<(), Bad> {
        if len as u64 > self.left().into() {
            return Err(Bad::Program);
        }
        let (mut before, mut from) = (self.done, 0);
        for p in &self.pieces {
            if before >= p.len {
                before -= p.len;
                continue;
            }
            let n = ((p.len - before) as usize).min(len - from);
            if n == 0 {
                break;
            }
            each(Piece { at: p.at + u64::from(before), len: n as u32, skip: p.skip }, from..from + n)?;
            before = 0;
            from += n;
        }
        self.done += len as u32;
        Ok(())
    }
    /// The next bytes that the guest gives.
    pub fn take(&mut self, m: &Memory, out: &mut [u8]) -> Result<(), Bad> {
        self.next(out.len(), |p, part| m.read(p.at, &mut out[part]).map_err(|_| Bad::Program))
    }
    /// The next ones for the guest.
    pub fn give(&mut self, m: &Memory, bytes: &[u8]) -> Result<(), Bad> {
        self.next(bytes.len(), |p, part| if p.skip { Ok(()) } else { m.write(p.at, &bytes[part]).map_err(|_| Bad::Program) })
    }
    /// From the first one again, for an order that reads what it then writes.
    pub fn back(&mut self) {
        self.done = 0;
    }
    /// Those of an array.
    pub fn array<const N: usize>(&mut self, m: &Memory) -> Result<[u8; N], Bad> {
        let mut b = [0; N];
        self.take(m, &mut b)?;
        Ok(b)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::Part;

    const ONE: Form = Form(orb::FORM_1);
    const ZERO: Form = Form(0);
    fn memory() -> Memory {
        Memory::new(vec![Part { start: 0, len: 1 << 20, file: None, read_only: false }]).unwrap()
    }
    fn word(marks: u8, count: u16, at: u32) -> Word {
        Word { code: 1, marks, count, at }
    }

    #[test]
    fn the_two_forms() {
        let m = memory();
        m.write(0x1000, &[0x13, 0x20, 0x12, 0x34, 0x7f, 1, 2, 3]).unwrap();
        assert_eq!(Word::read(&m, ONE, 0x1000), Ok(Word { code: 0x13, marks: 0x20, count: 0x1234, at: 0x7f01_0203 }));
        // The same bytes in form 0 have a mark that is not good for them.
        assert_eq!(Word::read(&m, ZERO, 0x1000), Err(Bad::Program));
        m.write(0x1008, &[0x13, 0x20, 0x12, 0x34, 0x40, 0xff, 0, 3]).unwrap();
        assert_eq!(Word::read(&m, ZERO, 0x1008), Ok(Word { code: 0x13, marks: 0x40, count: 3, at: 0x20_1234 }));
        // Not in its place, beyond the memory, and beyond what the form can say.
        for (form, at) in [(ONE, 0x1004), (ONE, 1 << 20), (ONE, 0x7fff_fff8), (ONE, 0x8000_0000), (ZERO, 0x100_0000)] {
            assert_eq!(Word::read(&m, form, at), Err(Bad::Program), "{at:#x}");
        }
        let put = |b: [u8; 8]| m.write(0x2000, &b).unwrap();
        for (form, b, good) in [
            (ONE, [0x08, 0, 0, 0, 0, 0, 0x10, 0], true),
            (ONE, [0x18, 0, 0, 0, 0, 0, 0x10, 0], false),
            (ONE, [0x08, 0, 0, 1, 0, 0, 0x10, 0], false),
            (ONE, [0x08, 0, 0, 0, 0, 0, 0x10, 4], false),
            (ZERO, [0x58, 0, 0x10, 0, 0xff, 0, 0, 0], true),
            (ONE, [0x10, 0, 0, 1, 0, 0, 0, 0], false),
            (ONE, [3, 0, 0, 0, 0, 0, 0, 0], true),
            (ZERO, [3, 0, 0, 0, 0, 0, 0, 0], false),
            (ONE, [3, 1, 0, 1, 0, 0, 0, 0], false),
            (ONE, [3, 0, 0, 1, 0x80, 0, 0, 0], false),
        ] {
            put(b);
            assert_eq!(Word::read(&m, form, 0x2000).is_ok(), good, "{b:x?}");
        }
    }

    #[test]
    fn data_that_is_in_blocks() {
        let m = memory();
        // Two addresses of 32 bits: the first one inside of its block.
        m.write(0x100, &[0x0000_17fcu32, 0x3000].map(u32::to_be_bytes).concat()).unwrap();
        let mut d = Data::default();
        d.add(&m, ONE, word(ccw::LIST, 6, 0x100)).unwrap();
        d.give(&m, b"abcdef").unwrap();
        let mut b = [0; 4];
        m.read(0x17fc, &mut b).unwrap();
        assert_eq!((&b, m.load_u16(0x3000).unwrap().to_le_bytes(), d.left()), (b"abcd", *b"ef", 0));
        // The second one has to begin its block, and the list has to be in its place.
        m.write(0x104, &0x3004u32.to_be_bytes()).unwrap();
        assert!(Data::default().add(&m, ONE, word(ccw::LIST, 6, 0x100)).is_err());
        assert!(Data::default().add(&m, ONE, word(ccw::LIST, 4, 0x100)).is_ok());
        assert!(Data::default().add(&m, ONE, word(ccw::LIST, 4, 0x102)).is_err());
        // Of 64 bits.
        let long = Form(orb::FORM_1 | orb::LONG_LIST);
        m.write(0x200, &[0x4ffeu64, 0x6000].map(u64::to_be_bytes).concat()).unwrap();
        let mut d = Data::default();
        d.add(&m, long, word(ccw::LIST, 3, 0x200)).unwrap();
        d.give(&m, b"xyz").unwrap();
        assert_eq!((m.load_u16(0x4ffe).unwrap().to_le_bytes(), m.load_u8(0x6000).unwrap()), (*b"xy", b'z'));
        m.write(0x200, &u64::MAX.to_be_bytes()).unwrap();
        assert!(Data::default().add(&m, long, word(ccw::LIST, 1, 0x200)).is_err());
    }

    #[test]
    fn what_is_beyond_the_memory_is_wrong() {
        let m = memory();
        let end = 1 << 20;
        for (at, count, good) in [(end - 4, 4, true), (end - 4, 5, false), (end, 1, false), (0x7fff_ffff, 1, false), (0x7fff_ffff, 2, false)] {
            assert_eq!(Data::default().add(&m, ONE, word(0, count, at)).is_ok(), good, "{at:#x} {count}");
        }
        assert!(Data::default().add(&m, ZERO, word(ccw::SKIP, 2, 0xff_ffff)).is_err());
        // Nothing is moved if there is not as much.
        let mut d = Data::default();
        d.add(&m, ONE, word(0, 4, 0)).unwrap();
        assert_eq!((d.take(&m, &mut [0; 5]), d.take(&m, &mut [0; 4]), d.take(&m, &mut [0; 1])), (Err(Bad::Program), Ok(()), Err(Bad::Program)));
    }

    #[test]
    fn the_length_that_an_order_wants() {
        let m = memory();
        let with = |marks, count| {
            let mut d = Data::default();
            d.add(&m, ONE, word(marks, count, 0)).unwrap();
            (d.needs(4).is_ok(), d.up_to(4).ok())
        };
        assert_eq!([with(0, 3), with(0, 4), with(0, 5)], [(false, None), (true, Some(4)), (false, None)]);
        assert_eq!([with(ccw::ANY_LENGTH, 3), with(ccw::ANY_LENGTH, 4), with(ccw::ANY_LENGTH, 5)], [(false, Some(3)), (true, Some(4)), (true, Some(4))]);
    }

    #[test]
    fn what_is_skipped_is_not_written() {
        let m = memory();
        let mut d = Data::default();
        d.add(&m, ONE, word(ccw::CHAIN_DATA, 2, 0)).unwrap();
        d.add(&m, ONE, word(ccw::CHAIN_DATA | ccw::SKIP, 3, 0x10)).unwrap();
        d.add(&m, ONE, word(0, 2, 0x20)).unwrap();
        assert_eq!(d.len(), 7);
        d.give(&m, b"a").unwrap();
        d.give(&m, b"bcdefg").unwrap();
        assert_eq!([0, 0x10, 0x20].map(|at| m.load_u16(at).unwrap().to_le_bytes()), [*b"ab", [0, 0], *b"fg"]);
    }
}
