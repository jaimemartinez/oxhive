// Spec: docs/engine-specs/QUORUM.md
//! Several disks with the same content, as one: what is read is put to the vote, and what is written goes to all.
//!
//! What it does is in `docs/engine-specs/QUORUM.md`. What is not as in the original, on purpose:
//!
//! - An answer needs more votes than any other. In a tie nobody knows who is right, so nothing is given as good, and nothing is written over the others.
//! - Reading in order, one that missed a write is asked only if there is no other: what it has is old.
//! - A read waits for a write on the same place and the other way round, so a write that is on its way to some of them is not taken for damage.
//! - What cannot be written again after a vote is told.

use crate::again::Again;
use crate::bytes::{Bytes, Zeros};
use crate::door::{Door, Leave};
use crate::error::code::*;
use crate::error::{end, warn};
use crate::faulty::Places;
use crate::node::{Node, Preallocation, Status, status_above};
use crate::options::Object;
use crate::{Error, Result};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Mutex};

/// What is told to whoever watches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Report {
    /// One of them failed, or lost the vote (no error).
    Bad { child: usize, what: &'static str, error: Option<i32>, at: u64, len: u64 },
    /// There were not enough.
    Failure { at: u64, len: u64 },
}

pub type Tell = Box<dyn Fn(Report) + Send + Sync>;

/// How it was asked for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Rules {
    /// How many have to agree, or to do it.
    pub threshold: usize,
    /// The first that can be read, and no vote.
    pub in_order: bool,
    /// The program ends at the first difference.
    pub verify: bool,
    /// Who loses is written again.
    pub rewrite: bool,
}

struct Member {
    node: Arc<dyn Node>,
    /// It missed something that the others have.
    behind: AtomicBool,
}

pub struct Quorum {
    members: Vec<Member>,
    rules: Rules,
    writable: bool,
    len: u64,
    /// The options that were given.
    own: Object,
    places: Places,
    door: Door,
    tell: Mutex<Option<Tell>>,
    /// A tie was already told.
    told: AtomicBool,
}

/// Does `work` with each of `parts` at the same time, the first one here, and waits for all.
pub(crate) fn together<P: Send, R: Send>(parts: Vec<P>, work: impl Fn(usize, P) -> R + Sync) -> Vec<R> {
    let slots: Vec<Mutex<Option<P>>> = parts.into_iter().map(|p| Mutex::new(Some(p))).collect();
    let run = |i: usize| slots[i].lock().unwrap_or_else(|e| e.into_inner()).take().map(|p| work(i, p));
    let run = &run;
    std::thread::scope(|s| {
        let others: Vec<_> = (1..slots.len()).map(|i| std::thread::Builder::new().spawn_scoped(s, move || run(i)).ok()).collect();
        let mut done = vec![run(0)];
        for (i, other) in others.into_iter().enumerate() {
            done.push(match other {
                Some(t) => t.join().unwrap_or_else(|e| std::panic::resume_unwind(e)),
                // The system has no more threads now.
                None => run(i + 1),
            });
        }
        done.into_iter().flatten().collect()
    })
}

/// The error that most of them gave; in a tie, the one that came first to the last of them.
fn chosen(errors: &[i32]) -> i32 {
    let mut best = (0, EIO);
    let mut seen = Vec::new();
    for &e in errors {
        if !seen.contains(&e) {
            seen.push(e);
            let n = errors.iter().filter(|x| **x == e).count();
            if n >= best.0 {
                best = (n, e);
            }
        }
    }
    best.1
}

/// The lists of who answered the same, for those that answered.
fn versions(answers: &[(usize, &[u8])]) -> Vec<Vec<usize>> {
    let mut all: Vec<(&[u8], Vec<usize>)> = Vec::new();
    for &(who, bytes) in answers {
        match all.iter_mut().find(|v| v.0 == bytes) {
            Some(v) => v.1.push(who),
            None => all.push((bytes, vec![who])),
        }
    }
    all.into_iter().map(|v| v.1).collect()
}

/// Where the first difference is.
pub(crate) fn differs(a: &[u8], b: &[u8]) -> Option<usize> {
    if a == b { None } else { a.iter().zip(b).position(|(x, y)| x != y) }
}

impl Quorum {
    /// `nodes`: at least one, and all as long as the first.
    pub fn new(nodes: Vec<Arc<dyn Node>>, rules: Rules, writable: bool, own: Object) -> Result<Self> {
        let len = nodes.first().ok_or(Error::code(EINVAL))?.len();
        if nodes.iter().any(|n| n.len() != len) {
            return Err(Error::new(EIO, "Could not refresh total sector count: Input/output error"));
        }
        let members = nodes.into_iter().map(|node| Member { node, behind: AtomicBool::new(false) }).collect();
        Ok(Self { members, rules, writable, len, own, places: Places::default(), door: Door::default(), tell: Mutex::new(None), told: AtomicBool::new(false) })
    }

