// Spec: docs/engine-specs/JOBS.md, sections 6 and 7
//! A copy of a disk as it was at one moment, while the guest goes on writing in it.
//!
//! [`Shield`] stands before the disk from that moment on. What is still to be copied can only be written over once its old content is in the target, whoever
//! takes it there: the backup, that goes over all of it, or the guest that wants to write.
//!
//! **A bitmap advances only after the target is safe.** [`backup`] flushes the target and looks at the error, and only its `Done` allows [`Series::end`]
//! to take the new marks.

use super::bitmap::{Advance, Bits, Track};
use super::copy::{DATA, Failure, Pass, Piece, What, bring};
use super::ranges::Ranges;
use super::{Control, End, Side, alone};
use crate::bytes::Bytes;
use crate::error::code::{EACCES, ENOTSUP};
use crate::node::{Node, Preallocation, Status, Zeros};
use crate::{Error, Result};
use std::sync::{Arc, Mutex, MutexGuard};

/// Below this a piece is not worth its request.
const UNIT: u64 = if cfg!(test) { 512 } else { 64 << 10 };

/// The old content of a place could not be taken to the target, and the guest wants to write there.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Broken {
    /// Its write fails, and the copy is still good.
    #[default]
    Write,
    /// Its write goes on, and the copy is no longer good for anything.
    Copy,
}

struct Todo {
    /// What the target does not have yet.
    bits: Bits,
    /// Why the copy is lost, if it is.
    lost: Option<Error>,
}

/// The guest uses it in place of `disk`.
pub struct Shield {
    disk: Arc<dyn Node>,
    target: Arc<dyn Node>,
    unit: u64,
    broken: Broken,
    todo: Mutex<Todo>,
    pub(super) ranges: Ranges,
}

/// How the pieces have to be for a target. If its clusters were larger than them and it had nothing behind, the rest of each cluster would be lost.
pub fn unit_for(target: &dyn Node, least: u64) -> u64 {
    UNIT.max(target.cluster_size().unwrap_or(1)).max(least).next_power_of_two()
}

impl Shield {
    /// The moment is now, and nobody may be writing in the disk. `what`: only that, and otherwise all.
    pub fn new(disk: Arc<dyn Node>, target: Arc<dyn Node>, unit: u64, what: Option<&Bits>, broken: Broken) -> Result<Arc<Self>> {
        if Arc::ptr_eq(&disk, &target) {
            return Err(Error::invalid("Source and target cannot be the same"));
        }
        let len = disk.len();
        if target.len() != len {
            return Err(Error::invalid("Source and target image have different sizes"));
        }
        let mut bits = Bits::new(len, unit)?;
        match what {
            Some(what) => bits.add(what),
            None => bits.set(0, len),
        }
        Ok(Arc::new(Self { disk, target, unit, broken, todo: Mutex::new(Todo { bits, lost: None }), ranges: Ranges::default() }))
    }

    fn todo(&self) -> MutexGuard<'_, Todo> {
        self.todo.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lost(&self) -> Option<Error> {
        self.todo().lost.clone()
    }

    /// What was never taken to the target.
    pub fn left(&self) -> Bits {
        self.todo().bits.clone()
    }

    /// Takes to the target what it does not have of a place, where the caller is alone. It uses `room` for as much as it has at once.
    fn save(&self, at: u64, len: u64, room: &mut [u8]) -> std::result::Result<(), Failure> {
        let end = at + len;
        let mut from = at;
        loop {
            let next = self.todo().bits.next(from, end);
            let Some((at, len)) = next else { return Ok(()) };
            let n = bring(&self.disk, &self.target, at, len, self.unit, room)?;
            self.todo().bits.clear(at, n);
            from = at + n;
        }
    }

    /// Whole units, and not beyond the end.
    fn units(&self, at: u64, len: u64) -> (u64, u64) {
        let from = at - at % self.unit;
        (from, (at + len).next_multiple_of(self.unit).min(self.disk.len()) - from)
    }

    fn still_needed(&self, at: u64, len: u64) -> bool {
        let t = self.todo();
        t.lost.is_none() && t.bits.any(at, len)
    }

