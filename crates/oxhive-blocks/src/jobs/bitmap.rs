// Spec: docs/engine-specs/JOBS.md, section 6
//! Which places of a disk: those that were written since some moment, and those that still have to be copied.

use crate::error::code::EINVAL;
use crate::{Error, Result};
use std::sync::{Mutex, MutexGuard};

/// One bit for each `unit` of a disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bits {
    words: Vec<u64>,
    unit: u64,
    /// Of the disk.
    len: u64,
}

impl Bits {
    /// `unit` is a power of 2.
    pub fn new(len: u64, unit: u64) -> Result<Self> {
        if !unit.is_power_of_two() {
            return Err(Error::new(EINVAL, "Granularity must be a power of 2"));
        }
        let words = len.div_ceil(unit).div_ceil(64);
        let mut all = Vec::new();
        let count = usize::try_from(words).map_err(|_| Error::code(crate::error::code::ENOMEM))?;
        all.try_reserve_exact(count).map_err(|_| Error::code(crate::error::code::ENOMEM))?;
        all.resize(count, 0);
        Ok(Self { words: all, unit, len })
    }

    /// All of it, for another computer: the first unit is the lowest bit of the first one.
    pub fn words(&self) -> &[u64] {
        &self.words
    }
    /// Those that came from another computer. False, and nothing is changed, if they are not of a disk like this one.
    pub fn put(&mut self, words: &[u64]) -> bool {
        let units = self.len.div_ceil(self.unit);
        let over = words.last().is_some_and(|w| !units.is_multiple_of(64) && w >> (units % 64) != 0);
        if words.len() != self.words.len() || over {
            return false;
        }
        self.words.copy_from_slice(words);
        true
    }

    pub fn unit(&self) -> u64 {
        self.unit
    }

    pub fn len(&self) -> u64 {
        self.len
    }

    /// In bytes of the disk, whole units.
    pub fn count(&self) -> u64 {
        self.words.iter().map(|w| w.count_ones() as u64).sum::<u64>() * self.unit
    }

    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }

    /// Each word that has some of those bits, and which.
    fn each(&mut self, at: u64, len: u64, f: impl Fn(&mut u64, u64)) {
        let end = at.saturating_add(len).min(self.len);
        if at >= end {
            return;
        }
        let (first, last) = (at / self.unit, (end - 1) / self.unit);
        for word in first / 64..=last / 64 {
            let from = if word == first / 64 { first % 64 } else { 0 };
            let to = if word == last / 64 { last % 64 } else { 63 };
            f(&mut self.words[word as usize], (u64::MAX << from) & (u64::MAX >> (63 - to)));
        }
    }

    /// Every unit that is touched.
    pub fn set(&mut self, at: u64, len: u64) {
        self.each(at, len, |w, mask| *w |= mask);
    }

    /// Every unit that is touched, so whoever calls gives whole ones.
    pub fn clear(&mut self, at: u64, len: u64) {
        self.each(at, len, |w, mask| *w &= !mask);
    }

    /// The first unit from `from` on that is `set`, or the end of the disk.
    fn seek(&self, from: u64, set: bool) -> u64 {
        let units = self.len.div_ceil(self.unit);
        let mut n = from / self.unit;
        while n < units {
            let w = self.words[(n / 64) as usize];
            let rest = (if set { w } else { !w }) >> (n % 64);
            if rest != 0 {
                n += rest.trailing_zeros() as u64;
                break;
            }
            n = (n / 64 + 1) * 64;
        }
        if n >= units { self.len } else { (n * self.unit).max(from) }
    }

    /// The next stretch that is set, between `from` and `end`: (where, how long).
    pub fn next(&self, from: u64, end: u64) -> Option<(u64, u64)> {
        let end = end.min(self.len);
        let at = self.seek(from, true);
        (at < end).then(|| (at, self.seek(at, false).min(end) - at))
    }

    pub fn any(&self, at: u64, len: u64) -> bool {
        // A unit counts even if only a part of it is asked for.
        self.next(at, at.saturating_add(len)).is_some()
    }

    pub fn runs(&self) -> impl Iterator<Item = (u64, u64)> + '_ {
        let mut from = 0;
        std::iter::from_fn(move || {
            let run = self.next(from, self.len)?;
            from = run.0 + run.1;
            Some(run)
        })
    }

    /// Also what the other has. The units may be of another size.
    pub fn add(&mut self, other: &Bits) {
        if other.unit == self.unit && other.len == self.len {
            self.words.iter_mut().zip(&other.words).for_each(|(a, b)| *a |= b);
        } else {
            other.runs().for_each(|(at, len)| self.set(at, len));
        }
    }

    /// Only those units of which `other` has something.
    pub fn keep(&mut self, other: &Bits) {
        let runs: Vec<_> = self.runs().collect();
        for (at, len) in runs {
            let mut unit = at;
            while unit < at + len {
                if !other.any(unit, self.unit) {
                    self.clear(unit, 1);
                }
                unit += self.unit;
            }
        }
    }
}

