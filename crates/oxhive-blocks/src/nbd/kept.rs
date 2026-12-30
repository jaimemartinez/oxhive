// Own
//! What the server has answered and no flush has covered. If the connection is lost, whoever is there afterwards may not have it: it is written again before
//! anything else.

use super::client::{Client, Fault};
use super::proto::{Mode, can, cmd, flag};
use crate::Error;
use crate::error::code::EIO;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The most that is kept, in bytes. A flush makes room from the half on. More of it was not faster in any measure.
pub const MOST: usize = 16 << 20;
/// What one takes besides its data, more or less.
const EACH: usize = 64;
/// How many are written again at the same time.
const AT_ONCE: usize = 16;

/// A change, as it is asked for.
#[derive(Clone, Copy)]
pub enum What<'a> {
    Data(&'a [u8]),
    Order { kind: u16, len: u64, flags: u16 },
}

enum Item {
    Data(u64, Box<[u8]>),
    Order { kind: u16, at: u64, len: u64, flags: u16 },
}

impl Item {
    fn place(&self) -> (u64, u64) {
        match self {
            Self::Data(at, b) => (*at, b.len() as u64),
            Self::Order { at, len, .. } => (*at, *len),
        }
    }

    fn size(&self) -> usize {
        if let Self::Data(_, b) = self { b.len() + EACH } else { EACH }
    }

    fn send(&self, c: &Client) -> std::result::Result<(), Fault> {
        match self {
            Self::Data(at, b) => {
                let most = c.most() as usize;
                b.chunks(most).enumerate().try_for_each(|(i, b)| c.write(at + (i * most) as u64, b, 0))
            }
            Self::Order { kind, at, len, flags } => {
                let most = if c.mode == Mode::Extended { u64::MAX } else { 1 << 30 };
                let (mut at, mut left) = (*at, *len);
                while left > 0 {
                    let now = left.min(most);
                    match c.order(*kind, at, now, *flags) {
                        // It only gives room back: without it nothing is lost.
                        Err(Fault::Said(_)) if *kind == cmd::TRIM => return Ok(()),
                        r => r?,
                    }
                    at += now;
                    left -= now;
                }
                Ok(())
            }
        }
    }
}

#[derive(PartialEq, Eq, Debug)]
pub enum Added {
    Yes,
    /// The connection that answered it is not the one of now: it has to be asked again.
    Again,
    Full,
}

#[derive(Default)]
struct State {
    /// How many have been answered, and how many of these are safe. The list has the rest, in the order of their answers.
    answered: u64,
    safe: u64,
    list: VecDeque<Item>,
    bytes: usize,
    /// How many of them came after the last flush was asked for.
    since: usize,
    /// Some could not be made safe. No flush is good after that: whoever missed one error would believe the next one.
    lost: bool,
}

impl State {
    fn all_safe(&mut self) {
        self.safe = self.answered;
        // With its memory.
        self.list = VecDeque::new();
        self.bytes = 0;
        self.since = 0;
    }
}

pub struct Kept {
    /// `None`: they are only counted, so that somebody is told.
    most: Option<usize>,
    /// Which connection this is. It only changes with the lock.
    era: AtomicU64,
    state: Mutex<State>,
}