    /// Before a write of the guest.
    fn before(&self, at: u64, len: u64) -> Result<()> {
        // What was once copied is never needed again, so without any of it there is nobody to wait for.
        if !self.still_needed(at, len) {
            return Ok(());
        }
        let (at, len) = self.units(at, len);
        let _alone = self.ranges.alone(at, len, self.unit);
        if !self.still_needed(at, len) {
            return Ok(());
        }
        let mut room = vec![0; len.min(DATA.max(self.unit)) as usize];
        let Err((_, e)) = self.save(at, len, &mut room) else { return Ok(()) };
        match self.broken {
            Broken::Write => Err(e),
            Broken::Copy => {
                self.todo().lost.get_or_insert(e);
                Ok(())
            }
        }
    }

    #[cfg(test)]
    pub(super) fn would_wait(&self, at: u64, len: u64) -> bool {
        self.still_needed(at, len) && self.ranges.would_wait(at, len, self.unit)
    }
}

pub struct Backup<'a> {
    pub shield: &'a Shield,
    pub workers: usize,
    /// Only what the disk itself has, and not what is behind it (`sync=top`).
    pub top: bool,
}

/// `Done`: the target has all of that moment, and that survives a power cut.
pub fn backup(what: &Backup, control: &dyn Control) -> Result<End> {
    let &Backup { shield, workers, top } = what;
    if top && only_top(shield, control)? == End::Stopped {
        return Ok(End::Stopped);
    }
    let len = shield.disk.len();
    let find = |at| {
        let t = shield.todo();
        Ok(match t.bits.next(at, len) {
            Some((from, n)) if from == at => (n, What::Data),
            Some((from, _)) => (from - at, What::Nothing),
            None => (len - at, What::Nothing),
        })
    };
    let carry = |p: Piece, room: &mut [u8]| {
        if let Some(e) = shield.lost() {
            return Err((Side::Write, e));
        }
        let _alone = shield.ranges.alone(p.at, p.len, shield.unit);
        shield.save(p.at, p.len, room)
    };
    let chunk = shield.unit.max(DATA);
    let end = Pass { len, chunk, workers, control, find: &find, carry: &carry }.run()?;
    if end == End::Stopped {
        return Ok(end);
    }
    let end = alone(control, || shield.target.flush())?;
    // The guest may have broken it at any time until everything was there.
    match shield.lost() {
        Some(e) => Err(e),
        None if end == End::Done && !shield.left().is_empty() => Err(Error::new(crate::error::code::EIO, "Not everything was copied")),
        None => Ok(end),
    }
}

/// Takes from what there is to do the units where the disk has nothing of its own.
fn only_top(shield: &Shield, control: &dyn Control) -> Result<End> {
    let len = shield.disk.len();
    let mut at = 0;
    while at < len {
        if !control.begin() {
            return Ok(End::Stopped);
        }
        // While it looks nobody writes there, or what the guest has just written would be taken for what was there.
        let part = shield.unit.max(DATA).min(len - at);
        let _alone = shield.ranges.alone(at, part, shield.unit);
        let end = at + part;
        while at < end {
            // Of a unit that is known to have nothing, all of it has nothing.
            let s = shield.disk.status(at, end - at).unwrap_or(Status { len: shield.unit, allocated: true, ..Status::default() });
            let mut next = (at + s.len.max(1)).min(end);
            if next < end || !next.is_multiple_of(shield.unit) && next < len {
                next -= next % shield.unit;
            }
            if s.allocated || next <= at {
                // A unit that has something is copied whole.
                next = next.max((at + 1).next_multiple_of(shield.unit)).min(end);
            } else {
                shield.todo().bits.clear(at, next - at);
            }
            at = next;
        }
        control.end();
    }
    Ok(End::Done)
}

/// A backup of a series, each of which has only what was written since the one before.
pub struct Series<'a> {
    pub track: &'a Track,
    /// Keep what was copied, also when the backup did not come to its end (`bitmap-mode=always`).
    pub always: bool,
    /// The bitmap is only read (`bitmap-mode=never`).
    pub never: bool,
    /// The backup was not only of what the bitmap said: it begins the series.
    pub whole: bool,
}

impl Series<'_> {
    /// `well`: [`backup`] said `Done`, and so did all those that have to end together with it. It gives whether the next one of the series can go over
    /// this target. If not, it goes over the one before, and if there is none the series has not begun.
    #[must_use]
    pub fn end(&self, shield: &Shield, well: bool) -> bool {
        if well {
            self.track.end(if self.never { Advance::No } else { Advance::Yes }, None, self.whole);
            return !self.never;
        }
        // What was copied counts only if it is safe, and in a copy that is not lost.
        let safe = self.always && !self.never && shield.lost().is_none() && shield.target.flush().is_ok();
        self.track.end(Advance::No, safe.then(|| shield.left()).as_ref(), self.whole);
        safe
    }
}

