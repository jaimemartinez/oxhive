// Own
//! What the guest has in memory, and what it may do with each page. The pages of the node say something else in two cases: none may be executed, for what runs is what was translated from them; and one from which something was translated cannot be written until
//! somebody tries.
#![allow(unsafe_code)]
use crate::sys;
use std::collections::{BTreeMap, HashSet};
use std::sync::{Mutex, MutexGuard};

pub const PAGE: u64 = 4096;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Piece {
    pub end: u64,
    pub prot: i32,
}

#[derive(Default)]
pub struct Inside {
    pieces: BTreeMap<u64, Piece>,
    /// Those that we do not let be written.
    watched: HashSet<u64>,
    /// How many times a page has begun or ended to be one of those.
    pub turns: u64,
    /// Shared memory by its address: how much it is.
    pub shared: BTreeMap<u64, u64>,
    pub break_from: u64,
    pub break_now: u64,
}

#[derive(Default)]
pub struct Maps {
    inside: Mutex<Inside>,
}

/// What the node is asked for.
pub fn of_node(prot: i32) -> i32 {
    let mut p = prot & (libc::PROT_READ | libc::PROT_WRITE);
    if prot & libc::PROT_EXEC != 0 {
        p |= libc::PROT_READ;
    }
    p
}

impl Inside {
    /// Cuts what there is so that nothing crosses the ends of this, and takes away what is inside.
    pub fn take_away(&mut self, from: u64, to: u64) {
        let before = self.pieces.range(..from).next_back().map(|(s, p)| (*s, *p));
        if let Some((s, p)) = before
            && p.end > from
        {
            self.pieces.insert(s, Piece { end: from, ..p });
            if p.end > to {
                self.pieces.insert(to, p);
            }
        }
        let inside: Vec<(u64, Piece)> = self.pieces.range(from..to).map(|(s, p)| (*s, *p)).collect();
        for (s, p) in inside {
            self.pieces.remove(&s);
            if p.end > to {
                self.pieces.insert(to, p);
            }
        }
        let before = self.watched.len();
        self.watched.retain(|p| !(from..to).contains(p));
        self.turns += (before != self.watched.len()) as u64;
    }

    pub fn put(&mut self, from: u64, to: u64, prot: i32) {
        self.take_away(from, to);
        // With its neighbours if they are the same, so that there are few.
        let (mut from, mut to) = (from, to);
        if let Some((s, p)) = self.pieces.range(..from).next_back().map(|(s, p)| (*s, *p))
            && p.end == from
            && p.prot == prot
        {
            from = s;
        }
        if let Some(p) = self.pieces.get(&to).copied()
            && p.prot == prot
        {
            self.pieces.remove(&to);
            to = p.end;
        }
        self.pieces.insert(from, Piece { end: to, prot });
    }

    /// Changes what may be done in what there is.
    pub fn protect(&mut self, from: u64, to: u64, prot: i32) {
        let old: Vec<(u64, u64)> = self.pieces.range(..to).filter(|(_, p)| p.end > from).map(|(s, p)| ((*s).max(from), p.end.min(to))).collect();
        for (a, b) in old {
            self.put(a, b, prot);
        }
    }

    pub fn at(&self, a: u64) -> Option<(u64, Piece)> {
        self.pieces.range(..=a).next_back().filter(|(_, p)| p.end > a).map(|(s, p)| (*s, *p))
    }

    /// What of this is not of the guest.
    pub fn holes(&self, from: u64, to: u64) -> Vec<(u64, u64)> {
        let mut at = from;
        let mut v = Vec::new();
        for (a, b) in self.within(from, to) {
            if a > at {
                v.push((at, a));
            }
            at = b;
        }
        if at < to {
            v.push((at, to));
        }
        v
    }

    /// And what is.
    pub fn within(&self, from: u64, to: u64) -> Vec<(u64, u64)> {
        let first = self.at(from).map_or(from, |(s, _)| s);
        self.pieces.range(first..to).map(|(s, p)| ((*s).max(from), p.end.min(to))).collect()
    }

