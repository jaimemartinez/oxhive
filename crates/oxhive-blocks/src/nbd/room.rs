// Own
//! The memory for the data of all the connections together. Whoever finds no room waits for its turn. A connection whose other side takes
//! nothing and gives nothing while it holds memory that others wait for is cut: otherwise a few could stop the rest for ever.

use super::stream::Stream;
use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// What is kept to be used again, so that memory is not asked for with each request.
const SPARE: usize = 8 << 20;
const PAGE: usize = 4096;
/// Until here all the connections together take memory without looking. From here on, a large request waits a moment for that of another: a disk that is
/// fast gives it back at once, and to hold more would not make it faster; with one that is slow the moment is nothing.
const EASY: usize = 8 << 20;
const LARGE: usize = 256 << 10;
const MOMENT: Duration = Duration::from_millis(1);

pub struct Room {
    most: usize,
    patience: Duration,
    born: Instant,
    state: Mutex<State>,
    freed: Condvar,
}

#[derive(Default)]
struct State {
    used: usize,
    /// Whoever came first goes first: many small ones do not keep a large one waiting.
    queue: VecDeque<u64>,
    /// How many wait a moment before they take more.
    slow: usize,
    turn: u64,
    spare: Vec<Vec<u8>>,
    spared: usize,
    pulses: Vec<Arc<Pulse>>,
}

/// How a connection is doing.
pub struct Pulse {
    stream: Arc<dyn Stream>,
    holds: AtomicUsize,
    /// When it began to wait for the other side, in milliseconds and never 0. 0: it does not.
    receiving: AtomicU64,
    sending: AtomicU64,
}

/// Which way it waits.
#[derive(Clone, Copy)]
pub enum Way {
    In,
    Out,
}

impl Pulse {
    fn clock(&self, way: Way) -> &AtomicU64 {
        match way {
            Way::In => &self.receiving,
            Way::Out => &self.sending,
        }
    }
}

impl Room {
    pub fn new(most: usize, patience: Duration) -> Arc<Self> {
        Arc::new(Self { most, patience, born: Instant::now(), state: Mutex::default(), freed: Condvar::new() })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn now(&self) -> u64 {
        self.born.elapsed().as_millis() as u64 + 1
    }

    pub fn enter(self: &Arc<Self>, stream: Arc<dyn Stream>) -> Guest {
        let pulse = Arc::new(Pulse { stream, holds: AtomicUsize::new(0), receiving: AtomicU64::new(0), sending: AtomicU64::new(0) });
        self.lock().pulses.push(pulse.clone());
        Guest { room: self.clone(), pulse }
    }

    /// Gives back to the system what nobody uses.
    pub fn trim(&self) {
        let spare = {
            let mut s = self.lock();
            s.spared = 0;
            std::mem::take(&mut s.spare)
        };
        drop(spare);
    }

    pub fn used(&self) -> usize {
        self.lock().used
    }

    fn fits(&self, s: &State, len: usize) -> bool {
        s.used == 0 || s.used + len <= self.most
    }

    fn cut_the_stuck(&self, s: &State) {
        let now = self.now();
        for p in &s.pulses {
            let stuck = [&p.receiving, &p.sending].into_iter().any(|c| match c.load(Relaxed) {
                0 => false,
                since => now.saturating_sub(since) >= self.patience.as_millis() as u64,
            });
            if stuck && p.holds.load(Relaxed) > 0 {
                p.stream.hang();
            }
        }
    }
}

/// A connection in the room.
pub struct Guest {
    room: Arc<Room>,
    pulse: Arc<Pulse>,
}

impl Guest {
    /// `len` bytes, whose content is anything that was there before.
    pub fn take(&self, len: usize) -> Lease<'_> {
        let size = len.next_multiple_of(PAGE).max(PAGE);
        let mut s = self.room.lock();
        if size >= LARGE && s.used > 0 && s.used + size > EASY {
            let until = Instant::now() + MOMENT;
            s.slow += 1;
            while s.used > 0 && s.used + size > EASY {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                s = self.room.freed.wait_timeout(s, left).unwrap_or_else(PoisonError::into_inner).0;
            }
            s.slow -= 1;
        }
        if !s.queue.is_empty() || !self.room.fits(&s, size) {
            let mine = s.turn;
            s.turn += 1;
            s.queue.push_back(mine);
            while s.queue.front() != Some(&mine) || !self.room.fits(&s, size) {
                let step = self.room.patience.clamp(Duration::from_millis(10), Duration::from_secs(1));
                s = self.room.freed.wait_timeout(s, step).unwrap_or_else(PoisonError::into_inner).0;
                self.room.cut_the_stuck(&s);
            }
            s.queue.pop_front();
            // There may be room for the next one too.
            self.room.freed.notify_all();
        }
        // One that is not much larger, so that small requests do not go away with the large ones.
        let found = s.spare.iter().rposition(|b| b.len() >= size && b.len() <= size * 4);
        let bytes = found.map(|i| s.spare.swap_remove(i));
        if let Some(b) = &bytes {
            s.spared -= b.len();
        }
        let counted = bytes.as_ref().map_or(size, Vec::len);
        s.used += counted;
        drop(s);
        self.pulse.holds.fetch_add(counted, Relaxed);
        Lease { guest: self, bytes: bytes.unwrap_or_else(|| vec![0; size]), len }
    }

