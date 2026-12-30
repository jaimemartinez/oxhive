// Own
//! Goes over a disk once, from the beginning to the end, and carries what has to be carried, with several pieces at once.

use super::{Answer, Control, End, Side};
use crate::node::{Node, Zeros, status_above};
use crate::{Error, Result};
use std::sync::{Arc, Mutex, MutexGuard};

/// The most that one piece of data has, unless the clusters are larger. In the tests the disks are small, and still have to need many pieces.
pub(super) const DATA: u64 = if cfg!(test) { 4096 } else { 1 << 20 };
/// Zeros need no memory, but nobody can stop the work in the middle of a piece.
const ZEROS: u64 = if cfg!(test) { 16384 } else { 64 << 20 };
/// For the drives that are read without the memory of the system in between.
const ALIGNMENT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum What {
    /// Nothing to do there.
    Nothing,
    Data,
    Zeros,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Piece {
    pub at: u64,
    pub len: u64,
    pub what: What,
}

pub(super) type Failure = (Side, Error);
type Carry<'a> = dyn Fn(Piece, &mut [u8]) -> std::result::Result<(), Failure> + Sync + 'a;

pub(super) struct Pass<'a> {
    pub len: u64,
    /// No piece of data goes past a multiple of it.
    pub chunk: u64,
    pub workers: usize,
    pub control: &'a dyn Control,
    /// What there is at an offset, and for how long. One thread at a time asks, in order, and what it said is not asked again.
    pub find: &'a (dyn Fn(u64) -> Result<(u64, What)> + Sync),
    /// Never for nothing. With as many bytes of memory as the piece has, or none for zeros.
    pub carry: &'a Carry<'a>,
}

#[derive(Default)]
struct Course {
    at: u64,
    /// The last that was found: until here it is all the same.
    known: Option<(u64, What)>,
    over: bool,
    stopped: bool,
    failed: Option<Error>,
    skipped: Option<Error>,
}

impl Pass<'_> {
    pub fn run(&self) -> Result<End> {
        self.control.total(self.len);
        let course = Mutex::new(Course::default());
        let most = self.len.div_ceil(self.chunk).min(self.workers as u64);
        std::thread::scope(|s| {
            // This thread is one of them, so a small disk needs no other.
            for _ in 1..most {
                // With fewer threads than wanted it is slower, and nothing else.
                if std::thread::Builder::new().name("disk-copy".into()).spawn_scoped(s, || self.work(&course)).is_err() {
                    break;
                }
            }
            self.work(&course);
        });
        let c = course.into_inner().unwrap_or_else(|e| e.into_inner());
        match (c.failed, c.stopped, c.skipped) {
            (Some(e), _, _) | (None, false, Some(e)) => Err(e),
            (None, true, _) => Ok(End::Stopped),
            (None, false, None) => Ok(End::Done),
        }
    }

    fn work(&self, course: &Mutex<Course>) {
        let stop = || {
            let mut c = lock(course);
            (c.over, c.stopped) = (true, true);
        };
        let mut room = Vec::new();
        loop {
            if !self.control.begin() {
                return stop();
            }
            // Looking for it also reads the disk, so it is between `begin` and `end` too.
            let Some(piece) = self.next(&mut lock(course)) else { return self.control.end() };
            while let Err((side, e)) = self.carry_one(piece, &mut room) {
                self.control.end();
                let answer = self.control.failed(side, &e);
                let mut c = lock(course);
                match answer {
                    Answer::Fail => {
                        c.over = true;
                        c.failed.get_or_insert(e);
                        return;
                    }
                    Answer::Skip => {
                        c.skipped.get_or_insert(e);
                    }
                    Answer::Again if c.over => return,
                    Answer::Again => {}
                }
                drop(c);
                if !self.control.begin() {
                    return stop();
                }
                if answer == Answer::Skip {
                    break;
                }
            }
            self.control.passed(piece.len, piece.what != What::Nothing);
            self.control.end();
        }
    }

    fn carry_one(&self, piece: Piece, room: &mut Vec<u8>) -> std::result::Result<(), Failure> {
        match piece.what {
            What::Nothing => return Ok(()),
            What::Zeros => return (self.carry)(piece, &mut []),
            What::Data => {}
        }
        let len = piece.len as usize;
        if room.len() < len + ALIGNMENT {
            room.resize(len + ALIGNMENT, 0);
        }
        // `align_offset` may say that it cannot, and then it is only slower.
        let skip = room.as_ptr().align_offset(ALIGNMENT).min(ALIGNMENT);
        (self.carry)(piece, &mut room[skip..skip + len])
    }

    fn look(&self, c: &mut Course, at: u64) -> (u64, What) {
        if let Some((end, what)) = c.known
            && at < end
        {
            return (end, what);
        }
        let (len, what) = (self.find)(at).unwrap_or_else(|e| {
            // Reading it will say whether it is really lost.
            self.control.note(&format!("What is stored at {at} of the disk is not known ({e}): it is copied"));
            (self.chunk - at % self.chunk, What::Data)
        });
        // A length of 0 would never end.
        let end = at.saturating_add(len.max(1)).min(self.len);
        c.known = Some((end, what));
        (end, what)
    }

    fn next(&self, c: &mut Course) -> Option<Piece> {
        if c.over || c.at >= self.len {
            return None;
        }
        let at = c.at;
        let (mut end, what) = self.look(c, at);
        let chunk = match what {
            What::Nothing => u64::MAX,
            What::Data => self.chunk,
            What::Zeros => ZEROS.max(self.chunk),
        };
        let limit = (at - at % chunk).saturating_add(chunk).min(self.len);
        end = end.min(limit);
        // What is apart in the file may be together in the disk. Nothing is not joined: a long search has to be able to stop.
        while end < limit && what != What::Nothing {
            let (further, other) = self.look(c, end);
            if other != what {
                break;
            }
            end = further.min(limit);
        }
        c.at = end;
        Some(Piece { at, len: end - at, what })
    }
}

/// Takes from one disk to the other the first part of a place, and gives how much: at most the memory that there is, or more if it is zeros.
/// The place begins with a whole `unit`, and so does what is left of it.
pub(super) fn bring(from: &Arc<dyn Node>, to: &Arc<dyn Node>, at: u64, len: u64, unit: u64, room: &mut [u8]) -> std::result::Result<u64, Failure> {
    // If it is not known, it is read.
    let s = status_above(from, None, at, len).map(|s| s.1).unwrap_or_default();
    if s.zero && (s.len >= unit || s.len >= len) {
        let n = if s.len >= len { len } else { s.len - s.len % unit };
        return to.zero(at, n, Zeros { unmap: true, fast: false }).map(|()| n).map_err(|e| (Side::Write, e));
    }
    let n = len.min(room.len() as u64);
    let room = &mut room[..n as usize];
    from.read(at, room).map_err(|e| (Side::Read, e))?;
    to.write(at, room).map(|()| n).map_err(|e| (Side::Write, e))
}

fn lock(course: &Mutex<Course>) -> MutexGuard<'_, Course> {
    course.lock().unwrap_or_else(|e| e.into_inner())
}
