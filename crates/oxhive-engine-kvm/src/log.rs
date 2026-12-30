// Own
//! Which pages changed, told by the place that they have in a memory, whatever the places are where the guest sees them: one that is seen twice is one, and one that is not seen now is there too.
use oxhive_engine_base::{Lent, Memory};

pub(crate) const PAGE: u64 = 4096;

/// From which address on, and a bit for each page.
pub type Pages = (u64, Vec<u64>);

/// A piece of the engine's own memory: from which page on, and how many.
pub(crate) type Run = (u64, u64);

pub(crate) fn run(l: &Lent) -> Run {
    let at = l.address() as u64;
    (at / PAGE, (at % PAGE + l.len() as u64).div_ceil(PAGE))
}

/// Puts in `to` the bits of `from` for the pages that both have.
pub(crate) fn join(to: &mut [u64], at: Run, from: &[u64], its: Run) {
    let (first, end) = (at.0.max(its.0), (at.0 + at.1).min(its.0 + its.1));
    let mut page = first;
    while page < end {
        let n = (end - page).min(64);
        let bits = get(from, page - its.0) & (u64::MAX >> (64 - n));
        if bits != 0 {
            let (word, shift) = (((page - at.0) / 64) as usize, (page - at.0) % 64);
            if let Some(w) = to.get_mut(word) {
                *w |= bits << shift;
            }
            if let Some(w) = to.get_mut(word + 1).filter(|_| shift != 0) {
                *w |= bits >> (64 - shift);
            }
        }
        page += n;
    }
}

/// 64 bits from this one on. Behind the end all are zeros.
fn get(from: &[u64], at: u64) -> u64 {
    let (word, shift) = ((at / 64) as usize, at % 64);
    let one = |n: usize| from.get(n).copied().unwrap_or(0);
    one(word) >> shift | if shift == 0 { 0 } else { one(word + 1) << (64 - shift) }
}

/// Takes out of `to` the bits of the pages of `its`.
fn leave(to: &mut [u64], at: Run, its: Run) {
    let (mut page, end) = (at.0.max(its.0), (at.0 + at.1).min(its.0 + its.1));
    while page < end {
        let shift = (page - at.0) % 64;
        let n = (64 - shift).min(end - page);
        to[((page - at.0) / 64) as usize] &= !(u64::MAX >> (64 - n) << shift);
        page += n;
    }
}

/// What changed in pieces that went away and nobody was told yet. A guest can move a window as many times as it wants: the pieces that touch are kept as one, so all of it is never more than a bit for each page of the memory.
#[derive(Default)]
pub(crate) struct Gone(Vec<(Run, Vec<u64>)>);

impl Gone {
    pub fn add(&mut self, its: Run, bits: &[u64]) {
        let mut whole = its;
        let mut with = Vec::new();
        // One that touches may reach another one that did not.
        while let Some(n) = self.0.iter().position(|(r, _)| r.0 <= whole.0 + whole.1 && whole.0 <= r.0 + r.1) {
            let one = self.0.swap_remove(n);
            let end = (whole.0 + whole.1).max(one.0.0 + one.0.1);
            whole.0 = whole.0.min(one.0.0);
            whole.1 = end - whole.0;
            with.push(one);
        }
        let mut all = vec![0; whole.1.div_ceil(64) as usize];
        join(&mut all, whole, bits, its);
        with.iter().for_each(|(r, bits)| join(&mut all, whole, bits, *r));
        self.0.push((whole, all));
    }
    /// All of its pages.
    pub fn add_all(&mut self, its: Run) {
        self.add(its, &vec![u64::MAX; its.1.div_ceil(64) as usize]);
    }
    /// Puts in `to` those of its pages, and forgets them. The others stay for whoever asks for them.
    pub fn take(&mut self, to: &mut [Vec<(Pages, Run)>]) {
        for (r, bits) in &mut self.0 {
            to.iter_mut().flatten().for_each(|((_, to), at)| join(to, *at, bits, *r));
            to.iter().flatten().for_each(|(_, at)| leave(bits, *r, *at));
        }
        self.0.retain(|(_, bits)| bits.iter().any(|w| *w != 0));
    }
}

/// The pieces of a memory, without any page yet, and where each one is.
pub(crate) fn none_of(of: &Memory) -> Vec<(Pages, Run)> {
    of.pieces()
        .map(|(start, lent, _)| {
            let at = run(&lent);
            ((start / PAGE * PAGE, vec![0; at.1.div_ceil(64) as usize]), at)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxhive_engine_base::memory::Part;

    #[test]
    fn what_went_away_is_kept_once() {
        let mut gone = Gone::default();
        // A window that a guest moves without rest.
        for n in 0..10_000u64 {
            gone.add((1000 + n * 37 % 500, 100), &[1 << (n % 64), 0]);
        }
        assert_eq!(gone.0.len(), 1);
        assert!(gone.0[0].1.len() <= 600usize.div_ceil(64));
        gone.add((5000, 70), &[1, 1 << 5]);
        gone.add_all((5100, 3));
        let mut to = [vec![((0, vec![0; 1]), (5069, 33))]];
        gone.take(&mut to);
        assert_eq!(to[0][0].0.1, [1 | 0b11 << 31], "the last page of the first and the two first ones of the second");
        let mut rest = [vec![((0, vec![0; 2]), (5000, 128))]];
        gone.take(&mut rest);
        assert_eq!(rest[0][0].0.1, [1, 1 << (102 - 64)], "each one is told once");
        assert_eq!(gone.0.len(), 1, "and what nobody asked for stays");
    }

    #[test]
    fn a_piece_that_does_not_begin_with_a_page() {
        let memory = Memory::new(vec![Part { start: 0, len: 0x4000, file: None, read_only: false }]).unwrap();
        let of = |at, len| run(&memory.lend(at, len, false).unwrap());
        let first = of(0, 0x1000).0;
        assert_eq!([of(0x800, 0x1000), of(0x800, 0x800), of(0xfff, 2), of(0x1000, 0x2000), of(0x1001, 0x2000)], [(first, 2), (first, 1), (first, 2), (first + 1, 2), (first + 1, 3)]);
    }

    #[test]
    fn pages_that_are_not_at_the_same_place() {
        let is = |bits: &[u64], n: u64| get(bits, n) & 1 == 1;
        for (a, b) in [((100u64, 300u64), (100u64, 300u64)), ((100, 300), (37, 200)), ((37, 200), (100, 300)), ((0, 64), (64, 64)), ((130, 5), (0, 1000)), ((0, 1000), (131, 1))] {
            let from: Vec<u64> = (0..b.1.div_ceil(64)).map(|n| 0x9e37_79b9_7f4a_7c15u64.rotate_left(n as u32 * 7) ^ n).collect();
            let mut to = vec![0; a.1.div_ceil(64) as usize];
            join(&mut to, a, &from, b);
            for page in 0..1200u64 {
                let wanted = (b.0..b.0 + b.1).contains(&page) && (a.0..a.0 + a.1).contains(&page) && is(&from, page - b.0);
                assert_eq!(page >= a.0 && is(&to, page - a.0), wanted, "{a:?} {b:?} {page}");
            }
        }
    }
}