/// What to do with a bitmap when the backup that used it ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Advance {
    /// It has what was written since the backup began.
    Yes,
    /// It has what it had, and also what was written since.
    No,
}

#[derive(Debug)]
struct State {
    bits: Bits,
    /// While a backup uses `bits`: what is written meanwhile.
    since: Option<Bits>,
    /// While something that was done to it may be undone: what is written meanwhile, and how many of those there are.
    after: Option<(u32, Bits)>,
}

impl State {
    fn done(&mut self) {
        if let Some((n, _)) = &mut self.after {
            *n -= 1;
        }
        self.after.take_if(|a| a.0 == 0);
    }
}

/// What was written in a disk since the last backup of a series.
#[derive(Debug)]
pub struct Track {
    state: Mutex<State>,
}

impl Track {
    pub fn new(bits: Bits) -> Self {
        Self { state: Mutex::new(State { bits, since: None, after: None }) }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn mark(&self, at: u64, len: u64) {
        let mut s = self.lock();
        let s = &mut *s;
        if let Some((_, after)) = &mut s.after {
            after.set(at, len);
        }
        s.since.as_mut().unwrap_or(&mut s.bits).set(at, len);
    }

    /// Everything that it would say to a new backup.
    pub fn now(&self) -> Bits {
        let s = self.lock();
        let mut bits = s.bits.clone();
        if let Some(since) = &s.since {
            bits.add(since);
        }
        bits
    }

    pub fn is_busy(&self) -> bool {
        self.lock().since.is_some()
    }

    /// Whether what is at `at` was written, and for how long that is so, up to `len`.
    pub fn stretch(&self, at: u64, len: u64) -> (bool, u64) {
        let s = self.lock();
        let one = |b: &Bits| match b.next(at, at.saturating_add(len)) {
            Some((from, n)) if from == at => (true, n),
            Some((from, _)) => (false, from - at),
            None => (false, len),
        };
        let (a, a_len) = one(&s.bits);
        match s.since.as_ref().map(one) {
            Some((b, b_len)) if a == b => (a, if a { a_len.max(b_len) } else { a_len.min(b_len) }),
            Some((true, b_len)) => (true, b_len),
            _ => (a, a_len),
        }
    }

    /// Nothing was written, as far as this says.
    pub fn clear(&self) {
        let mut s = self.lock();
        let len = s.bits.len();
        s.bits.clear(0, len);
    }
    /// Also what is in another one.
    pub fn add(&self, other: &Bits) {
        self.lock().bits.add(other);
    }
    /// Before something that may have to be undone: how it is. Each one ends with [`Self::back`] or [`Self::done`].
    pub fn remember(&self) -> Result<Bits> {
        let mut s = self.lock();
        let (len, unit) = (s.bits.len(), s.bits.unit());
        match &mut s.after {
            Some((n, _)) => *n += 1,
            None => s.after = Some((1, Bits::new(len, unit)?)),
        }
        Ok(s.bits.clone())
    }
    pub fn back(&self, before: Bits) {
        let mut s = self.lock();
        let s = &mut *s;
        s.bits = before;
        if let Some((_, after)) = &s.after {
            s.bits.add(after);
        }
        s.done();
    }
    pub fn done(&self) {
        self.lock().done();
    }

    /// Room for the disk with another size, and it goes in with [`Self::grow`].
    pub fn room(&self, len: u64) -> Result<Bits> {
        Bits::new(len, self.lock().bits.unit())
    }
    /// What the disk has now and did not have is taken as written.
    pub fn grow(&self, mut room: Bits) {
        let mut s = self.lock();
        let was = s.bits.len();
        s.bits.runs().for_each(|(at, len)| room.set(at, len));
        room.set(was, room.len().saturating_sub(was));
        s.bits = room;
    }

    /// The moment of a backup, with nobody writing in the disk: it gives what was written until now.
    pub fn freeze(&self) -> Result<Bits> {
        let mut s = self.lock();
        if s.since.is_some() {
            return Err(Error::invalid("The bitmap is in use by another operation"));
        }
        s.since = Some(Bits::new(s.bits.len(), s.bits.unit())?);
        Ok(s.bits.clone())
    }

    /// `left`: what still has to be copied, if the rest is **safe** in the target. Without it, all. `whole`: the backup was not only of what this said.
    pub fn end(&self, how: Advance, left: Option<&Bits>, whole: bool) {
        let mut s = self.lock();
        let Some(since) = s.since.take() else { return };
        if how == Advance::Yes {
            s.bits = since;
            return;
        }
        if let Some(left) = left {
            if whole {
                s.bits.add(left);
            }
            s.bits.keep(left);
        }
        s.bits.add(&since);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::sim::Rng;

    /// Against the plainest way of doing it.
    #[test]
    fn bits_do_what_a_list_does() {
        let mut rng = Rng(7);
        for _ in 0..3000 {
            let unit = 1 << rng.below(4);
            let len = 1 + rng.below(1500);
            let mut bits = Bits::new(len, unit).unwrap();
            let units = len.div_ceil(unit);
            let mut plain = vec![false; units as usize];
            for _ in 0..rng.below(12) {
                let at = rng.below(len);
                let n = 1 + rng.below(len - at);
                let set = rng.chance(60);
                if set { bits.set(at, n) } else { bits.clear(at, n) }
                plain[(at / unit) as usize..=((at + n - 1) / unit) as usize].fill(set);
            }
            let is = |b: u64| plain[(b / unit) as usize];
            let mut seen = vec![false; len as usize];
            let mut last = None;
            for (at, n) in bits.runs() {
                assert!(n > 0 && last.is_none_or(|l| at > l), "two together are one");
                last = Some(at + n);
                seen[at as usize..(at + n) as usize].fill(true);
            }
            assert!((0..len).all(|b| seen[b as usize] == is(b)));
            assert_eq!(bits.count(), plain.iter().filter(|p| **p).count() as u64 * unit);
            let (at, end) = (rng.below(len), rng.below(len + 5));
            let wanted = (at..end.min(len)).find(|&b| is(b));
            assert_eq!(bits.next(at, end).map(|r| r.0), wanted);
            let mut other = Bits::new(len, unit * 4).unwrap();
            other.add(&bits);
            assert!((0..len).all(|b| other.any(b, 1) == (b / (unit * 4) * (unit * 4)..(b / (unit * 4) + 1) * unit * 4).any(|b| b < len && is(b))));
        }
    }

    #[test]
    fn a_track_loses_nothing_however_the_backup_ends() {
        let marks = |t: &Track| t.now().runs().collect::<Vec<_>>();
        let t = Track::new(Bits::new(160, 16).unwrap());
        t.mark(5, 1);
        t.mark(42, 1);
        assert_eq!(t.freeze().unwrap().runs().count(), 2);
        assert!(t.freeze().is_err());
        t.mark(90, 1);
        t.end(Advance::No, None, false);
        assert_eq!(marks(&t), [(0, 16), (32, 16), (80, 16)]);
        t.freeze().unwrap();
        t.mark(100, 1);
        let mut left = Bits::new(160, 32).unwrap();
        left.set(40, 1);
        t.end(Advance::No, Some(&left), false);
        assert_eq!(marks(&t), [(32, 16), (96, 16)]);
        t.freeze().unwrap();
        t.mark(70, 1);
        t.end(Advance::Yes, None, false);
        assert_eq!(marks(&t), [(64, 16)]);
        t.freeze().unwrap();
        t.end(Advance::No, Some(&left), true);
        assert_eq!(marks(&t), [(32, 32)]);
    }
}
