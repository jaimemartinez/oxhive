// Public: IEEE 754-2019; Zimmermann, Karatsuba Square Root, INRIA RR-3805; Knuth, The Art of Computer Programming, volume 2, 4.3.1
//! Whole numbers in which the digits of a floating point one are worked with: 64 bits up to `F64`, 128 for the rest, and twice that for products.

use std::fmt::Debug;

/// A row of bits that is shifted, added and taken away without losing sight of what falls out at the right.
pub trait Bits: Copy + Eq + Ord + Debug {
    const BITS: u32;
    const ZERO: Self;
    fn zeros(self) -> u32;
    /// To the left by less than its bits.
    fn left(self, by: u32) -> Self;
    /// To the right by any number. If anything but zeros falls out, the last bit is set.
    fn jam(self, by: u32) -> Self;
    /// The sum, and whether it did not fit.
    fn sum(self, other: Self) -> (Self, bool);
    fn less(self, other: Self) -> Self;
}

/// What holds the digits of one number, always with its first bit set.
pub trait Word: Bits {
    type Wide: Bits;
    const ONE: Self;
    const TOP: Self;
    fn and(self, other: Self) -> Self;
    fn or(self, other: Self) -> Self;
    fn not(self) -> Self;
    /// To the right by less than its bits.
    fn right(self, by: u32) -> Self;
    /// The same number at the left of 128 bits.
    fn to_128(self) -> u128;
    fn of_128(from: u128) -> Self;
    fn low(self) -> u64;
    fn of_64(from: u64) -> Self;
    fn times(self, other: Self) -> Self::Wide;
    /// At the left of the wide one.
    fn widen(self) -> Self::Wide;
    fn narrow(from: Self::Wide) -> Self;
    /// `high` and `low` together between `by`, and what is left over. `high` is less than `by`, and `by` has its first bit set.
    fn divide(high: Self, low: Self, by: Self) -> (Self, Self);
    /// The square root of `self` followed by as many zeros, with its last bit set if it is not exact. One of its two first bits is set.
    fn root(self) -> Self;
}

macro_rules! bits {
    ($t:ty) => {
        impl Bits for $t {
            const BITS: u32 = <$t>::BITS;
            const ZERO: Self = 0;
            #[inline(always)]
            fn zeros(self) -> u32 {
                self.leading_zeros()
            }
            #[inline(always)]
            fn left(self, by: u32) -> Self {
                self << by
            }
            #[inline(always)]
            fn jam(self, by: u32) -> Self {
                if by == 0 {
                    self
                } else if by < <$t>::BITS {
                    self >> by | <$t>::from(self << (<$t>::BITS - by) != 0)
                } else {
                    <$t>::from(self != 0)
                }
            }
            #[inline(always)]
            fn sum(self, other: Self) -> (Self, bool) {
                self.overflowing_add(other)
            }
            #[inline(always)]
            fn less(self, other: Self) -> Self {
                self.wrapping_sub(other)
            }
        }
    };
}
bits!(u64);
bits!(u128);

macro_rules! word {
    ($t:ty) => {
        const ONE: Self = 1;
        const TOP: Self = 1 << (<$t>::BITS - 1);
        #[inline(always)]
        fn and(self, other: Self) -> Self {
            self & other
        }
        #[inline(always)]
        fn or(self, other: Self) -> Self {
            self | other
        }
        #[inline(always)]
        fn not(self) -> Self {
            !self
        }
        #[inline(always)]
        fn right(self, by: u32) -> Self {
            self >> by
        }
        #[inline(always)]
        fn low(self) -> u64 {
            self as u64
        }
        #[inline(always)]
        fn of_64(from: u64) -> Self {
            from as $t
        }
    };
}

impl Word for u64 {
    type Wide = u128;
    word!(u64);
    #[inline(always)]
    fn to_128(self) -> u128 {
        u128::from(self) << 64
    }
    #[inline(always)]
    fn of_128(from: u128) -> Self {
        (from >> 64) as u64 | u64::from(from as u64 != 0)
    }
    #[inline(always)]
    fn times(self, other: Self) -> u128 {
        u128::from(self) * u128::from(other)
    }
    #[inline(always)]
    fn widen(self) -> u128 {
        self.to_128()
    }
    #[inline(always)]
    fn narrow(from: u128) -> Self {
        Self::of_128(from)
    }
    #[inline]
    fn divide(high: Self, low: Self, by: Self) -> (Self, Self) {
        let (all, by) = (u128::from(high) << 64 | u128::from(low), u128::from(by));
        let q = all / by;
        (q as u64, (all - q * by) as u64)
    }
    #[inline]
    fn root(self) -> Self {
        let (r, rest) = root_128(self.to_128());
        r | u64::from(rest != 0)
    }
}

/// The square root of a number that has one of its two first bits set, and what is left over.
#[inline]
fn root_128(of: u128) -> (u64, u128) {
    // The processor gives the first 50 bits, and one step of Newton the rest: from there it is right or one too many.
    let near = (((of >> 64) as u64 as f64).sqrt() * 4294967296.0) as u64;
    let mut r = u64::try_from((u128::from(near) + of / u128::from(near)) >> 1).unwrap_or(u64::MAX);
    while u128::from(r) * u128::from(r) > of {
        r -= 1;
    }
    (r, of - u128::from(r) * u128::from(r))
}

/// 256 bits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Pair(pub(crate) u128, pub(crate) u128);

