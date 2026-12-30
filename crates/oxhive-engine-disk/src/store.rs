// Own
//! The memory of a disk for what goes between its drive and the guest. There is so much and no more ([`CEILING`]), however many requests there are and whoever does them, and what is not used
//! goes back to the system.
//!
//! Who cannot wait gets none if there is none left. The rest wait in the order in which they came, so that small ones that never cease do not leave a large one without.
use crate::aio::Buffer;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The sizes that there are. The last one is so that a drive sees one long request, and not several that wait for one another.
pub const SMALL: usize = 16 << 10;
pub const LARGE: usize = 256 << 10;
pub const WHOLE: usize = 1 << 20;
pub const CEILING: usize = 4 << 20;
/// What nobody needed for so long goes back to the system.
pub const REST: Duration = Duration::from_millis(500);

const SIZES: [usize; 3] = [SMALL, LARGE, WHOLE];
fn kind_of(len: usize) -> usize {
    SIZES.iter().position(|size| len <= *size).unwrap_or(SIZES.len() - 1)
}

#[derive(Default)]
struct Free {
    all: Vec<Buffer>,
    /// The fewest that there were since the last rest: so many were of no use.
    least: usize,
}

struct Have {
    free: [Free; SIZES.len()],
    /// Of all, those that somebody has too.
    bytes: usize,
    rested: Instant,
    /// The number for the next that waits, and which one goes now.
    next: u64,
    turn: u64,
}

pub struct Store {
    have: Mutex<Have>,
    more: Condvar,
}

impl Default for Store {
    fn default() -> Store {
        Store { have: Mutex::new(Have { free: Default::default(), bytes: 0, rested: Instant::now(), next: 0, turn: 0 }), more: Condvar::new() }
    }
}

impl Have {
    /// None if it would be too much. An error if the system has no memory.
    fn take(&mut self, len: usize) -> std::io::Result<Option<Buffer>> {
        let kind = kind_of(len);
        let free = &mut self.free[kind];
        let mut buffer = match free.all.pop() {
            Some(buffer) => {
                free.least = free.least.min(free.all.len());
                buffer
            }
            None => {
                // Those of the other sizes leave their place, the longest ones first: if that is not enough they stay.
                let others: usize = self.free.iter().zip(SIZES).map(|(f, size)| f.all.len() * size).sum();
                if self.bytes - others + SIZES[kind] > CEILING {
                    return Ok(None);
                }
                for (other, size) in self.free.iter_mut().zip(SIZES).rev() {
                    while self.bytes + SIZES[kind] > CEILING && other.all.pop().is_some() {
                        self.bytes -= size;
                    }
                    other.least = other.least.min(other.all.len());
                }
                let buffer = Buffer::new(SIZES[kind])?;
                self.bytes += SIZES[kind];
                buffer
            }
        };
        buffer.resize(len);
        Ok(Some(buffer))
    }
}

impl Store {
    fn have(&self) -> MutexGuard<'_, Have> {
        self.have.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// Memory for `len` bytes, that are not more than `WHOLE`, if there is now. What was in it before is still there.
    pub fn now(&self, len: usize) -> Option<Buffer> {
        let mut h = self.have();
        if h.turn != h.next {
            return None;
        }
        h.take(len).ok().flatten()
    }
    /// The same, but it waits for it. Whoever calls has no other, nor any lock.
    pub fn wait(&self, len: usize) -> std::io::Result<Lent<'_>> {
        let mut h = self.have();
        let mine = h.next;
        h.next += 1;
        let got = loop {
            if h.turn == mine
                && let Some(got) = h.take(len).transpose()
            {
                break got;
            }
            h = self.more.wait(h).unwrap_or_else(PoisonError::into_inner);
        };
        h.turn += 1;
        if h.turn != h.next {
            self.more.notify_all();
        }
        drop(h);
        Ok(Lent { store: self, buffer: Some(got?) })
    }
    pub fn back(&self, buffer: Buffer) {
        let mut h = self.have();
        h.free[kind_of(buffer.room())].all.push(buffer);
        if h.turn != h.next {
            self.more.notify_all();
        }
    }
    /// Whether there is something to give back sooner or later.
    pub fn keeps(&self) -> bool {
        self.have().free.iter().any(|f| !f.all.is_empty())
    }
    /// Gives back what was of no use since the last time, if it is long ago.
    pub fn rest(&self) {
        let mut h = self.have();
        if h.rested.elapsed() < REST {
            return;
        }
        h.rested = Instant::now();
        let mut gone = Vec::new();
        for kind in 0..SIZES.len() {
            let free = &mut h.free[kind];
            let from = free.all.len() - free.least.min(free.all.len());
            let before = gone.len();
            gone.extend(free.all.drain(from..));
            free.least = free.all.len();
            h.bytes -= (gone.len() - before) * SIZES[kind];
        }
        // It goes back without the lock.
        drop(h);
    }
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.have().bytes
    }
}