    pub fn tell(&self, tell: Tell) {
        *self.tell.lock().unwrap_or_else(|e| e.into_inner()) = Some(tell);
    }

    fn say(&self, report: Report) {
        if let Some(tell) = &*self.tell.lock().unwrap_or_else(|e| e.into_inner()) {
            tell(report);
        }
    }

    /// Says who is on each side, so that a person can look at each of them alone. Once: a guest reads many times.
    fn tie<'a>(&self, at: u64, len: u64, sides: impl Iterator<Item = &'a Vec<usize>>) {
        if self.told.swap(true, AcqRel) {
            return;
        }
        let side = |v: &Vec<usize>| v.iter().map(|i| format!("children.{i}")).collect::<Vec<_>>().join(" and ");
        let sides = sides.map(side).collect::<Vec<_>>().join(" against ");
        warn(format!("quorum: offset={at} bytes={len} as many say one thing as another, so none is given: {sides}"));
    }

    fn bad(&self, child: usize, what: &'static str, error: Option<i32>, at: u64, len: u64) {
        self.say(Report::Bad { child, what, error, at, len });
    }

    /// Whether enough of them did it. The others are behind from now on.
    fn enough(&self, what: &'static str, at: u64, len: u64, done: &[Result<()>]) -> Result<()> {
        let mut errors = Vec::new();
        for (i, e) in done.iter().enumerate().filter_map(|(i, r)| r.as_ref().err().map(|e| (i, e))) {
            self.bad(i, what, Some(e.code), at, len);
            errors.push(e.code);
        }
        if done.len() - errors.len() >= self.rules.threshold {
            for (m, _) in self.members.iter().zip(done).filter(|(_, r)| r.is_err()) {
                m.behind.store(true, Release);
            }
            return Ok(());
        }
        if what != "flush" {
            self.say(Report::Failure { at, len });
        }
        Err(Error::code(chosen(&errors)))
    }

    fn all(&self, what: &'static str, at: u64, len: u64, work: impl Fn(&dyn Node) -> Result<()> + Sync) -> Result<()> {
        if !self.writable {
            return Err(Error::code(EPERM));
        }
        let _place = self.places.take(at, at + len, true);
        let done = together(self.members.iter().collect(), |_, m: &Member| work(&*m.node));
        self.enough(what, at, len, &done)
    }

    fn read_in_order(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let mut last = Error::code(EIO);
        // What the good ones cannot give, nobody gives: old data would pass for new.
        let some = self.members.iter().any(|m| !m.behind.load(Acquire));
        for (i, m) in self.members.iter().enumerate().filter(|(_, m)| !some || !m.behind.load(Acquire)) {
            match m.node.read(at, into) {
                Ok(()) => return Ok(()),
                Err(e) => {
                    self.bad(i, "read", Some(e.code), at, into.len() as u64);
                    last = e;
                }
            }
        }
        Err(last)
    }

    fn read_by_vote(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let len = into.len() as u64;
        let mut others = vec![vec![0; into.len()]; self.members.len() - 1];
        let winner = {
            let buffers: Vec<&mut [u8]> = std::iter::once(&mut *into).chain(others.iter_mut().map(|b| &mut b[..])).collect();
            let done = together(buffers, |i, b| self.members[i].node.read(at, b));
            let of = |i: usize| if i == 0 { &*into } else { &others[i - 1][..] };
            let mut errors = Vec::new();
            let mut answers = Vec::new();
            for (i, r) in done.iter().enumerate() {
                match r {
                    Ok(()) => answers.push((i, of(i))),
                    Err(e) => {
                        self.bad(i, "read", Some(e.code), at, len);
                        errors.push(e.code);
                    }
                }
            }
            if answers.len() < self.rules.threshold {
                self.say(Report::Failure { at, len });
                return Err(Error::code(chosen(&errors)));
            }
            if self.rules.verify
                && let Some(x) = differs(of(0), of(1))
            {
                end(format!("quorum: offset={at} bytes={len} contents mismatch at offset {}", at + x as u64));
            }
            let found = versions(&answers);
            let most = found.iter().map(Vec::len).max().unwrap_or(0);
            let mut best = found.iter().filter(|v| v.len() == most);
            let winner = match (best.next(), best.next()) {
                (Some(v), None) if most >= self.rules.threshold => v,
                _ => {
                    if most >= self.rules.threshold {
                        self.tie(at, len, found.iter().filter(|v| v.len() == most));
                    }
                    self.say(Report::Failure { at, len });
                    return Err(Error::code(EIO));
                }
            };
            let lost: Vec<usize> = found.iter().filter(|v| *v != winner).flatten().copied().collect();
            for &i in &lost {
                self.bad(i, "read", None, at, len);
            }
            if self.rules.rewrite && !lost.is_empty() {
                let right = of(winner[0]);
                let done = together(lost.clone(), |_, i| self.members[i].node.write(at, right));
                for (i, e) in lost.iter().zip(&done).filter_map(|(i, r)| r.as_ref().err().map(|e| (*i, e))) {
                    self.bad(i, "write", Some(e.code), at, len);
                }
            }
            winner[0]
        };
        if winner != 0 {
            into.copy_from_slice(&others[winner - 1]);
        }
        Ok(())
    }

    fn one_by_one(&self, work: impl Fn(&dyn Node) -> Result<()>) -> Result<()> {
        let done: Vec<_> = self.members.iter().map(|m| work(&*m.node)).collect();
        self.enough("flush", 0, 0, &done)
    }
}

