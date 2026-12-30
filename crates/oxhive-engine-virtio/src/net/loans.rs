// Own
//! The buffers that a guest gave to receive in and that are lent to the outside, so that packets come straight to them. They are out of their queue and the guest has them not back yet, so they are in the state of the card.
use crate::queue::{MOST_PIECES, MOST_PLACES, Tag, bytes_of};
use oxhive_engine_base::state::Bytes;
use oxhive_engine_base::{Refused, Value};
use std::ops::Range;

/// Those of one pair, in the order in which they are used. What is copied after each call is two lists of numbers, and only if they changed.
#[derive(Clone, Debug, Default)]
pub struct Loans {
    /// Each buffer and how many pieces it has.
    all: Vec<(Tag, u16)>,
    pieces: Vec<(u64, u32)>,
    /// How many bytes there are in all.
    bytes: u64,
    changed: bool,
}

impl PartialEq for Loans {
    fn eq(&self, other: &Self) -> bool {
        self.all == other.all && self.pieces == other.pieces
    }
}

impl Loans {
    pub fn len(&self) -> usize {
        self.all.len()
    }
    pub fn is_empty(&self) -> bool {
        self.all.is_empty()
    }
    pub fn bytes(&self) -> u64 {
        self.bytes
    }
    pub fn pieces(&self) -> &[(u64, u32)] {
        &self.pieces
    }
    pub fn counts(&self) -> impl Iterator<Item = u16> {
        self.all.iter().map(|b| b.1)
    }
    pub fn add(&mut self, tag: Tag, pieces: &[(u64, u32)]) {
        self.all.push((tag, pieces.len() as u16));
        self.pieces.extend(pieces);
        self.bytes += bytes_of(pieces);
        self.changed = true;
    }
    /// Each buffer from the one `from` on, whose first piece is `at`: which one it is, its pieces, and how many bytes there are in it.
    pub fn from(&self, from: usize, mut at: usize) -> impl Iterator<Item = (Tag, Range<usize>, u64)> {
        self.all.get(from..).unwrap_or_default().iter().map(move |(tag, n)| {
            let pieces = at..at + usize::from(*n);
            at = pieces.end;
            (*tag, pieces.clone(), bytes_of(&self.pieces[pieces]))
        })
    }
    /// The first `n` buffers are used, but for these, which stay the first ones as they were.
    pub fn used(&mut self, n: usize, but: &[Range<usize>]) {
        let n = n.min(self.all.len());
        let to: usize = self.all[..n].iter().map(|b| usize::from(b.1)).sum();
        let (mut all, mut pieces) = (Vec::new(), Vec::new());
        for one in but {
            for (tag, p, _) in self.from(one.start, self.all[..one.start].iter().map(|b| usize::from(b.1)).sum()).take(one.len()) {
                all.push((tag, p.len() as u16));
                pieces.extend(&self.pieces[p]);
            }
        }
        self.bytes -= bytes_of(&self.pieces[..to]);
        self.bytes += bytes_of(&pieces);
        self.all.splice(..n, all);
        self.pieces.splice(..to, pieces);
        self.changed = true;
    }
    pub fn clear(&mut self) {
        *self = Loans { changed: true, ..Loans::default() };
    }
    /// Whether they may be of that queue.
    pub fn good(&self, queue: u16) -> bool {
        self.all.len() <= MOST_PLACES.into()
            && self.all.iter().all(|(tag, n)| tag.queue == queue && (1..=MOST_PIECES).contains(&usize::from(*n)))
            && self.all.iter().map(|b| usize::from(b.1)).sum::<usize>() == self.pieces.len()
    }
}

type AsBytes = (Vec<(u16, (u16, (u16, u16)))>, Vec<(u64, u32)>);

impl Value for Loans {
    fn kind(out: &mut String) {
        AsBytes::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        let all: Vec<_> = self.all.iter().map(|(t, n)| (t.queue, (t.head, (t.count, *n)))).collect();
        all.put(out);
        self.pieces.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        let (all, pieces) = AsBytes::get(from)?;
        let bytes = bytes_of(&pieces);
        Ok(Loans { all: all.into_iter().map(|(queue, (head, (count, n)))| (Tag { queue, head, count }, n)).collect(), pieces, bytes, changed: true })
    }
    fn keep(&mut self, kept: &mut Self) {
        if std::mem::take(&mut self.changed) {
            kept.clone_from(self);
        }
    }
}

/// Those of all the pairs: each one is copied apart.
#[derive(Clone, PartialEq, Debug)]
pub struct All(pub Vec<Loans>);

impl Value for All {
    fn kind(out: &mut String) {
        Vec::<Loans>::kind(out);
    }
    fn put(&self, out: &mut Vec<u8>) {
        self.0.put(out);
    }
    fn get(from: &mut Bytes<'_>) -> Result<Self, Refused> {
        Vec::get(from).map(All)
    }
    fn keep(&mut self, kept: &mut Self) {
        if self.0.len() == kept.0.len() {
            self.0.iter_mut().zip(&mut kept.0).for_each(|(now, kept)| now.keep(kept));
        } else {
            kept.clone_from(self);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::{State, state};

    state! {
        struct Whole: "whole", version 1 {
            lent: Loans,
        }
    }

    #[test]
    fn those_that_are_left_out_stay_the_first() {
        let mut l = Loans::default();
        let tag = |head| Tag { queue: 0, head, count: 1 };
        for n in 0..6u16 {
            let pieces: Vec<(u64, u32)> = (0..1 + n % 2).map(|p| (u64::from(n) << 12 | u64::from(p) << 8, 100)).collect();
            l.add(tag(n), &pieces);
        }
        let mut kept = Loans::default();
        l.keep(&mut kept);
        assert_eq!((l.len(), l.bytes(), l.good(0), l.good(2)), (6, 900, true, false));
        l.used(5, &[1..2, 3..4]);
        assert!(l != kept);
        let of = |l: &Loans| l.from(0, 0).map(|(t, p, bytes)| (t.head, l.pieces()[p].to_vec(), bytes)).collect::<Vec<_>>();
        let two = |n: u64| vec![(n << 12, 100), (n << 12 | 0x100, 100)];
        assert_eq!(of(&l), [(1, two(1), 200), (3, two(3), 200), (5, two(5), 200)]);
        assert_eq!(l.bytes(), 600);
        l.keep(&mut kept);
        assert!(l == kept && l.good(0));
        let back = Whole::from_bytes(&Whole { lent: l.clone() }.to_bytes()).unwrap().lent;
        assert!(back == l && back.bytes() == 600);
        l.used(9, &[]);
        assert!(l.is_empty() && l.bytes() == 0 && l.good(0));
    }
}
