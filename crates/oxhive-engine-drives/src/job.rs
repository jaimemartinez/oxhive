// Own
//! What a controller has asked of a drive, with all that is needed to ask for it again, in this engine or in another one.
use crate::around::Writes;
use crate::ata::{self, CD_SECTOR, Move, RAW_SECTOR, SECTOR};
use oxhive_engine_base::{Answer, Ask, Pieces, Request, choice, state};

/// No command goes further on, in bytes: it has 48 bits for the sector.
pub const FARTHEST: u64 = SECTOR << 48;
/// No command asks for more bytes: 2^32 whole sectors of a CD.
pub const LONGEST: u64 = RAW_SECTOR << 32;
/// How many whole sectors of a CD are brought at once.
const RAW_AT_ONCE: u64 = 32;

choice! {
    /// Which way the bytes go. `Bring` and `Take` are by program: through the controller.
    pub enum What { Read = 0, Write = 1, Raw = 2, Flush = 3, GiveBack = 4, Bring = 5, Take = 6 }
}
state! {
    pub struct Job: "drive-job", version 1 {
        pub ask: Ask,
        pub what: What,
        pub at: u64,
        /// How many bytes the guest gives or takes.
        pub len: u64,
        pub safe: bool,
        pub pieces: Pieces,
        /// Of whole sectors of a CD, that go by parts: those that the guest has already.
        pub done: u64,
        /// What is given back and has not gone yet: first sector, and how many.
        pub ranges: Vec<(u64, u64)>,
    }
}

/// What became of a part of a job.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Went {
    /// There are more parts to ask for.
    On,
    Well,
    Badly,
}

impl Job {
    pub fn new(what: What, at: u64, len: u64) -> Job {
        Job { ask: Ask(0), what, at, len, safe: false, pieces: Pieces::default(), done: 0, ranges: Vec::new() }
    }
    /// Straight between the drive and the memory of the guest.
    pub fn of(m: &Move, pieces: Pieces) -> Job {
        let what = match m {
            Move { write: true, .. } => What::Write,
            Move { raw: true, .. } => What::Raw,
            _ => What::Read,
        };
        Job { safe: m.safe, pieces, ..Job::new(what, m.at, m.len) }
    }
    pub fn back(ranges: Vec<(u64, u64)>, len: u64) -> Job {
        Job { ranges, ..Job::new(What::GiveBack, 0, len) }
    }
    /// `bytes` are those that the controller has, for `Take`.
    pub fn request(&self, drive: u8, bytes: &[u8]) -> Request {
        let what = match self.what {
            What::Read => Request::Fill { at: self.at, to: self.pieces.clone() },
            What::Write => Request::Drain { at: self.at, from: self.pieces.clone(), safe: self.safe },
            What::Raw => {
                let left = (self.len.saturating_sub(self.done) / RAW_SECTOR).min(RAW_AT_ONCE);
                Request::Read { at: self.at + self.done / RAW_SECTOR * CD_SECTOR, len: (left * CD_SECTOR) as u32 }
            }
            What::Flush => Request::Flush,
            What::GiveBack => {
                let (at, count) = self.ranges.first().copied().unwrap_or((0, 0));
                Request::GiveBack { at: at * SECTOR, len: count * SECTOR }
            }
            What::Bring => Request::Read { at: self.at, len: self.len as u32 },
            What::Take => Request::Write { at: self.at, bytes: bytes.get(..self.len as usize).unwrap_or(&[]).into() },
        };
        Request::Of { drive, what: Box::new(what) }
    }
    /// `room` is how much the controller has for what goes by program.
    pub fn good(&self, room: usize) -> bool {
        let given = self.pieces.len_all();
        self.at <= FARTHEST
            && self.len <= LONGEST
            && self.done <= self.len
            && match self.what {
                What::Read | What::Write => given == self.len,
                What::Raw => given == self.len && self.len.is_multiple_of(RAW_SECTOR) && self.done.is_multiple_of(RAW_SECTOR),
                What::Flush => true,
                What::GiveBack => !self.ranges.is_empty() && self.ranges.len() <= 4096 && self.ranges.iter().all(|(at, n)| *at <= 1 << 49 && *n <= 1 << 49),
                // All the sectors of a CD that one piece touches.
                What::Bring => self.len <= 1 << 17,
                What::Take => self.len <= room as u64,
            }
    }
    /// The drive answered. What came with it goes to the guest, but for `Bring`.
    pub fn answered(&mut self, answer: &Answer, writes: &mut Writes) -> Went {
        let more = match (self.what, answer) {
            (What::Raw, Answer::Bytes(bytes)) => {
                let Request::Of { what, .. } = self.request(0, &[]) else { return Went::Badly };
                if !matches!(*what, Request::Read { len, .. } if len as usize == bytes.len()) {
                    return Went::Badly;
                }
                let first = self.at / CD_SECTOR + self.done / RAW_SECTOR;
                let raw = whole(first, bytes);
                writes.spread(&self.pieces, self.done, &raw);
                self.done += raw.len() as u64;
                self.done < self.len
            }
            (What::Bring, Answer::Bytes(bytes)) if bytes.len() as u64 == self.len => false,
            (What::Raw | What::Bring, _) => return Went::Badly,
            (What::GiveBack, Answer::Done) => {
                self.ranges.remove(0);
                !self.ranges.is_empty()
            }
            (_, Answer::Done) => false,
            _ => return Went::Badly,
        };
        if more { Went::On } else { Went::Well }
    }
}

/// The sectors of a CD with what goes around their data.
pub fn whole(first: u64, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / CD_SECTOR as usize * RAW_SECTOR as usize);
    for (n, data) in (first..).zip(data.chunks(CD_SECTOR as usize)) {
        out.extend(ata::packet::before_raw(n));
        out.extend(data);
        out.extend([0; 288]);
    }
    out
}
