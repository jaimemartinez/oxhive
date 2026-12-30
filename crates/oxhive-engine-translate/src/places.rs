// Own
//! Which instruction of the guest each place of the generated code is of. **Whoever looks takes no lock**: it is the handler of a signal, that may have stopped anybody anywhere. What is in the table never moves; it grows by parts, each one as large as all those before it.
#![allow(unsafe_code)]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};

/// A point of a region, in eight bytes: three bits of flags below where it is in it, and how far its instruction is from the first one.
#[derive(Clone, Copy)]
pub(crate) struct Small {
    pub host: u32,
    pub pc: i32,
}

/// A region.
pub(crate) struct Found<'a> {
    pub host: u32,
    pub pc: u64,
    pub points: &'a [Small],
}

#[derive(Default)]
struct Slot {
    host: AtomicU32,
    count: AtomicU32,
    pc: AtomicU64,
    points: AtomicPtr<Small>,
    gone: AtomicBool,
}

const FIRST: usize = 256;
const PARTS: usize = 20;

#[derive(Default)]
pub(crate) struct Places {
    parts: [OnceLock<Box<[Slot]>>; PARTS],
    len: AtomicUsize,
}

/// In which part the region `n` is, and where in it.
fn part(n: usize) -> (usize, usize) {
    let k = (n / FIRST + 1).ilog2() as usize;
    (k, n - ((1 << k) - 1) * FIRST)
}

impl Places {
    fn slot(&self, n: usize) -> Option<&Slot> {
        let (k, i) = part(n);
        self.parts.get(k)?.get()?.get(i)
    }

    pub fn len(&self) -> usize {
        self.len.load(Ordering::Acquire)
    }

    /// One more, that is after all the others in the code. Only one thread at a time, and before anybody can run it.
    pub fn push(&self, host: u32, pc: u64, points: Box<[Small]>) {
        let n = self.len.load(Ordering::Relaxed);
        let (k, i) = part(n);
        let of = self.parts.get(k).expect("there are more regions than fit in the code").get_or_init(|| (0..FIRST << k).map(|_| Slot::default()).collect());
        let s = &of[i];
        s.host.store(host, Ordering::Relaxed);
        s.pc.store(pc, Ordering::Relaxed);
        s.gone.store(false, Ordering::Relaxed);
        s.count.store(points.len() as u32, Ordering::Relaxed);
        s.points.store(Box::into_raw(points).cast(), Ordering::Relaxed);
        // From here on it is seen.
        self.len.store(n + 1, Ordering::Release);
    }

    /// It is not to be run any more. Whether that is new.
    pub fn throw_away(&self, n: usize) -> bool {
        n < self.len() && self.slot(n).is_some_and(|s| !s.gone.swap(true, Ordering::SeqCst))
    }

    /// The region where this place of the code is, or the last one before it.
    pub fn find(&self, at: u32) -> Option<Found<'_>> {
        let (mut from, mut to) = (0, self.len());
        while from < to {
            let half = from + (to - from) / 2;
            if self.slot(half)?.host.load(Ordering::Relaxed) <= at { from = half + 1 } else { to = half }
        }
        let s = self.slot(from.checked_sub(1)?)?;
        // SAFETY: `push` put there a list of this length before it said that there was one more, and only `clear` gives it back.
        let points = unsafe { std::slice::from_raw_parts(s.points.load(Ordering::Relaxed), s.count.load(Ordering::Relaxed) as usize) };
        Some(Found { host: s.host.load(Ordering::Relaxed), pc: s.pc.load(Ordering::Relaxed), points })
    }

    /// Forgets all of them.
    ///
    /// # Safety
    /// No thread is in the generated code, nor in a handler that stopped it there, nor comes to it meanwhile.
    pub unsafe fn clear(&self) {
        let len = self.len.swap(0, Ordering::SeqCst);
        for s in (0..len).filter_map(|n| self.slot(n)) {
            let points = std::ptr::slice_from_raw_parts_mut(s.points.swap(std::ptr::null_mut(), Ordering::Relaxed), s.count.load(Ordering::Relaxed) as usize);
            // SAFETY: what `push` took from a box, only once: the pointer is not there any more. Nobody has what `find` gave.
            drop(unsafe { Box::from_raw(points) });
        }
    }
}

impl Drop for Places {
    fn drop(&mut self) {
        // SAFETY: nobody else has it.
        unsafe { self.clear() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_are_one_after_another() {
        let mut next = (0, 0);
        for n in 0..FIRST * 31 {
            assert_eq!(part(n), next);
            next = if next.1 + 1 == FIRST << next.0 { (next.0 + 1, 0) } else { (next.0, next.1 + 1) };
        }
    }

    #[test]
    fn each_place_is_found_while_others_come() {
        let p = Places::default();
        assert!(p.find(5).is_none());
        std::thread::scope(|s| {
            s.spawn(|| (0..5000u32).for_each(|n| p.push(16 + n * 16, n as u64, Box::new([Small { host: n, pc: 1 }]))));
            s.spawn(|| {
                while p.len() < 5000 {
                    let n = p.len() as u32;
                    if n > 0 {
                        let f = p.find(16 + (n - 1) * 16 + 7).unwrap();
                        assert_eq!((f.host, f.pc, f.points[0].host), (n * 16, n as u64 - 1, n - 1));
                    }
                }
            });
        });
        assert!(p.find(15).is_none() && p.throw_away(3) && !p.throw_away(3) && p.find(16 * 4).unwrap().pc == 3 && !p.throw_away(5000));
        // SAFETY: nobody else has it.
        unsafe { p.clear() };
        assert!(p.find(100).is_none());
        p.push(32, 9, Box::new([]));
        let f = p.find(40).unwrap();
        assert!(f.pc == 9 && f.points.is_empty() && p.throw_away(0));
    }
}
