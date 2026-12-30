// Own
//! Who goes in to use a disk, and how all of them are waited for when the disk goes to another computer.

use crate::error::code::ETIMEDOUT;
use crate::{Error, Result};
use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering::*};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The steps of letting go of a disk. After an error of the first one, or if something else fails before the last, whoever asked says `Back`.
#[derive(Clone, Copy, Debug)]
pub enum Leave {
    /// Nobody new comes in, and those that are in end. It is an error if that takes longer. Only the disk that is asked, and not what is below: that may have
    /// others over it, whose requests end only if it still answers.
    Shut(Instant),
    /// The same, and all is on the drive, also what is below. Only when all that is over it is shut.
    Wait(Instant),
    /// All goes on as before, also what is below.
    Back,
    /// Another one may have it. Only after `Wait`, for whatever may be in use.
    Go,
}

/// What is said to whoever uses an image that was let go of.
pub(crate) fn gone() -> Error {
    Error::new(crate::error::code::EPERM, "The image was let go of, and another one may have it")
}

/// What is said to whoever uses an image whose lock was lost.
pub(crate) fn lost() -> Error {
    Error::new(crate::error::code::ESTALE, "The lock of the image was lost, and another one may have written in it")
}

const SHUT: u64 = 1 << 63;
const GONE: u64 = 1 << 62;
const COUNT: u64 = GONE - 1;

/// Somebody who counts while it lives.
#[derive(Debug)]
pub(crate) struct Count(Arc<AtomicU64>);

impl Count {
    pub fn of(n: &Arc<AtomicU64>) -> Self {
        n.fetch_add(1, Relaxed);
        Self(n.clone())
    }
}

impl Drop for Count {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Release);
    }
}

/// Each request goes in and out, from any thread. While it is shut they wait outside, until it is open again or nobody can use the disk any more.
/// Whoever wants to be alone shuts it, one at a time.
#[derive(Debug, Default)]
pub struct Door {
    state: AtomicU64,
    lock: Mutex<Who>,
    changed: Condvar,
}

/// Who has it shut.
#[derive(Debug, Default)]
struct Who {
    alone: bool,
    /// It is who lets go of the disk, step by step.
    leaving: bool,
}

/// A request that is in. It goes out when this is dropped.
#[derive(Debug)]
pub struct In<'a>(Option<&'a Door>);

impl Drop for In<'_> {
    fn drop(&mut self) {
        if let Some(d) = self.0 {
            d.end(1);
        }
    }
}

thread_local! {
    /// The door where what this thread does now is in already.
    static INSIDE: Cell<*const Door> = const { Cell::new(std::ptr::null()) };
}

/// The place of a request that was taken and that a thread will do later: whoever wants to be alone waits for it too, and it does not wait for them.
#[derive(Debug)]
pub struct Pass(Arc<Door>);

impl Drop for Pass {
    fn drop(&mut self) {
        self.0.end(1);
    }
}

impl Pass {
    /// Does it, and the place is given back. Only what comes in with [`Door::enter`], and never what wants to be alone.
    pub(crate) fn with<T>(self, f: impl FnOnce() -> T) -> T {
        struct Back(*const Door);
        impl Drop for Back {
            fn drop(&mut self) {
                INSIDE.set(self.0);
            }
        }
        let _back = Back(INSIDE.replace(Arc::as_ptr(&self.0)));
        f()
    }
}

/// Nobody else is in while it lives.
#[derive(Debug)]
pub struct Alone<'a>(&'a Door);

impl Drop for Alone<'_> {
    fn drop(&mut self) {
        let mut w = self.0.lock();
        w.alone = false;
        self.0.unshut();
    }
}

impl Door {
    fn lock(&self) -> MutexGuard<'_, Who> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn wait<'a>(&self, w: MutexGuard<'a, Who>) -> MutexGuard<'a, Who> {
        self.changed.wait(w).unwrap_or_else(|e| e.into_inner())
    }

    /// Who is in already does not come in again: if it were shut in between, each would wait for the other.
    pub fn enter(&self) -> Result<In<'_>> {
        if std::ptr::eq(INSIDE.get(), self) {
            return if self.is_gone() { Err(gone()) } else { Ok(In(None)) };
        }
        self.begin(1)?;
        Ok(In(Some(self)))
    }

