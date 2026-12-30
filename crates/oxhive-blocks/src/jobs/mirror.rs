// Spec: docs/engine-specs/JOBS.md, sections 4 and 5
//! Makes another disk equal to this one, and keeps it so until somebody says that it is enough. With one of the images behind the disk as the target, it is
//! the commit of the active layer.
//!
//! What has to be copied is written down after the disk was written, and is taken off the list before the disk is read. So whatever the guest writes while
//! a piece is being copied is either in what was read, or on the list again.

use super::bitmap::Bits;
use super::copy::{DATA, Pass, Piece, What, bring};
use super::ranges::Ranges;
use super::{Answer, Control, End, Side, alone};
use crate::bytes::Bytes;
use crate::error::code::EACCES;
use crate::node::{Node, Preallocation, Status, Zeros, status_above};
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

/// How long it looks at nothing new before it asks again whether to go on.
const IDLE: Duration = Duration::from_millis(if cfg!(test) { 0 } else { 100 });

struct State {
    dirty: Bits,
    /// Writes of the guest that have begun and not ended.
    writing: usize,
    closed: bool,
    /// A write of the guest could not be taken to the target.
    trouble: Option<Error>,
}

/// The guest uses it in place of `disk`.
pub struct Echo {
    disk: Arc<dyn Node>,
    target: Arc<dyn Node>,
    unit: u64,
    /// The guest has to wait until what it wrote is in both.
    both: AtomicBool,
    /// The target can take it: it is as long as the disk, and what it does not have is on the list.
    begun: AtomicBool,
    state: Mutex<State>,
    changed: Condvar,
    pub(super) ranges: Ranges,
}

/// What the target does not have at the beginning.
#[derive(Clone, Copy)]
pub enum Start<'a> {
    All,
    /// Only what the disk itself has.
    Top,
    /// Only what is written from now on.
    Nothing,
    /// What is over this one, which is the target.
    Above(&'a Arc<dyn Node>),
}

pub struct Mirror<'a> {
    pub echo: &'a Echo,
    pub from: Start<'a>,
    pub workers: usize,
    /// Whether somebody wants it to end. [`Echo::nudge`] makes it ask at once.
    pub enough: &'a (dyn Fn() -> bool + Sync),
}

/// Puts in one of the two a part of what the guest gives: where in the disk, where in its bytes, and how much.
type Put<'a> = dyn Fn(&dyn Node, u64, u64, u64) -> Result<()> + 'a;

/// A write of the guest that is under way.
struct Writing<'a>(&'a Echo);

impl Drop for Writing<'_> {
    fn drop(&mut self) {
        let mut s = self.0.lock();
        s.writing -= 1;
        if s.closed && s.writing == 0 {
            self.0.changed.notify_all();
        }
    }
}

