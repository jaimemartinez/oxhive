//! How long this node waits for the others and for its disk. A slow node is not a dead one, so the
//! limits grow with what is measured, always below what a lease can wait.

use crate::clock::{Moment, now};
use crate::identity::random_bytes;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::sync::watch;

/// A limit between a minimum and a maximum.
pub struct Limit {
    min: Duration,
    max: Duration,
    now: Mutex<Duration>,
}

impl Limit {
    pub fn new(min: Duration, max: Duration) -> Self {
        Self { min, max, now: Mutex::new(min) }
    }

    pub fn get(&self) -> Duration {
        *self.now.lock().unwrap()
    }

    pub fn max(&self) -> Duration {
        self.max
    }

    pub fn took(&self, d: Duration) {
        *self.now.lock().unwrap() = (d * 3).clamp(self.min, self.max);
    }

    pub fn late(&self) {
        let mut n = self.now.lock().unwrap();
        *n = (*n * 2).min(self.max);
    }
}

#[derive(Default)]
struct Disk {
    took: Duration,
    /// When the last write ended.
    ended: Option<Moment>,
    /// Writes under way and when each began.
    writing: HashMap<u64, Moment>,
    last: u64,
}

type Allow = Box<dyn Fn(bool) + Send + Sync>;

pub struct Pace {
    disk: Mutex<Disk>,
    /// What the answers to our requests for votes take.
    answers: Mutex<Duration>,
    /// Until when this node calls no election.
    hold: watch::Sender<Option<Moment>>,
    /// Tells consensus whether it may call them.
    allow: OnceLock<Allow>,
}

impl Default for Pace {
    fn default() -> Self {
        Self { disk: Default::default(), answers: Default::default(), hold: watch::Sender::new(None), allow: OnceLock::new() }
    }
}

/// Forgets a slow moment little by little.
fn settle(old: Duration, new: Duration) -> Duration {
    new.max(old / 2)
}

/// Longest wait between two elections, without the part at random. With the 2 to 4 s that a dead
/// leader takes to be noticed, it leaves time to renew a lease of 20 s.
const MAX_HOLD: Duration = Duration::from_millis(5500);

const LATELY: Duration = Duration::from_secs(60);

impl Pace {
    pub fn write_begins(&self) -> u64 {
        let mut d = self.disk.lock().unwrap();
        d.last += 1;
        let id = d.last;
        d.writing.insert(id, now());
        id
    }

    pub fn write_ends(&self, id: u64) {
        let mut d = self.disk.lock().unwrap();
        if let Some(t) = d.writing.remove(&id) {
            d.took = settle(d.took, t.until(now()));
            d.ended = Some(now());
        }
    }

    /// What the disk takes for each write, counting the ones that have not ended.
    pub fn disk(&self) -> Duration {
        let (d, now) = (self.disk.lock().unwrap(), now());
        d.writing.values().map(|t| t.until(now)).fold(d.took, Duration::max)
    }

    /// The same, to tell a person. Of a disk that has written nothing for a while nothing is known.
    pub fn disk_lately(&self) -> Duration {
        let d = self.disk.lock().unwrap();
        let old = d.ended.is_none_or(|t| t.until(now()) > LATELY);
        let under_way = d.writing.values().map(|t| t.until(now())).max().unwrap_or_default();
        if old { under_way } else { under_way.max(d.took) }
    }

    pub fn answered(&self, took: Duration) {
        let mut a = self.answers.lock().unwrap();
        *a = settle(*a, took);
    }

    /// A vote was saved. If nobody leads yet, whoever asked for it needs time to gather the rest and
    /// to save what it says first: another election now would only undo this one.
    pub fn voted(&self, leads: bool) {
        if leads {
            self.hold.send_replace(None);
        } else {
            let each = self.disk().max(*self.answers.lock().unwrap());
            self.hold(each * 4);
        }
    }

    /// Votes are asked for without a new term. A second question discards the answers to the first.
    pub fn asks(&self) {
        let each = *self.answers.lock().unwrap();
        self.hold(each * 2);
    }

    fn hold(&self, d: Duration) {
        let d = d.min(MAX_HOLD);
        // At random, or all of them would ask at once when it ends.
        let d = d + d / 2 * u32::from(random_bytes::<1>()[0]) / 255;
        let until = now().plus(d);
        self.hold.send_if_modified(|h| {
            let later = h.is_none_or(|h| h < until);
            if later {
                *h = Some(until);
                // Here and not only in `follow`, which may hear of it too late.
                self.allow(false);
            }
            later
        });
    }

    fn allow(&self, yes: bool) {
        if let Some(f) = self.allow.get() {
            f(yes);
        }
    }

    /// Allows elections again when each wait ends. `allow` is what tells consensus.
    pub async fn follow(&self, allow: Allow) {
        let _ = self.allow.set(allow);
        let mut hold = self.hold.subscribe();
        hold.mark_changed();
        loop {
            let left = hold.borrow_and_update().map_or(Duration::ZERO, |t| now().until(t));
            self.allow(left.is_zero());
            if left.is_zero() {
                let _ = hold.changed().await;
            } else {
                let _ = tokio::time::timeout(left, hold.changed()).await;
            }
        }
    }

    #[cfg(test)]
    fn may_elect(&self) -> bool {
        self.hold.borrow().is_none_or(|t| now().until(t).is_zero())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn limits_grow_up_to_their_maximum_and_come_back() {
        let l = Limit::new(1000 * MS, 3000 * MS);
        l.took(10 * MS);
        assert_eq!(l.get(), 1000 * MS);
        l.late();
        assert_eq!(l.get(), 2000 * MS);
        l.late();
        assert_eq!(l.get(), 3000 * MS);
        l.took(500 * MS);
        assert_eq!(l.get(), 1500 * MS);
    }

    #[test]
    fn a_slow_answer_holds_the_next_election_and_a_leader_frees_it() {
        let p = Pace::default();
        p.voted(false);
        assert!(p.may_elect(), "nothing is slow");
        p.answered(700 * MS);
        p.voted(false);
        let left = now().until(p.hold.borrow().unwrap());
        assert!(left > 2700 * MS && left <= 4200 * MS, "{left:?}");
        p.answered(3_600_000 * MS);
        p.voted(false);
        assert!(now().until(p.hold.borrow().unwrap()) <= MAX_HOLD * 3 / 2);
        p.voted(true);
        assert!(p.may_elect());
    }

    #[test]
    fn a_write_that_does_not_end_counts_already() {
        let p = Pace::default();
        let id = p.write_begins();
        std::thread::sleep(30 * MS);
        assert!(p.disk() >= 30 * MS);
        p.write_ends(id);
        assert!(p.disk() >= 30 * MS);
        let id = p.write_begins();
        p.write_ends(id);
        assert!(p.disk() < 30 * MS, "it is forgotten little by little");
        p.disk.lock().unwrap().took = 900 * MS;
        assert_eq!(p.disk_lately(), 900 * MS);
        p.disk.lock().unwrap().ended = None;
        assert_eq!((p.disk_lately(), p.disk()), (Duration::ZERO, 900 * MS), "old news is not told");
    }
}