    /// Now it waits for the other side, or something has just moved.
    pub fn waits(&self, way: Way) {
        self.pulse.clock(way).store(self.room.now(), Relaxed);
    }

    pub fn goes_on(&self, way: Way) {
        self.pulse.clock(way).store(0, Relaxed);
    }

    pub fn room(&self) -> &Arc<Room> {
        &self.room
    }
}

impl Drop for Guest {
    fn drop(&mut self) {
        let last = {
            let mut s = self.room.lock();
            s.pulses.retain(|p| !Arc::ptr_eq(p, &self.pulse));
            s.pulses.is_empty()
        };
        if last {
            self.room.trim();
        }
    }
}

pub struct Lease<'a> {
    guest: &'a Guest,
    bytes: Vec<u8>,
    len: usize,
}

impl Deref for Lease<'_> {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl DerefMut for Lease<'_> {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.bytes[..self.len]
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        let size = bytes.len();
        self.guest.pulse.holds.fetch_sub(size, Relaxed);
        let mut s = self.guest.room.lock();
        s.used -= size;
        let rest = if s.spared + size <= SPARE {
            s.spared += size;
            s.spare.push(bytes);
            None
        } else {
            Some(bytes)
        };
        let waited = !s.queue.is_empty() || s.slow > 0;
        drop(s);
        drop(rest);
        if waited {
            self.guest.room.freed.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::stream::pair;
    use super::*;

    #[test]
    fn the_first_that_waits_is_the_first_served_and_nobody_goes_over() {
        let room = Room::new(64 << 10, Duration::from_secs(60));
        let (a, _b) = pair().unwrap();
        let guest = room.enter(Arc::new(a));
        let order = Mutex::new(Vec::new());
        std::thread::scope(|s| {
            let held = guest.take(60 << 10);
            // The first fills the room, so that the second is served only when it has written down its turn and left.
            for (i, len) in [64 << 10, 4 << 10].into_iter().enumerate() {
                let (guest, order) = (&guest, &order);
                s.spawn(move || {
                    let l = guest.take(len);
                    order.lock().unwrap().push(i);
                    std::thread::sleep(Duration::from_millis(20));
                    drop(l);
                });
                while room.lock().queue.len() <= i {
                    std::thread::yield_now();
                }
            }
            assert_eq!(room.used(), 60 << 10, "the small one has to wait behind the large one");
            drop(held);
        });
        assert_eq!(*order.lock().unwrap(), [0, 1]);
        assert_eq!(room.used(), 0);
    }

    #[test]
    fn a_large_one_waits_only_a_moment_for_memory_that_is_being_used() {
        let room = Room::new(64 << 20, Duration::from_secs(60));
        let (a, _b) = pair().unwrap();
        let guest = room.enter(Arc::new(a));
        let held = guest.take(EASY);
        // Nobody gives it back: it takes more. A small one does not even look.
        let began = Instant::now();
        drop(guest.take(LARGE));
        assert!(began.elapsed() >= MOMENT);
        drop(guest.take(PAGE));
        std::thread::scope(|s| {
            s.spawn(|| drop(held));
            assert_eq!(guest.take(LARGE).len(), LARGE);
        });
        assert_eq!((room.used(), room.lock().slow), (0, 0));
    }

    #[test]
    fn more_than_all_the_room_goes_alone() {
        let room = Room::new(4096, Duration::from_secs(60));
        let (a, _b) = pair().unwrap();
        let guest = room.enter(Arc::new(a));
        assert_eq!(guest.take(1 << 20).len(), 1 << 20);
        room.trim();
        assert!(room.lock().spare.is_empty());
    }

    #[test]
    fn when_the_last_one_leaves_nothing_is_kept() {
        let room = Room::new(1 << 20, Duration::from_secs(60));
        let ((a, _b), (c, _d)) = (pair().unwrap(), pair().unwrap());
        let (one, other) = (room.enter(Arc::new(a)), room.enter(Arc::new(c)));
        drop(one.take(PAGE));
        drop(one);
        assert_eq!(room.lock().spared, PAGE);
        drop(other);
        assert!(room.lock().spare.is_empty() && room.lock().spared == 0);
    }

    #[test]
    fn whoever_holds_memory_and_does_not_move_is_cut_only_when_others_need_it() {
        let room = Room::new(8192, Duration::from_millis(30));
        let ((a, far), (c, _d)) = (pair().unwrap(), pair().unwrap());
        let stuck = room.enter(Arc::new(a));
        let other = room.enter(Arc::new(c));
        let held = stuck.take(8192);
        stuck.waits(Way::In);
        std::thread::sleep(Duration::from_millis(60));
        assert!(!far.gone(), "nobody needed it");
        std::thread::scope(|s| {
            s.spawn(|| drop(other.take(8192)));
            let mut b = [0; 1];
            assert_eq!(Stream::receive(&far, &mut b).unwrap(), 0);
            drop(held);
        });
    }
}
