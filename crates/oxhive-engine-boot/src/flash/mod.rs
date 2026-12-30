// Spec: docs/engine-specs/flash.md
// Public: JEDEC JESD68.01, Common Flash Interface; Intel, 3 Volt Intel StrataFlash Memory (J3)
//! The memory where UEFI and its variables are, with the orders of Intel. Whoever reads it reads memory, without coming out of the guest; whoever writes to it gives orders, and until it is told to go back to being memory each access comes out.
//!
//! What is written goes to the memory at once, and to the drive later and in its order: a write is not sent until the one before is safe. So what is in the drive after a power cut is what the guest had at some moment before,
//! and never a later write without an earlier one, which is what the firmware counts on to have a variable either old or new. The processor does not wait for the drive.
//!
//! Not as the original, that erases a block when it is asked to and before it is confirmed: here nothing is lost until then.
use oxhive_engine_base::*;

pub static KIND: Kind = Kind::of::<Flash>();

/// Of what a PC has: the size of its blocks.
pub const BLOCK: u32 = 4096;
/// What one order can write, at most, in a PC, and in two chips of 16 bits.
const PIECE: u32 = 256;
const PIECE_OF_TWO: u32 = 4096;
/// A drive writes so much whole or not at all.
const SECTOR: u32 = 512;
/// How much may wait for the drive in its order. A guest that writes faster than that loses the order, and not what it wrote.
const MOST: usize = 256 << 10;

/// What is seen in it.
mod shows {
    pub const CONTENTS: u8 = 0;
    pub const STATUS: u8 = 1;
    pub const CODES: u8 = 2;
    pub const TABLE: u8 = 3;
}
/// What the next write is.
mod next {
    pub const ORDER: u8 = 0;
    pub const BYTE: u8 = 1;
    pub const ERASE: u8 = 2;
    pub const LOCK: u8 = 3;
    pub const COUNT: u8 = 4;
    pub const PIECE: u8 = 5;
    pub const CONFIRM: u8 = 6;
}
const READY: u8 = 0x80;
const NOT_ERASED: u8 = 0x20;
const NOT_WRITTEN: u8 = 0x10;

state! {
    pub struct FlashState: "cfi.pflash01", version 1 {
        shows: u8,
        next: u8,
        status: u8,
        /// Writes that are still to come to the piece.
        left: u32,
        /// Where the piece goes, once its first write has come, and what it has.
        to: Option<u32>,
        piece: Vec<u8>,
        /// Something of it did not fit.
        bad: bool,
        /// The number of the next thing that is asked of the drive.
        ask: Ask,
        /// The first of `waiting` is on its way.
        going: Option<Ask>,
        /// Where in the drive, and what.
        waiting: Vec<(u32, Vec<u8>)>,
        /// There was more than may wait, or the drive lacks something: all of it is written, and this is the next block.
        all: Option<u32>,
        /// And something changed since that began, or the drive could not be written: with the next write goes all of it.
        again: bool,
    }
}

/// Where it is seen, and by whom.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Seen {
    pub space: Space,
    pub at: u64,
    pub rank: i32,
}

/// Of what chips it is made.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chips {
    /// One of 8 bits, with blocks of [`BLOCK`]: that of a PC.
    One,
    /// One of 8 bits as a shop sells it, with blocks of so many bytes: it says its maker and its kind.
    Alone { block: u32 },
    /// Two of 16 bits, one beside the other, so that each one has half of a word of 32. The blocks have so many bytes in both together. The orders go to both, and both answer.
    Two { block: u32 },
}

impl Chips {
    fn block(self) -> u32 {
        match self {
            Chips::One => BLOCK,
            Chips::Alone { block } | Chips::Two { block } => block,
        }
    }
    fn are_two(self) -> bool {
        matches!(self, Chips::Two { .. })
    }
    fn piece(self) -> u32 {
        if self.are_two() { PIECE_OF_TWO } else { PIECE }
    }
}

#[derive(Clone)]
pub struct Setup {
    /// What it has, from 0 on. Its size is that of the drive, in blocks.
    pub contents: Memory,
    /// Where a machine has `contents`, for its windows.
    pub space: Space,
    pub len: u32,
    pub writable: bool,
    pub chips: Chips,
    /// Who can give it orders.
    pub orders: Option<Seen>,
    /// Who only reads it: nothing that is written there does anything.
    pub reads: Option<Seen>,
}

pub struct Flash {
    how: Setup,
    s: FlashState,
}