/// Writes down in a [`Track`] all that is written in a disk.
pub struct Tracked {
    disk: Arc<dyn Node>,
    pub track: Arc<Track>,
}

impl Tracked {
    pub fn new(disk: Arc<dyn Node>, track: Arc<Track>) -> Arc<Self> {
        Arc::new(Self { disk, track })
    }

    /// Also when it failed: something may have been written.
    fn marked<R>(&self, at: u64, len: u64, write: impl FnOnce() -> R) -> R {
        let done = write();
        self.track.mark(at, len);
        done
    }
}

impl Node for Tracked {
    as_the_disk!();
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write(at, from))
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write_compressed(at, from))
    }
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        self.marked(at, from.len() as u64, || self.disk.write_through(at, from))
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.marked(at, len, || self.disk.zero(at, len, how))
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.marked(at, len, || self.disk.discard(at, len))
    }
}

impl Node for Shield {
    as_the_disk!();
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        self.before(at, from.len() as u64)?;
        self.disk.write(at, from)
    }
    fn write_compressed(&self, at: u64, from: &[u8]) -> Result<()> {
        self.before(at, from.len() as u64)?;
        self.disk.write_compressed(at, from)
    }
    fn write_through(&self, at: u64, from: &[u8]) -> Result<()> {
        self.before(at, from.len() as u64)?;
        self.disk.write_through(at, from)
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.before(at, len)?;
        self.disk.zero(at, len, how)
    }
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        self.before(at, len)?;
        self.disk.discard(at, len)
    }
}

/// The moment itself, to be read by others while the shield is there.
pub struct Moment {
    shield: Arc<Shield>,
    /// What can be seen: the rest was never going to be in the target.
    all: Bits,
}

impl Moment {
    /// Before the guest writes for the first time through the shield.
    pub fn new(shield: Arc<Shield>) -> Arc<Self> {
        let all = shield.left();
        Arc::new(Self { shield, all })
    }
}

impl Node for Moment {
    fn format(&self) -> &'static str {
        "snapshot-access"
    }
    fn len(&self) -> u64 {
        self.shield.disk.len()
    }
    fn writable(&self) -> bool {
        false
    }
    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let end = at + into.len() as u64;
        if into.is_empty() {
            return Ok(());
        }
        let denied = || Error::code(EACCES);
        // One run has it all, or something of it is not there.
        if self.all.next(at, end) != Some((at, into.len() as u64)) {
            return Err(denied());
        }
        let shield = &self.shield;
        // While it is read from the disk, no write of the guest there may go on.
        let _here = shield.ranges.together(at, into.len() as u64, shield.unit);
        let mut from = at;
        while from < end {
            let (saved, n) = {
                let t = shield.todo();
                if t.lost.is_some() {
                    return Err(denied());
                }
                match t.bits.next(from, end) {
                    Some((next, n)) if next == from => (false, n),
                    Some((next, _)) => (true, next - from),
                    None => (true, end - from),
                }
            };
            let part = &mut into[(from - at) as usize..(from - at + n) as usize];
            if saved { shield.target.read(from, part)? } else { shield.disk.read(from, part)? }
            from += n;
        }
        // If the copy was lost meanwhile, the guest did not wait for this.
        if shield.lost().is_some() { Err(denied()) } else { Ok(()) }
    }
    fn write(&self, _at: u64, _from: &[u8]) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    fn zero(&self, _at: u64, _len: u64, _how: Zeros) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    fn flush(&self) -> Result<()> {
        Ok(())
    }
    fn resize(&self, _len: u64, _preallocation: Preallocation) -> Result<()> {
        Err(Error::code(ENOTSUP))
    }
    fn status(&self, at: u64, len: u64) -> Result<Status> {
        let n = match self.all.next(at, at + len) {
            Some((from, n)) if from == at => n,
            Some((from, _)) => return Ok(Status { len: from - at, ..Status::default() }),
            None => return Ok(Status { len, ..Status::default() }),
        };
        Ok(Status { len: n, allocated: true, data: true, ..Status::default() })
    }
    fn file(&self) -> &Arc<dyn Bytes> {
        self.shield.disk.file()
    }
}