    /// They can be written again, as the guest thinks that they can. Whether there was any.
    pub fn unwatch(&mut self, from: u64, to: u64) -> Vec<u64> {
        let these: Vec<u64> = if self.watched.is_empty() { Vec::new() } else { self.watched.iter().copied().filter(|p| (from..to).contains(p)).collect() };
        for page in &these {
            self.watched.remove(page);
            self.turns += 1;
            if let Some((_, p)) = self.at(*page) {
                sys::protect(*page, PAGE, of_node(p.prot));
            }
        }
        these
    }

    pub fn all(&self) -> impl Iterator<Item = (u64, Piece)> + '_ {
        self.pieces.iter().map(|(s, p)| (*s, *p))
    }
}

impl Maps {
    pub fn lock(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The bytes that can be executed from `pc` on.
    pub fn code(&self, pc: u64, to: &mut [u8; 16]) -> usize {
        let m = self.lock();
        let (mut n, mut at) = (0, pc);
        while n < 16 {
            let Some((_, p)) = m.at(at) else { break };
            if p.prot & libc::PROT_EXEC == 0 {
                break;
            }
            // A page of a file that is shorter can be there and not be read: the copy says so.
            let len = (16 - n as u64).min(p.end - at).min(PAGE - at % PAGE) as usize;
            let got = sys::read_bytes(at, &mut to[n..n + len]);
            if got < len {
                return n + got;
            }
            n += len;
            at += len as u64;
        }
        n
    }

    /// Something was translated from this page.
    pub fn watch(&self, page: u64) {
        let mut m = self.lock();
        if let Some((_, p)) = m.at(page)
            && p.prot & libc::PROT_WRITE != 0
            && m.watched.insert(page)
        {
            m.turns += 1;
            sys::protect(page, PAGE, of_node(p.prot) & !libc::PROT_WRITE);
        }
    }

    /// If it was us that did not let this be written: it can be from now on.
    pub fn unwatch(&self, address: u64) -> bool {
        let page = address & !(PAGE - 1);
        let mut m = self.lock();
        if m.watched.remove(&page)
            && let Some((_, p)) = m.at(page)
        {
            m.turns += 1;
            sys::protect(page, PAGE, of_node(p.prot));
            return true;
        }
        // Another thread may have come before with the same: then the page can be written by now, and it is only done again.
        m.at(page).is_some_and(|(_, p)| p.prot & libc::PROT_WRITE != 0)
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pieces_are_cut_and_joined() {
        let mut m = Inside::default();
        let all = |m: &Inside| m.all().map(|(s, p)| (s, p.end, p.prot)).collect::<Vec<_>>();
        m.put(0x1000, 0x9000, 3);
        m.protect(0x3000, 0x4000, 1);
        assert_eq!(all(&m), [(0x1000, 0x3000, 3), (0x3000, 0x4000, 1), (0x4000, 0x9000, 3)]);
        m.protect(0x3000, 0x4000, 3);
        assert_eq!(all(&m), [(0x1000, 0x9000, 3)]);
        m.take_away(0x2000, 0x3000);
        assert_eq!(all(&m), [(0x1000, 0x2000, 3), (0x3000, 0x9000, 3)]);
        m.protect(0, 0x10000, 5);
        assert_eq!(all(&m), [(0x1000, 0x2000, 5), (0x3000, 0x9000, 5)]);
        assert!(m.at(0x2000).is_none() && m.at(0x3000).is_some());
        assert_eq!(m.holes(0x1800, 0xa000), [(0x2000, 0x3000), (0x9000, 0xa000)]);
        assert_eq!(m.within(0, 0x4000), [(0x1000, 0x2000), (0x3000, 0x4000)]);
        assert_eq!(m.holes(0x3000, 0x9000), []);
    }
}