impl Flash {
    /// Where it is, as what it shows says.
    fn show(&self, cx: &mut Cx) {
        let contents = self.s.shows == shows::CONTENTS && self.s.next == next::ORDER;
        let window = |s: Seen, written| Window { space: s.space, at: s.at, len: self.how.len.into(), rank: s.rank, shows: (self.how.space, 0), read_only: true, written };
        cx.window(0, self.how.orders.filter(|_| contents).map(|s| window(s, Some(0))));
        cx.window(1, self.how.reads.map(|s| window(s, None)));
        if let Some(s) = self.how.orders {
            cx.rank(0, s.rank);
        }
        cx.place(0, self.how.orders.filter(|_| !contents).map(|s| (s.space, s.at)));
    }

    /// How much may wait: one block at least, and what goes with it.
    fn most(&self) -> usize {
        MOST.max(4 * self.how.chips.block() as usize)
    }
    /// What both chips say of a register, or one of 8 bits: `of` has it by its number, that is so many words from the beginning.
    fn said(&self, at: u32, size: Size, of: impl Fn(u32) -> u8) -> u64 {
        (0..size.bytes() as u32).fold(0, |all, n| {
            let at = at.wrapping_add(n);
            let byte = match self.how.chips {
                Chips::One | Chips::Alone { .. } => of(at),
                Chips::Two { .. } if at % 2 == 0 => of(at / 4),
                Chips::Two { .. } => 0,
            };
            all | u64::from(byte) << (8 * n)
        })
    }

    /// Puts it in the memory, and asks that the drive have it.
    fn store(&mut self, at: u32, bytes: Vec<u8>, bad: u8, cx: &mut Cx) {
        self.s.status |= READY;
        if !self.how.writable || self.how.contents.write(at.into(), &bytes).is_err() {
            self.s.status |= bad;
            return;
        }
        let most = self.most();
        let s = &mut self.s;
        if s.all.is_some() {
            s.again = true;
            return;
        }
        if s.again {
            (s.all, s.again) = (Some(0), false);
            return self.go_on(cx);
        }
        // One that goes on where the last one ended, in the same sector, goes with it, if that one is not on its way.
        let free = s.waiting.len() > usize::from(s.going.is_some());
        if let Some((from, last)) = s.waiting.last_mut().filter(|_| free)
            && at == *from + last.len() as u32
            && *from / SECTOR == (at + bytes.len() as u32 - 1) / SECTOR
        {
            last.extend(bytes);
        } else {
            s.waiting.push((at, bytes));
        }
        if s.waiting.iter().map(|w| w.1.len() + 32).sum::<usize>() > most {
            s.waiting.truncate(s.going.is_some().into());
            s.all = Some(0);
        }
        self.go_on(cx);
    }

    /// The next one goes to the drive, if none is on its way.
    fn go_on(&mut self, cx: &mut Cx) {
        if self.s.going.is_some() {
            return;
        }
        if self.s.waiting.is_empty()
            && let Some(at) = self.s.all
        {
            let mut piece = vec![0; BLOCK as usize];
            // It is there: it is as long as `len`, that is of whole blocks.
            let _ = self.how.contents.read(at.into(), &mut piece);
            self.s.waiting.push((at, piece));
            self.s.all = match at + BLOCK {
                next if next < self.how.len => Some(next),
                _ => std::mem::take(&mut self.s.again).then_some(0),
            };
        }
        if !self.s.waiting.is_empty() {
            self.s.going = Some(self.s.ask.take());
            self.ask(cx);
        }
    }
    fn ask(&self, cx: &mut Cx) {
        if let (Some(ask), Some((at, bytes))) = (self.s.going, self.s.waiting.first()) {
            cx.ask(ask, Request::Write { at: (*at).into(), bytes: bytes.as_slice().into() });
        }
    }

    /// An order. What it shows from then on, and what the next write is.
    fn order(&mut self, order: u8) {
        let s = &mut self.s;
        if matches!(order, 0x20 | 0xe8) {
            s.status |= READY;
        }
        (s.shows, s.next) = match order {
            0x10 | 0x40 => (shows::STATUS, next::BYTE),
            0x20 => (shows::STATUS, next::ERASE),
            0x50 => {
                // Also the bit that says that it is ready, until it is given something to do: by the 0 the firmware knows that it is a flash, and not a memory.
                s.status = 0;
                (shows::CONTENTS, next::ORDER)
            }
            0x60 => (shows::STATUS, next::LOCK),
            0x70 => (shows::STATUS, next::ORDER),
            0x90 => (shows::CODES, next::ORDER),
            0x98 => (shows::TABLE, next::ORDER),
            0xe8 => (shows::STATUS, next::COUNT),
            _ => (shows::CONTENTS, next::ORDER),
        };
    }