impl Echo {
    /// `unit`: of the list, a power of 2.
    pub fn new(disk: Arc<dyn Node>, target: Arc<dyn Node>, unit: u64, both: bool) -> Result<Arc<Self>> {
        if Arc::ptr_eq(&disk, &target) {
            return Err(Error::invalid("Can't mirror node into itself"));
        }
        let dirty = Bits::new(disk.len(), unit)?;
        let state = Mutex::new(State { dirty, writing: 0, closed: false, trouble: None });
        let (both, begun) = (AtomicBool::new(both), AtomicBool::new(false));
        Ok(Arc::new(Self { disk, target, unit, both, begun, state, changed: Condvar::new(), ranges: Ranges::default() }))
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// From now on the guest waits for both. There is no way back.
    pub fn write_both(&self) {
        self.both.store(true, SeqCst);
    }

    fn to_both(&self) -> bool {
        self.begun.load(SeqCst) && self.both.load(SeqCst)
    }

    /// What is left to copy, in bytes.
    pub fn left(&self) -> u64 {
        self.lock().dirty.count()
    }

    /// Both are equal, and will be while no write fails.
    pub fn is_equal(&self) -> bool {
        let s = self.lock();
        self.to_both() && s.dirty.is_empty() && s.trouble.is_none()
    }

    pub fn nudge(&self) {
        self.changed.notify_all();
    }

    /// The guest goes on, after [`mirror`] said `Done` and whoever keeps the graph has changed what it had to.
    pub fn open(&self) {
        self.lock().closed = false;
        self.changed.notify_all();
    }

    /// Nobody writes from now on. It waits for those that are writing.
    fn close(&self) {
        let mut s = self.lock();
        s.closed = true;
        while s.writing > 0 {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn enter(&self) -> Writing<'_> {
        let mut s = self.lock();
        while s.closed {
            s = self.changed.wait(s).unwrap_or_else(|e| e.into_inner());
        }
        s.writing += 1;
        Writing(self)
    }

    fn mark(&self, at: u64, len: u64) {
        let mut s = self.lock();
        let first = s.dirty.is_empty();
        s.dirty.set(at, len);
        if first {
            self.changed.notify_all();
        }
    }

    /// `both`: as it was when the guest began.
    fn put(&self, both: bool, at: u64, len: u64, write: &Put) -> Result<()> {
        let _writing = self.enter();
        if !both {
            let done = write(&*self.disk, at, 0, len);
            // Also when it failed: something may have been written.
            self.mark(at, len);
            return done;
        }
        let _alone = self.ranges.alone(at, len, self.unit);
        if let Err(e) = write(&*self.disk, at, 0, len) {
            self.mark(at, len);
            return Err(e);
        }
        let mut done = 0;
        while done < len {
            // What is on the list will be copied anyway, whole.
            let (skip, n) = match self.lock().dirty.next(at + done, at + len) {
                Some((from, n)) => (n, from - at - done),
                None => (0, len - done),
            };
            if n > 0
                && let Err(e) = write(&*self.target, at + done, done, n)
            {
                // The guest has what it asked for. That the other one does not is a matter of the job.
                self.mark(at + done, n);
                self.lock().trouble.get_or_insert(e);
                self.changed.notify_all();
            }
            done += n + skip;
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn is_closed(&self) -> bool {
        self.lock().closed
    }

    #[cfg(test)]
    pub(super) fn would_wait(&self, at: u64, len: u64) -> bool {
        self.lock().closed || self.ranges.would_wait(at, len, self.unit)
    }
}

/// What the passes over the list say, as one work: it has no fixed length, and nothing can be left out.
struct Counted<'a> {
    control: &'a dyn Control,
    done: AtomicU64,
}

impl Control for Counted<'_> {
    fn begin(&self) -> bool {
        self.control.begin()
    }
    fn end(&self) {
        self.control.end();
    }
    fn passed(&self, bytes: u64, written: bool) {
        if written {
            self.done.fetch_add(bytes, SeqCst);
            self.control.passed(bytes, true);
        }
    }
    fn failed(&self, side: Side, error: &Error) -> Answer {
        match self.control.failed(side, error) {
            Answer::Fail => Answer::Fail,
            _ => Answer::Again,
        }
    }
    fn note(&self, what: &str) {
        self.control.note(what);
    }
}

/// After so many passes that did not leave half of what there was, the guest waits.
const SLOW: u32 = 4;

/// `Done`: the target is equal to the disk and safe, and **the guest cannot write until [`Echo::open`]**, so that it can be given the other one meanwhile.
/// In any other case the guest goes on with its disk, which never stopped being complete.
pub fn mirror(what: &Mirror, control: &dyn Control) -> Result<End> {
    let &Mirror { echo, from, workers, enough } = what;
    let (disk, target) = (&echo.disk, &echo.target);
    let len = disk.len();
    if !target.writable() {
        return Err(Error::new(EACCES, "The target is open for reading only"));
    }
    if let Start::Above(base) = from {
        if !Arc::ptr_eq(base, target) {
            return Err(Error::invalid("What is over an image is copied only to that image"));
        }
        if target.len() < len && alone(control, || target.resize(len, Preallocation::Off))? == End::Stopped {
            return Ok(End::Stopped);
        }
    } else if target.len() != len {
        return Err(Error::invalid("Source and target image have different sizes"));
    }
    if list(echo, from, control)? == End::Stopped {
        return Ok(End::Stopped);
    }
    echo.begun.store(true, SeqCst);
    let counted = Counted { control, done: AtomicU64::new(0) };
    let mut ready = false;
    let (mut before, mut slow) = (u64::MAX, 0);
    loop {
        let left = echo.left();
        control.total(counted.done.load(SeqCst) + left);
        let trouble = echo.lock().trouble.take();
        if let Some(e) = trouble
            && counted.failed(Side::Write, &e) == Answer::Fail
        {
            return Err(e);
        }
        if left > 0 {
            slow = if left > before / 2 { slow + 1 } else { 0 };
            before = left;
            if slow == SLOW && !ready && !echo.to_both() {
                // It writes as fast as this copies, and they would never be equal.
                echo.write_both();
                control.note("the guest writes as fast as its disk is copied: it waits for both disks from now on");
            }
            if round(echo, workers, left, &counted)? == End::Stopped {
                return Ok(End::Stopped);
            }
            continue;
        }
        if ready && !enough() {
            if !control.begin() {
                return Ok(End::Stopped);
            }
            control.end();
            let s = echo.lock();
            if s.dirty.is_empty() && s.trouble.is_none() && !enough() {
                drop(echo.changed.wait_timeout(s, IDLE));
            }
            continue;
        }
        if !control.begin() {
            return Ok(End::Stopped);
        }
        if ready {
            echo.close();
            let new = !echo.lock().dirty.is_empty();
            if new {
                control.end();
                echo.open();
                continue;
            }
        }
        let safe = target.flush();
        control.end();
        match safe {
            Ok(()) if ready => return Ok(End::Done),
            Ok(()) => {
                ready = true;
                control.ready();
            }
            Err(e) => {
                echo.open();
                if counted.failed(Side::Write, &e) == Answer::Fail {
                    return Err(e);
                }
            }
        }
    }
}

/// Once over all that is on the list now.
fn round(echo: &Echo, workers: usize, left: u64, control: &dyn Control) -> Result<End> {
    let len = echo.disk.len();
    let chunk = echo.unit.max(DATA);
    let find = |at| {
        let s = echo.lock();
        Ok(match s.dirty.next(at, len) {
            Some((from, n)) if from == at => (n, What::Data),
            Some((from, _)) => (from - at, What::Nothing),
            None => (len - at, What::Nothing),
        })
    };
    let carry = |p: Piece, room: &mut [u8]| {
        let _alone = echo.ranges.alone(p.at, p.len, echo.unit);
        let end = p.at + p.len;
        let mut from = p.at;
        loop {
            let (at, n) = {
                let mut s = echo.lock();
                let Some((at, n)) = s.dirty.next(from, end) else { return Ok(()) };
                s.dirty.clear(at, n);
                (at, n)
            };
            let mut done = 0;
            while done < n {
                match bring(&echo.disk, &echo.target, at + done, n - done, echo.unit, room) {
                    Ok(more) => done += more,
                    Err(e) => {
                        echo.lock().dirty.set(at + done, n - done);
                        return Err(e);
                    }
                }
            }
            from = at + n;
        }
    };
    // A few places do not need more threads than pieces.
    let workers = workers.min(usize::try_from(left.div_ceil(chunk)).unwrap_or(usize::MAX));
    Pass { len, chunk, workers, control, find: &find, carry: &carry }.run()
}

/// Writes down what the target does not have at the beginning. What the guest writes meanwhile goes on the list by itself.
fn list(echo: &Echo, from: Start, control: &dyn Control) -> Result<End> {
    let len = echo.disk.len();
    let base = match from {
        Start::Nothing => return Ok(End::Done),
        Start::All => {
            echo.mark(0, len);
            return Ok(End::Done);
        }
        Start::Top => echo.disk.backing(),
        Start::Above(base) => Some(base.clone()),
    };
    let mut at = 0;
    while at < len {
        if !control.begin() {
            return Ok(End::Stopped);
        }
        let found = status_above(&echo.disk, base.as_ref(), at, len - at);
        control.end();
        let (n, there) = match found {
            Ok((_, s, _)) => (s.len.max(1), s.allocated),
            Err(e) => {
                control.note(&format!("What is stored at {at} of the disk is not known ({e}): it is copied"));
                (echo.unit, true)
            }
        };
        if there {
            echo.mark(at, n);
        }
        at = at.saturating_add(n);
    }
    Ok(End::Done)
}

impl Node for Echo {
    as_the_disk!();
    /// The guest may change its bytes while they are written, and both have to get the same.
    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        if !self.to_both() {
            return self.put(false, at, from.len() as u64, &|node, at, _, _| node.write(at, from));
        }
        let own = from.to_vec();
        self.put(true, at, own.len() as u64, &|node, at, skip, n| node.write(at, &own[skip as usize..(skip + n) as usize]))
    }
    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        self.put(self.to_both(), at, len, &|node, at, _, n| node.zero(at, n, how))
    }
    /// What is read there afterwards is not known, and the two may differ. So it is copied again.
    fn discard(&self, at: u64, len: u64) -> Result<()> {
        let _writing = self.enter();
        let done = self.disk.discard(at, len);
        self.mark(at, len);
        done
    }
}