    /// For what will be done later. None: it is shut, and then it comes in like any other.
    pub(crate) fn pass(self: &Arc<Self>) -> Option<Pass> {
        self.try_begin(1).then(|| Pass(self.clone()))
    }

    /// The same for who is in, also if it was shut meanwhile.
    pub(crate) fn another(self: &Arc<Self>) -> Pass {
        self.state.fetch_add(1, AcqRel);
        Pass(self.clone())
    }

    /// The same for `n` requests that end somewhere else, each one with [`Self::end`].
    pub fn begin(&self, n: u64) -> Result<()> {
        while !self.try_begin(n) {
            let mut w = self.lock();
            loop {
                let s = self.state.load(Acquire);
                if s & GONE != 0 {
                    return Err(gone());
                }
                if s & SHUT == 0 {
                    break;
                }
                w = self.wait(w);
            }
        }
        Ok(())
    }

    /// The same without waiting. False: it is shut now, or for ever.
    pub fn try_begin(&self, n: u64) -> bool {
        let open = self.state.fetch_add(n, AcqRel) & (SHUT | GONE) == 0;
        if !open {
            self.end(n);
        }
        open
    }

    pub fn end(&self, n: u64) {
        let s = self.state.fetch_sub(n, AcqRel);
        if s & SHUT != 0 && s & COUNT == n {
            // Whoever waits looks at it with this locked.
            drop(self.lock());
            self.changed.notify_all();
        }
    }