    /// The table that says what it is, by its position.
    fn table(&self, at: u32) -> u8 {
        let two = self.how.chips.are_two();
        // Each chip has all the blocks, and its half of each one.
        let (blocks, block) = (self.how.len / self.how.chips.block() - 1, self.how.chips.block() >> u32::from(two));
        match at {
            0x10..=0x16 => [0x51, 0x52, 0x59, 1, 0, 0x31, 0][at as usize - 0x10],
            0x1b | 0x1c => [0x45, 0x55][at as usize - 0x1b],
            0x1f..=0x26 => [7, 7, 10, 0, 4, 4, 4, 0][at as usize - 0x1f],
            0x27 => (self.how.len >> u32::from(two)).ilog2() as u8,
            0x28 => 2,
            0x2a => if two { 11 } else { 8 },
            0x2c => 1,
            0x2d => blocks as u8,
            0x2e => (blocks >> 8) as u8,
            0x2f => (block >> 8) as u8,
            0x30 => (block >> 16) as u8,
            0x31..=0x35 => b"PRI10"[at as usize - 0x31],
            0x3f => 1,
            _ => 0,
        }
    }

    /// What was half-way is forgotten.
    fn drop_piece(&mut self) {
        (self.s.left, self.s.to, self.s.piece, self.s.bad) = (0, None, Vec::new(), false);
    }
}

impl Device for Flash {
    const NAME: &'static str = "cfi.pflash01";
    const OUTLIVES_RESET: bool = true;
    type Setup = Setup;
    type State = FlashState;

    fn setup(_: &Options) -> Result<Setup, Refused> {
        let len = 4 * BLOCK;
        let contents = Memory::new(vec![Part { start: 0, len: len.into(), file: None, read_only: false }])?;
        Ok(Setup { contents, space: Space(100), len, writable: true, chips: Chips::One, orders: None, reads: None })
    }
    /// The program shows it in `space` when nobody gives it orders.
    fn elsewhere(how: &Setup) -> Vec<Memory> {
        vec![how.contents.clone()]
    }
    fn new(how: Setup) -> Result<Self, Refused> {
        let block = how.chips.block();
        if !block.is_power_of_two() || !(BLOCK..=1 << 20).contains(&block) {
            return Err(Refused::new(format!("a flash with blocks of {block} bytes")));
        }
        if how.len == 0 || !how.len.is_multiple_of(block) || how.len > 64 << 20 {
            return Err(Refused::new(format!("a flash of {} bytes: it has to be of blocks of {block}, up to 64 MiB", how.len)));
        }
        if !how.contents.inside(0, how.len.into(), how.writable) {
            return Err(Refused::new("a flash without memory for all of it"));
        }
        let s = FlashState { shows: 0, next: 0, status: READY, left: 0, to: None, piece: Vec::new(), bad: false, ask: Ask(0), going: None, waiting: Vec::new(), all: None, again: false };
        Ok(Flash { how, s })
    }
    fn shape(&self) -> Shape {
        Shape { areas: vec![Area::new("cfi.pflash01", self.how.len.into()).accepts(Size::One, Size::Four).works(Size::One, Size::Four)], lines_in: vec![], lines_out: vec![] }
    }
    fn state(&mut self) -> &mut FlashState {
        &mut self.s
    }
    fn check(&self, s: &FlashState) -> Result<(), Refused> {
        let inside = |at: u32, len: usize| at <= self.how.len && len <= (self.how.len - at) as usize;
        let piece = match s.to {
            Some(to) => to.is_multiple_of(self.how.chips.piece()) && inside(to, self.how.chips.piece() as usize) && s.piece.len() == self.how.chips.piece() as usize,
            None => s.piece.is_empty(),
        };
        let waiting = s.waiting.iter().all(|(at, bytes)| !bytes.is_empty() && inside(*at, bytes.len()));
        let much = s.waiting.iter().map(|w| w.1.len()).sum::<usize>() > self.most() + 2 * self.how.chips.block() as usize;
        let all = s.all.is_none_or(|at| at.is_multiple_of(BLOCK) && at < self.how.len);
        let half = s.next == next::PIECE && !(1..=0x1_0000).contains(&s.left);
        if half || s.shows > shows::TABLE || s.next > next::CONFIRM || !piece || !waiting || much || !all || s.going.is_some() && s.waiting.is_empty() || !self.how.writable && !s.waiting.is_empty() {
            return Err(Refused::new("cfi.pflash01: that is not a state of this flash"));
        }
        Ok(())
    }
    fn resume(&mut self, cx: &mut Cx) {
        self.show(cx);
        // To write the same again does no harm: nothing that goes after it has been sent.
        self.ask(cx);
    }
    fn reset(&mut self, _: Reset, cx: &mut Cx) {
        // The guest was told that what is on its way to the drive had been written: it is asked again, with another number, so that the answer to the one before is of nobody.
        // The drive ends the one before first, so nothing old is written over something new.
        if let Some(before) = self.s.going {
            cx.forget(before);
            self.s.going = Some(self.s.ask.take());
        }
        self.drop_piece();
        (self.s.shows, self.s.next, self.s.status) = (shows::CONTENTS, next::ORDER, READY);
        self.resume(cx);
    }