impl Kept {
    pub fn new(most: Option<usize>) -> Self {
        Self { most, era: AtomicU64::new(0), state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whoever asks for something looks at it with the connection in the hand and before asking.
    pub fn era(&self) -> u64 {
        self.era.load(SeqCst)
    }

    /// One that was answered in that era.
    pub fn add(&self, era: u64, at: u64, what: What) -> Added {
        let mut s = self.state();
        if era != self.era() {
            return Added::Again;
        }
        if s.lost {
            return Added::Yes;
        }
        if let Some(most) = self.most {
            let size = EACH + if let What::Data(b) = what { b.len() } else { 0 };
            if s.bytes + size > most {
                return Added::Full;
            }
            s.bytes += size;
            s.since += size;
            s.list.push_back(match what {
                What::Data(b) => Item::Data(at, b.into()),
                // To be quick or nothing is for who asked. Now it has to be done.
                What::Order { kind, len, flags } => Item::Order { kind, at, len, flags: flags & !flag::FAST },
            });
        }
        s.answered += 1;
        Added::Yes
    }

    /// It is time to begin to make room: a half has been kept since the last flush was asked for, by whoever it was.
    pub fn is_half(&self) -> bool {
        self.most.is_some_and(|most| self.state().since > most / 2)
    }

    /// What a flush that is asked for now is good for. It has to be asked for.
    pub fn mark(&self) -> (u64, u64) {
        let mut s = self.state();
        s.since = 0;
        (self.era(), s.answered)
    }

    /// That flush was answered. False if the connection is another by now: then all that there was has been written again.
    pub fn cover(&self, (era, upto): (u64, u64)) -> bool {
        let mut s = self.state();
        if era != self.era() {
            return false;
        }
        while s.safe < upto {
            s.safe += 1;
            if let Some(item) = s.list.pop_front() {
                s.bytes -= item.size();
            }
        }
        if s.list.is_empty() {
            s.list = VecDeque::new();
        }
        true
    }

    /// They cannot be made safe. Every flush says it from now on.
    pub fn lose(&self) {
        let mut s = self.state();
        s.lost = true;
        s.all_safe();
    }

    /// Whether something is not safe yet, or never will be.
    pub fn is_wanting(&self) -> bool {
        let s = self.state();
        s.lost || s.safe < s.answered
    }

    pub fn is_lost(&self) -> bool {
        self.state().lost
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.state().bytes
    }

    /// A new connection, that nobody else uses yet: writes in it all that there was, and makes it safe. If it is lost too, all is still here for the next.
    pub fn replay(&self, c: &Client) -> std::result::Result<(), Fault> {
        let mut s = self.state();
        self.era.fetch_add(1, SeqCst);
        if s.safe == s.answered {
            return Ok(());
        }
        let flush = || if c.info.flags & can::FLUSH == 0 { Ok(()) } else { c.order(cmd::FLUSH, 0, 0, 0) };
        let done = if self.most.is_some() { again(c, &s.list).and_then(|()| flush()).map(|()| true) } else { Ok(false) };
        match done {
            Err(Fault::Broken(why)) => return Err(Fault::Broken(why)),
            Ok(true) => {}
            Ok(false) | Err(Fault::Said(_)) => s.lost = true,
        }
        s.all_safe();
        Ok(())
    }
}

/// In their order, though those that do not touch each other go together.
fn again(c: &Client, list: &VecDeque<Item>) -> std::result::Result<(), Fault> {
    let mut left = list.iter().peekable();
    while left.peek().is_some() {
        let (mut taken, mut now) = (BTreeMap::new(), Vec::new());
        while let Some(item) = left.next_if(|i| now.len() < 1024 && is_apart(&taken, i.place())) {
            let (at, len) = item.place();
            taken.insert(at, at + len);
            now.push(item);
        }
        let next = AtomicUsize::new(0);
        let work = || -> std::result::Result<(), Fault> {
            while let Some(item) = now.get(next.fetch_add(1, Relaxed)) {
                item.send(c)?;
            }
            Ok(())
        };
        std::thread::scope(|t| {
            // One that cannot begin is not missed: this one does the work too.
            let others: Vec<_> = (1..now.len().min(AT_ONCE)).filter_map(|_| std::thread::Builder::new().spawn_scoped(t, work).ok()).collect();
            let mut all = vec![work()];
            all.extend(others.into_iter().map(|o| o.join().unwrap_or_else(|_| Err(Fault::Broken("a thread ended".into())))));
            // One that is broken can be tried again, whatever the others say.
            let worst = all.iter().position(|r| matches!(r, Err(Fault::Broken(_)))).or_else(|| all.iter().position(|r| r.is_err()));
            worst.map_or(Ok(()), |i| all.swap_remove(i))
        })?;
    }
    Ok(())
}

/// Whether nothing of `taken`, from where until where, touches it.
fn is_apart(taken: &BTreeMap<u64, u64>, (at, len): (u64, u64)) -> bool {
    taken.range(..at + len.max(1)).next_back().is_none_or(|(_, end)| *end <= at)
}

/// For whoever asks for a flush after [`Kept::is_lost`].
pub fn error() -> Error {
    let why = "The connection to the server was lost with writes that no flush had covered, and they could not be written again";
    Error::new(EIO, why)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flush_is_good_for_what_was_answered_before_it() {
        let k = Kept::new(Some(3 * (EACH + 100)));
        let add = |at| k.add(0, at, What::Data(&[1; 100]));
        assert_eq!([add(0), add(100)], [Added::Yes, Added::Yes]);
        let mark = k.mark();
        assert_eq!([add(200), add(300)], [Added::Yes, Added::Full]);
        assert!(k.cover(mark));
        assert_eq!(k.bytes(), EACH + 100);
        assert_eq!(k.state().list[0].place(), (200, 100));
        // One that comes late, after a newer one, takes nothing more away.
        assert!(k.cover(mark) && k.cover((0, 1)));
        assert_eq!(k.bytes(), EACH + 100);
        assert!(k.cover(k.mark()));
        assert_eq!((k.bytes(), k.state().list.capacity()), (0, 0));
        assert_eq!(k.add(1, 0, What::Data(&[1])), Added::Again);
        assert!(!k.cover((1, 9)) && !k.is_lost() && !k.is_wanting());
        k.lose();
        assert_eq!((k.add(0, 0, What::Data(&[1])), k.bytes()), (Added::Yes, 0));
        assert!(k.is_lost() && k.is_wanting() && k.is_lost());
    }

    #[test]
    fn only_those_that_do_not_touch_go_together() {
        let taken = BTreeMap::from([(100, 200), (300, 400)]);
        for place in [(0, 100), (200, 100), (400, 5)] {
            assert!(is_apart(&taken, place), "{place:?}");
        }
        for place in [(0, 101), (150, 10), (199, 1), (200, 101), (50, 900)] {
            assert!(!is_apart(&taken, place), "{place:?}");
        }
        assert!(is_apart(&BTreeMap::new(), (0, 5)));
    }
}