impl Node for Quorum {
    fn format(&self) -> &'static str {
        "quorum"
    }
    fn len(&self) -> u64 {
        self.len
    }
    fn writable(&self) -> bool {
        self.writable
    }

    fn read(&self, at: u64, into: &mut [u8]) -> Result<()> {
        let _in = self.door.enter()?;
        if into.is_empty() {
            return Ok(());
        }
        let _place = self.places.take(at, at + into.len() as u64, false);
        if self.rules.in_order { self.read_in_order(at, into) } else { self.read_by_vote(at, into) }
    }

    fn write(&self, at: u64, from: &[u8]) -> Result<()> {
        let _in = self.door.enter()?;
        self.all("write", at, from.len() as u64, |n| n.write(at, from))
    }

    fn zero(&self, at: u64, len: u64, how: Zeros) -> Result<()> {
        let _in = self.door.enter()?;
        if how.fast {
            // Some could do it and others not, and then something would be done.
            return Err(Error::code(ENOTSUP));
        }
        self.all("write", at, len, |n| n.zero(at, len, how))
    }

    /// It is only a wish, and after it they could read as different things.
    fn discard(&self, _at: u64, _len: u64) -> Result<()> {
        let _in = self.door.enter()?;
        Ok(())
    }

    fn flush(&self) -> Result<()> {
        let _in = self.door.enter()?;
        self.one_by_one(|n| n.flush())
    }

    fn close(&self) -> Result<()> {
        self.one_by_one(|n| n.close())
    }

    fn let_go(&self, how: Leave) -> Result<()> {
        self.door.step(how)?;
        if matches!(how, Leave::Shut(_)) {
            return Ok(());
        }
        // All of them, also after one that could not.
        let mut done = Ok(());
        for m in &self.members {
            done = done.and(m.node.let_go(how));
        }
        done
    }

    fn resize(&self, _len: u64, _preallocation: Preallocation) -> Result<()> {
        Err(Error::new(ENOTSUP, "Image format driver does not support resize"))
    }

    fn status(&self, at: u64, len: u64) -> Result<Status> {
        let _in = self.door.enter()?;
        let (mut zeros, mut data) = (len, 0);
        for (i, m) in self.members.iter().enumerate() {
            match status_above(&m.node, None, at, len) {
                Ok((_, s, _)) if s.zero || !s.allocated => zeros = zeros.min(s.len),
                Ok((_, s, _)) => data = data.max(s.len),
                Err(e) => {
                    self.bad(i, "read", Some(e.code), at, len);
                    data = len;
                    break;
                }
            }
        }
        Ok(if data > 0 {
            Status { len: data.min(len), allocated: true, data: true, ..Status::default() }
        } else {
            Status { len: zeros, allocated: true, zero: true, ..Status::default() }
        })
    }

    fn again(&self) -> Again {
        Again::of_quorum(self.own.clone(), self.members.iter().map(|m| m.node.again()))
    }

    fn several(&self) -> Vec<(String, Arc<dyn Node>)> {
        self.members.iter().enumerate().map(|(i, m)| (format!("children.{i}"), m.node.clone())).collect()
    }

    fn file(&self) -> &Arc<dyn Bytes> {
        self.members[0].node.file()
    }

    fn debug(&self) -> Option<&crate::debug::Debug> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::Memory;
    use crate::raw::Raw;

    const LEN: usize = 65536;

    type Said = Arc<Mutex<Vec<Report>>>;

    fn of(contents: &[u8], rules: Rules) -> (Vec<Arc<Memory>>, Quorum, Said) {
        let all: Vec<_> = contents.iter().map(|b| Arc::new(Memory::from_vec(&vec![*b; LEN]))).collect();
        let nodes = all.iter().map(|m| Arc::new(Raw::new(m.clone(), true).unwrap()) as Arc<dyn Node>).collect();
        let q = Quorum::new(nodes, rules, true, Object::new()).unwrap();
        let said = Arc::new(Mutex::new(Vec::new()));
        let s = said.clone();
        q.tell(Box::new(move |r| s.lock().unwrap().push(r)));
        (all, q, said)
    }

    fn lost(child: usize) -> Report {
        Report::Bad { child, what: "read", error: None, at: 1024, len: 4096 }
    }

    #[test]
    fn who_wins_a_vote() {
        const FAILURE: Report = Report::Failure { at: 1024, len: 4096 };
        for (contents, threshold, wins, told) in [
            (&[1, 1, 1][..], 2, Some(1), vec![]),
            (&[1, 2, 1], 2, Some(1), vec![lost(1)]),
            (&[2, 1, 1], 2, Some(1), vec![lost(0)]),
            (&[1, 2, 3], 2, None, vec![FAILURE]),
            (&[1, 2, 1], 3, None, vec![FAILURE]),
            // Nobody knows who is right.
            (&[1, 1, 2, 2], 2, None, vec![FAILURE]),
            (&[1, 2], 1, None, vec![FAILURE]),
            (&[5], 1, Some(5), vec![]),
        ] {
            for rewrite in [false, true] {
                let (all, q, said) = of(contents, Rules { threshold, rewrite, ..Rules::default() });
                let mut b = vec![0; 4096];
                let done = q.read(1024, &mut b);
                assert_eq!(done.is_ok(), wins.is_some(), "{contents:?}");
                if let Some(w) = wins {
                    assert!(b.iter().all(|x| *x == w), "{contents:?}");
                }
                assert_eq!(*said.lock().unwrap(), told, "{contents:?}");
                for (m, old) in all.iter().zip(contents) {
                    let v = m.to_vec();
                    let now = if rewrite { wins.unwrap_or(*old) } else { *old };
                    assert!(v[1024..5120].iter().all(|x| *x == now) && v[..1024].iter().chain(&v[5120..]).all(|x| x == old), "{contents:?}");
                }
            }
        }
    }

    #[test]
    fn a_write_that_enough_of_them_have() {
        for (threshold, in_order) in [(2, false), (2, true), (3, false)] {
            let (all, q, said) = of(&[1, 1, 1], Rules { threshold, in_order, ..Rules::default() });
            all[0].fail_once(all[0].calls());
            let done = q.write(1024, &[7; 4096]);
            assert_eq!(done.is_ok(), threshold == 2);
            assert!(matches!(said.lock().unwrap()[0], Report::Bad { child: 0, what: "write", error: Some(_), at: 1024, len: 4096 }));
            assert_eq!(said.lock().unwrap().len(), if threshold == 2 { 1 } else { 2 });
            if threshold == 2 {
                // Also in order: the first one has the old data, and does not give it.
                let mut b = vec![0; 4096];
                q.read(1024, &mut b).unwrap();
                assert!(b.iter().all(|x| *x == 7));
            }
        }
    }

    #[test]
    fn a_flush_that_enough_of_them_did() {
        for threshold in [1, 2] {
            let (all, q, said) = of(&[1, 1], Rules { threshold, ..Rules::default() });
            q.write(0, &[3; 512]).unwrap();
            all[1].fail_once(all[1].calls());
            assert_eq!(q.flush().is_ok(), threshold == 1);
            assert!(matches!(said.lock().unwrap()[..], [Report::Bad { child: 1, what: "flush", error: Some(_), at: 0, len: 0 }]));
        }
    }

    #[test]
    fn a_read_does_not_see_half_a_write() {
        let (_, q, said) = of(&[0, 0, 0], Rules { threshold: 3, ..Rules::default() });
        std::thread::scope(|s| {
            s.spawn(|| (1..=200).for_each(|n| q.write(0, &[n; 8192]).unwrap()));
            s.spawn(|| {
                let mut b = vec![0; 8192];
                for _ in 0..200 {
                    q.read(0, &mut b).unwrap();
                    assert!(b.iter().all(|x| *x == b[0]));
                }
            });
        });
        assert!(said.lock().unwrap().is_empty());
    }

    #[test]
    fn the_error_of_most() {
        assert_eq!(chosen(&[EIO, ENOSPC, EIO]), EIO);
        assert_eq!(chosen(&[EIO, ENOSPC]), ENOSPC);
        assert_eq!(chosen(&[ENOSPC, EIO, EIO, ENOSPC]), EIO);
    }

    #[test]
    fn all_of_the_same_size() {
        let nodes = [4096, 8192].map(|n| Arc::new(Raw::new(Arc::new(Memory::from_vec(&vec![0; n])), true).unwrap()) as Arc<dyn Node>);
        assert_eq!(Quorum::new(nodes.to_vec(), Rules { threshold: 1, ..Rules::default() }, true, Object::new()).err().map(|e| e.code), Some(EIO));
    }
}