    fn read(&mut self, place: Place, size: Size, _: &mut Cx) -> u64 {
        let at = place.at as u32;
        match self.s.shows {
            shows::STATUS if self.how.chips.are_two() => self.said(at, size, |_| self.s.status),
            shows::STATUS => match size {
                // It is told twice, as if there were two side by side.
                Size::Four => u64::from(self.s.status) * 0x1_0001,
                _ => self.s.status.into(),
            },
            // Maker and kind of the chips. That of a PC says none.
            shows::CODES if self.how.chips == Chips::One => 0,
            shows::CODES => self.said(at, size, |n| [0x89, 0x18].get(n as usize).copied().unwrap_or(0)),
            shows::TABLE => self.said(at, size, |n| self.table(n & 0xff)),
            _ => {
                let mut out = [0; 8];
                // It is inside of its area.
                let _ = self.how.contents.read(place.at, &mut out[..size.bytes()]);
                u64::from_le_bytes(out)
            }
        }
    }

    fn write(&mut self, place: Place, size: Size, value: u64, cx: &mut Cx) {
        let at = place.at as u32;
        let bytes = &value.to_le_bytes()[..size.bytes()];
        let order = value as u8;
        if self.s.next == next::PIECE || order == 0xd0 && matches!(self.s.next, next::CONFIRM | next::LOCK) || order == 1 && self.s.next == next::LOCK {
            self.s.status |= READY;
        }
        match self.s.next {
            next::BYTE => {
                self.store(at, bytes.to_vec(), NOT_WRITTEN, cx);
                self.s.next = next::ORDER;
            }
            next::ERASE if order == 0xd0 => {
                let block = self.how.chips.block();
                self.store(at / block * block, vec![0xff; block as usize], NOT_ERASED, cx);
                self.s.next = next::ORDER;
            }
            next::LOCK if matches!(order, 0x01 | 0xd0) => self.s.next = next::ORDER,
            next::COUNT => {
                self.drop_piece();
                (self.s.left, self.s.next) = ((value as u32 & 0xffff) + 1, next::PIECE);
            }
            next::PIECE => {
                let len = self.how.chips.piece();
                let to = at / len * len;
                if self.s.to.is_none() {
                    // What it does not write stays as it was.
                    let mut piece = vec![0; len as usize];
                    let _ = self.how.contents.read(to.into(), &mut piece);
                    (self.s.to, self.s.piece) = (Some(to), piece);
                }
                let from = (at % len) as usize;
                match self.s.piece.get_mut(from..from + bytes.len()) {
                    Some(there) if self.s.to == Some(to) => there.copy_from_slice(bytes),
                    _ => {
                        self.s.status |= NOT_WRITTEN;
                        self.s.bad = true;
                    }
                }
                self.s.left -= 1;
                if self.s.left == 0 {
                    self.s.next = next::CONFIRM;
                }
            }
            next::CONFIRM if order == 0xd0 && !self.s.bad => {
                if let Some(to) = self.s.to {
                    let piece = std::mem::take(&mut self.s.piece);
                    self.store(to, piece, NOT_WRITTEN, cx);
                }
                self.drop_piece();
                self.s.next = next::ORDER;
            }
            next::ORDER if self.s.shows == shows::TABLE && order != 0xff => {}
            next::ORDER => self.order(order),
            _ => {
                self.drop_piece();
                (self.s.shows, self.s.next) = (shows::CONTENTS, next::ORDER);
            }
        }
        self.show(cx);
    }

    fn answered(&mut self, ask: Ask, answer: &Answer, cx: &mut Cx) {
        if self.s.going != Some(ask) {
            return;
        }
        self.s.going = None;
        if *answer != Answer::Unknown {
            self.s.waiting.remove(0);
        }
        if !matches!(answer, Answer::Done | Answer::Unknown) {
            // The guest was not waiting: it finds it in the state if it looks. What came after does not go without this.
            self.s.status |= NOT_WRITTEN;
            self.s.waiting.clear();
            (self.s.all, self.s.again) = (None, true);
        }
        self.go_on(cx);
    }
}

#[cfg(test)]
mod tests;