/// One that comes back by itself, also if what it was for fails inside.
pub struct Lent<'a> {
    store: &'a Store,
    buffer: Option<Buffer>,
}
impl Lent<'_> {
    pub fn part(&mut self, len: usize) -> &mut [u8] {
        self.buffer.as_mut().map_or(&mut [], |b| {
            b.resize(len);
            b.as_mut_slice()
        })
    }
}
impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if let Some(buffer) = self.buffer.take() {
            self.store.back(buffer);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn there_is_so_much_and_no_more() {
        let store = Store::default();
        let all: Vec<Buffer> = std::iter::from_fn(|| store.now(LARGE)).collect();
        assert_eq!((all.len(), store.bytes()), (CEILING / LARGE, CEILING));
        assert!(store.now(1).is_none());
        for one in all {
            store.back(one);
        }
        // The large ones leave their place to the small ones.
        let all: Vec<Buffer> = std::iter::from_fn(|| store.now(SMALL)).collect();
        assert_eq!((all.len(), store.bytes()), (CEILING / SMALL, CEILING));
        for one in all {
            store.back(one);
        }
        // And both to those of a whole request, that has none until there is room for all of it.
        let mut all: Vec<Buffer> = std::iter::from_fn(|| store.now(WHOLE)).collect();
        assert_eq!((all.len(), store.bytes()), (CEILING / WHOLE, CEILING));
        store.back(all.pop().unwrap());
        let small = store.now(1).unwrap();
        assert!(store.now(WHOLE).is_none() && store.bytes() <= CEILING);
        store.back(small);
        all.extend(store.now(WHOLE));
        assert_eq!(all.len(), CEILING / WHOLE);
        for one in all {
            store.back(one);
        }
        assert!(store.keeps());
        // What was used since the last time stays for once.
        for _ in 0..2 {
            std::thread::sleep(REST);
            store.rest();
        }
        assert_eq!((store.keeps(), store.bytes()), (false, 0));
    }

    #[test]
    fn a_large_one_gets_its_turn_among_small_ones() {
        let store = Arc::new(Store::default());
        let mut small: Vec<Buffer> = std::iter::from_fn(|| store.now(SMALL)).collect();
        let s = store.clone();
        let large = std::thread::spawn(move || s.wait(LARGE).unwrap().part(LARGE).len());
        while store.have().next == 0 {
            std::thread::yield_now();
        }
        // While it waits nobody passes before it.
        store.back(small.pop().unwrap());
        assert!(store.now(1).is_none());
        for one in small {
            store.back(one);
        }
        assert_eq!(large.join().unwrap(), LARGE);
        assert!(store.bytes() <= CEILING);
    }

    #[test]
    fn many_at_once_all_get_theirs() {
        let store = Arc::new(Store::default());
        let all: Vec<_> = (0..64)
            .map(|n| {
                let s = store.clone();
                std::thread::spawn(move || {
                    for i in 0..200 {
                        let len = [512, LARGE, 512, WHOLE, SMALL][(n + i) % 5];
                        let mut lent = s.wait(len).unwrap();
                        lent.part(len).fill(n as u8);
                        assert!(lent.part(len).iter().all(|b| *b == n as u8), "nobody else has it");
                        assert!(s.bytes() <= CEILING);
                    }
                })
            })
            .collect();
        for one in all {
            one.join().unwrap();
        }
    }
}
