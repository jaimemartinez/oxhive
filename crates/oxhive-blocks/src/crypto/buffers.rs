// Own
//! What encrypted bytes pass through between a file and whoever reads and writes them: some buffers for all the disks of the program, used again and again.
//! They begin at a page, so a drive takes from them without another copy. Those that were not needed for a while go, so a disk at rest has none.

use super::hidden::Room;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The most that is read or written at once, and the size of each one. Only the pages that something was put in take memory.
pub const PIECE: usize = 1 << 20;
const MOST: usize = 64;
/// How often those that are not needed are looked for.
const TURN: Duration = Duration::from_secs(1);

struct Pool {
    /// The last one that was given back is the first to be used, so those that nobody needs stay at the beginning.
    free: Vec<Room>,
    /// The fewest that there were since the last turn: that many were not needed.
    spare: usize,
    /// When somebody last looked. None: nobody does.
    looked: Option<Instant>,
}

static POOL: Mutex<Pool> = Mutex::new(Pool { free: Vec::new(), spare: 0, looked: None });

fn pool() -> MutexGuard<'static, Pool> {
    POOL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Lends one, with whatever is in it: only encrypted bytes, which the file has too.
pub fn with<T>(f: impl FnOnce(&mut [u8]) -> T) -> T {
    let mut p = pool();
    let one = p.free.pop();
    p.spare = p.spare.min(p.free.len());
    drop(p);
    let mut one = one.unwrap_or_else(|| Room::plain(PIECE));
    let done = f(one.bytes_mut());
    give_back(one);
    done
}

fn give_back(one: Room) {
    let mut p = pool();
    if p.free.len() >= MOST {
        drop(p);
        return;
    }
    p.free.push(one);
    // A program that goes on in a child of its own leaves its threads behind.
    if p.looked.is_some_and(|at| at.elapsed() < 5 * TURN) {
        return;
    }
    p.looked = Some(Instant::now());
    p.spare = 0;
    drop(p);
    if std::thread::Builder::new().name("buffers".into()).stack_size(64 << 10).spawn(look).is_err() {
        let mut p = pool();
        p.looked = None;
        let all = std::mem::take(&mut p.free);
        drop(p);
        drop(all);
    }
}

fn look() {
    loop {
        std::thread::sleep(TURN);
        let mut p = pool();
        let spare = p.spare.min(p.free.len());
        let gone: Vec<Room> = p.free.drain(..spare).collect();
        p.spare = p.free.len();
        let over = p.free.is_empty();
        p.looked = (!over).then(Instant::now);
        drop(p);
        drop(gone);
        if over {
            return;
        }
    }
}

/// How many are kept, and whether somebody still looks after them.
#[cfg(test)]
pub fn kept() -> (usize, bool) {
    let p = pool();
    (p.free.len(), p.looked.is_some())
}

#[test]
fn as_many_as_are_needed_at_once() {
    // One inside another, as so many requests at the same time.
    fn deep(n: usize) {
        with(|b| {
            assert!(b.len() == PIECE && (b.as_ptr() as usize).is_multiple_of(4096));
            b[n] = 1;
            if n > 0 {
                deep(n - 1);
            }
        });
    }
    deep(2 * MOST);
    assert!(kept().0 <= MOST);
}
