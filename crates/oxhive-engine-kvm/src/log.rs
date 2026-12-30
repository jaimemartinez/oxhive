// Own
//! Which pages changed, told by the place that they have in a memory, whatever the places are where the guest sees them: one that is seen twice is one, and one that is not seen now is there too.
use oxhive_engine_base::{Lent, Memory};

pub(crate) const PAGE: u64 = 4096;

/// From which address on, and a bit for each page.
pub type Pages = (u64, Vec<u64>);

/// A piece of the engine's own memory: from which page on, and how many.
pub(crate) type Run = (u64, u64);

pub(crate) fn run(l: &Lent) -> Run {
    (l.address() as u64 / PAGE, (l.len() as u64).div_ceil(PAGE))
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