impl Bits for Pair {
    const BITS: u32 = 256;
    const ZERO: Self = Pair(0, 0);
    #[inline]
    fn zeros(self) -> u32 {
        if self.0 != 0 { self.0.leading_zeros() } else { 128 + self.1.leading_zeros() }
    }
    #[inline]
    fn left(self, by: u32) -> Self {
        match by {
            0 => self,
            1..128 => Pair(self.0 << by | self.1 >> (128 - by), self.1 << by),
            _ => Pair(self.1 << (by - 128), 0),
        }
    }
    #[inline]
    fn jam(self, by: u32) -> Self {
        match by {
            0 => self,
            1..128 => Pair(self.0 >> by, self.0 << (128 - by) | self.1 >> by | u128::from(self.1 << (128 - by) != 0)),
            _ => Pair(0, self.0.jam(by - 128) | u128::from(self.1 != 0)),
        }
    }
    #[inline]
    fn sum(self, other: Self) -> (Self, bool) {
        let (low, up) = self.1.overflowing_add(other.1);
        let (high, a) = self.0.overflowing_add(other.0);
        let (high, b) = high.overflowing_add(u128::from(up));
        (Pair(high, low), a | b)
    }
    #[inline]
    fn less(self, other: Self) -> Self {
        let (low, down) = self.1.overflowing_sub(other.1);
        Pair(self.0.wrapping_sub(other.0).wrapping_sub(u128::from(down)), low)
    }
}

impl Word for u128 {
    type Wide = Pair;
    word!(u128);
    #[inline(always)]
    fn to_128(self) -> u128 {
        self
    }
    #[inline(always)]
    fn of_128(from: u128) -> Self {
        from
    }
    #[inline]
    fn times(self, other: Self) -> Pair {
        let part = |a: u128, b: u128| u128::from(a as u64) * u128::from(b as u64);
        let (low, a, b, high) = (part(self, other), part(self >> 64, other), part(self, other >> 64), part(self >> 64, other >> 64));
        let middle = (low >> 64) + u128::from(a as u64) + u128::from(b as u64);
        Pair(high + (a >> 64) + (b >> 64) + (middle >> 64), middle << 64 | u128::from(low as u64))
    }
    #[inline(always)]
    fn widen(self) -> Pair {
        Pair(self, 0)
    }
    #[inline(always)]
    fn narrow(from: Pair) -> Self {
        from.0 | u128::from(from.1 != 0)
    }
    #[inline]
    fn divide(high: Self, low: Self, by: Self) -> (Self, Self) {
        let (first, rest) = digit(high, (low >> 64) as u64, by);
        let (second, rest) = digit(rest, low as u64, by);
        (u128::from(first) << 64 | u128::from(second), rest)
    }
    #[inline]
    fn root(self) -> Self {
        // The root of the first half, and the other half of the digits by dividing what is left over between twice that root.
        let (first, rest) = root_128(self);
        let all = rest << 63;
        let (mut second, mut over) = (all / u128::from(first), all % u128::from(first));
        if second >> 64 != 0 {
            (second, over) = (u128::from(u64::MAX), over + u128::from(first));
        }
        let r = u128::from(first) << 64 | second;
        let (over, square) = (over << 1, second * second);
        if over >> 64 == 0 && over << 64 < square {
            // One too many. What is left over then is never nothing.
            return (r - 1) | 1;
        }
        r | u128::from(over >> 64 != 0 || over << 64 != square)
    }
}

/// One digit of 64 bits of a division: `rest` and `next` together between `by`. `rest` is less than `by`.
#[inline]
fn digit(rest: u128, next: u64, by: u128) -> (u64, u128) {
    let (first, second) = (by >> 64, by & u128::from(u64::MAX));
    // With only the first half of `by` it comes out right, or one or two too many.
    let mut q = if rest >> 64 >= first { u128::from(u64::MAX) } else { rest / first };
    let mut over = rest - q * first;
    let mut taken = q * second;
    while over >> 64 == 0 && taken > (over << 64 | u128::from(next)) {
        q -= 1;
        over += first;
        taken -= second;
    }
    (q as u64, (over << 64 | u128::from(next)).wrapping_sub(taken))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_and_wholes_agree() {
        let mut seed = 0x9E37_79B9_7F4A_7C15u128;
        for _ in 0..200_000 {
            let mut next = || {
                seed = seed.wrapping_mul(0xDA94_2042_E4DD_58B5_2360_ED05_1FC6_5DA5).wrapping_add(0x1234_5678_9ABC_DEF1);
                // Rows of ones and of zeros find what digits by chance do not.
                match seed >> 124 {
                    0..5 => seed.rotate_left(40),
                    5..9 => u128::MAX << (seed >> 64 & 127),
                    9..12 => u128::MAX >> (seed >> 64 & 127),
                    _ => 1 << (seed >> 64 & 127),
                }
            };
            let by = next() | u128::TOP;
            let (high, low) = (next() % by, next());
            let (q, rest) = u128::divide(high, low, by);
            assert!(rest < by);
            let (back, over) = q.times(by).sum(Pair(0, rest));
            assert!(!over && back == Pair(high, low), "{high:x} {low:x} {by:x}");

            let of = next() | 1 << 126 << (next() & 1);
            root_is_right(of, Pair(of, 0));
            root_is_right((of >> 64) as u64, of >> 64 << 64);
        }
    }

    /// Without its last bit set it is exact; with it, the exact one is between the one before and the one after.
    fn root_is_right<W: Word>(of: W, whole: W::Wide) {
        let r = of.root();
        assert_eq!(r.zeros(), 0);
        if r.and(W::ONE) == W::ZERO {
            assert_eq!(r.times(r), whole, "{of:x?}");
        } else {
            let (before, (after, beyond)) = (r.less(W::ONE), r.sum(W::ONE));
            assert!(before.times(before) < whole && (beyond || after.times(after) > whole), "{of:x?}");
        }
    }
}