    /// Until nobody is in. Yes: nobody is.
    fn empty<'a>(&'a self, mut w: MutexGuard<'a, Who>, until: Option<Instant>) -> (MutexGuard<'a, Who>, bool) {
        while self.state.load(Acquire) & COUNT != 0 {
            let left = until.map(|u| u.saturating_duration_since(Instant::now()));
            if left.is_some_and(|l| l.is_zero()) {
                return (w, false);
            }
            // The thread that would say that some of them have ended may be this one.
            drop(w);
            #[cfg(target_os = "linux")]
            let moved = crate::many::advance();
            #[cfg(not(target_os = "linux"))]
            let moved = false;
            w = self.lock();
            if self.state.load(Acquire) & COUNT != 0 {
                let step = if moved { Duration::from_millis(1) } else { Duration::from_secs(3600) };
                w = self.changed.wait_timeout(w, left.map_or(step, |l| l.min(step))).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
        (w, true)
    }

    fn unshut(&self) {
        if self.state.load(Acquire) & GONE == 0 {
            self.state.fetch_and(!SHUT, AcqRel);
        }
        self.changed.notify_all();
    }

    /// Waits for all that are in, and holds back the rest.
    pub fn alone(&self) -> Result<Alone<'_>> {
        let mut w = self.lock();
        while w.alone {
            if self.is_gone() {
                return Err(gone());
            }
            w = self.wait(w);
        }
        if self.is_gone() {
            return Err(gone());
        }
        w.alone = true;
        self.state.fetch_or(SHUT, AcqRel);
        drop(self.empty(w, None));
        Ok(Alone(self))
    }

    /// For who lets go of the disk. After an error it may be shut or not, until [`Self::open`].
    fn shut(&self, until: Instant) -> Result<()> {
        let late = || Err(Error::new(ETIMEDOUT, "A request to the disk did not end in time"));
        let mut w = self.lock();
        while w.alone && !w.leaving && !self.is_gone() {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return late();
            }
            w = self.changed.wait_timeout(w, left).unwrap_or_else(|e| e.into_inner()).0;
        }
        (w.alone, w.leaving) = (true, true);
        self.state.fetch_or(SHUT, AcqRel);
        if self.empty(w, Some(until)).1 { Ok(()) } else { late() }
    }

    pub fn is_gone(&self) -> bool {
        self.state.load(Acquire) & GONE != 0
    }

    /// If it was shut to let go of the disk.
    fn open(&self) {
        let mut w = self.lock();
        if w.leaving {
            (w.alone, w.leaving) = (false, false);
            self.unshut();
        }
    }

    /// For ever.
    fn leave(&self) {
        let _w = self.lock();
        self.state.fetch_or(SHUT | GONE, AcqRel);
        self.changed.notify_all();
    }

    /// What a disk without anything to keep does for each step.
    pub fn step(&self, how: Leave) -> Result<()> {
        match how {
            Leave::Shut(until) | Leave::Wait(until) => return self.shut(until),
            Leave::Back => self.open(),
            Leave::Go => self.leave(),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_is_in_is_waited_for_and_who_comes_waits() {
        let d = Door::default();
        let soon = || Instant::now() + Duration::from_millis(50);
        let long = || Instant::now() + Duration::from_secs(60);
        let one = d.enter().unwrap();
        d.begin(2).unwrap();
        assert_eq!(d.shut(soon()).unwrap_err().code, ETIMEDOUT);
        std::thread::scope(|s| {
            // It came while it was shut, and goes in when it is open again.
            let late = s.spawn(|| d.enter().map(drop));
            std::thread::sleep(Duration::from_millis(50));
            assert!(!late.is_finished());
            d.open();
            late.join().unwrap().unwrap();
            let all = s.spawn(|| d.shut(long()));
            drop(one);
            d.end(1);
            std::thread::sleep(Duration::from_millis(50));
            assert!(!all.is_finished());
            d.end(1);
            all.join().unwrap().unwrap();
            let late = s.spawn(|| d.enter().map(drop));
            std::thread::sleep(Duration::from_millis(50));
            d.leave();
            assert_eq!(late.join().unwrap().unwrap_err().code, gone().code);
        });
        d.open();
        assert!(d.enter().is_err());
        d.shut(soon()).unwrap();
    }

    /// Who was taken before ends before anybody is alone, though it comes in after.
    #[test]
    fn who_has_a_place_does_not_wait() {
        let d = Arc::new(Door::default());
        let pass = d.pass().unwrap();
        std::thread::scope(|s| {
            let all = s.spawn(|| d.shut(Instant::now() + Duration::from_secs(60)));
            while d.try_begin(1) {
                d.end(1);
                std::thread::yield_now();
            }
            assert!(d.pass().is_none());
            let more = d.another();
            pass.with(|| drop(d.enter().unwrap()));
            assert!(!all.is_finished());
            more.with(|| drop(d.enter().unwrap()));
            all.join().unwrap().unwrap();
        });
        assert_eq!(d.state.load(Acquire) & COUNT, 0);
        d.open();
        drop(d.enter().unwrap());
    }

    /// Nobody is in while somebody is alone, however many come and go, and also while the disk is let go of.
    #[test]
    fn many_at_once() {
        let (d, inside, stop) = (Door::default(), AtomicU64::new(0), AtomicU64::new(0));
        let nobody = || (0..20).for_each(|_| assert_eq!(inside.load(SeqCst), 0));
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    while stop.load(Relaxed) == 0 {
                        let _in = d.enter().unwrap();
                        inside.fetch_add(1, SeqCst);
                        inside.fetch_sub(1, SeqCst);
                    }
                });
            }
            let quiet = s.spawn(|| {
                for _ in 0..1000 {
                    let _alone = d.alone().unwrap();
                    nobody();
                }
            });
            for _ in 0..1000 {
                d.step(Leave::Shut(Instant::now() + Duration::from_secs(60))).unwrap();
                nobody();
                d.step(Leave::Wait(Instant::now() + Duration::from_secs(60))).unwrap();
                nobody();
                d.step(Leave::Back).unwrap();
            }
            quiet.join().unwrap();
            stop.store(1, Relaxed);
        });
        // Whoever is alone is waited for too, with a limit.
        let alone = d.alone().unwrap();
        assert_eq!(d.shut(Instant::now() + Duration::from_millis(20)).unwrap_err().code, ETIMEDOUT);
        d.open();
        assert!(!d.try_begin(1));
        drop(alone);
        assert!(d.try_begin(1));
        d.end(1);
        d.leave();
        assert!(d.alone().is_err());
    }
}
