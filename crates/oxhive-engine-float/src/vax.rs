// Public: Alpha Architecture Handbook, version 4, 2.2.5, 4.7 and 4.10; VAX Architecture Reference Manual, chapter on floating point
//! The numbers of the VAX that Alpha also works with: F, of 24 digits, and G, of 53.
//!
//! They have no infinity and no NaN. One with exponent 0 is reserved, if it is negative, or a dirty zero, if it is not and has digits: whoever touches them gets
//! an exception. Only all in zero is zero. What is too big is an exception too, and what is too small is zero.
//! In the middle the one that is further from zero comes out.
//!
//! Both are here as they are in a register of Alpha, that writes F with the bits of a G. Each one fits in 128 bits, with more than twice its digits, so it is worked with there, and rounded once
//! more: rounded to odd before, that comes out right.

use crate::format::F128;
use crate::ops;
use crate::rules::{Env, Round, Rules, flag};
use std::cmp::Ordering;

/// A register with a number of the VAX.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Vax(pub u64);

/// How a result is written.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct As {
    /// F and not G.
    pub short: bool,
    /// Cut, and not to the nearest one (/C).
    pub cut: bool,
}

/// From the exponent of a G to that of 128 bits: the point is one place further to the left in a VAX.
const FURTHER: u64 = 16383 - 1025;

impl Vax {
    pub const ZERO: Vax = Vax(0);

    /// `None`: it is not a number, and it is not zero either.
    fn wide(self) -> Option<F128> {
        let (negative, exponent) = (self.0 >> 63, self.0 >> 52 & 2047);
        if exponent == 0 {
            return (self.0 == 0).then_some(F128(0));
        }
        Some(F128(u128::from(negative << 15 | (exponent + FURTHER)) << 112 | u128::from(self.0 << 12 >> 12) << 60))
    }

    fn of_wide(n: F128, how: As, env: &mut Env) -> Vax {
        let (head, digits) = ((n.0 >> 112) as u64, n.0 << 16 >> 16);
        if n.0 << 1 == 0 {
            return Vax::ZERO;
        }
        let (keep, least, last) = if how.short { (23, 897, 1151) } else { (52, 1, 2047) };
        let out = 112 - keep;
        // With its first digit, that goes into the exponent if it grows.
        let all = (u128::from(head & 0x7FFF) << 112 | digits) + if how.cut { 0 } else { 1 << (out - 1) };
        let exponent = (all >> 112) as i64 - FURTHER as i64;
        if exponent > last {
            env.raise(flag::OVERFLOW);
            return Vax::ZERO;
        }
        if exponent < least {
            env.raise(flag::UNDERFLOW);
            return Vax::ZERO;
        }
        let digits = (all >> out << out << 16 >> 16 >> 60) as u64;
        Vax(head >> 15 << 63 | (exponent as u64) << 52 | digits)
    }
}

/// The operation in 128 bits, that keeps in its last digit that something was lost.
fn exactly(what: impl FnOnce(&mut Env) -> F128) -> F128 {
    what(&mut Env { round: Round::Odd, ..Env::new(Rules::ARM) })
}

fn two(a: Vax, b: Vax, how: As, env: &mut Env, what: impl FnOnce(F128, F128, &mut Env) -> F128) -> Vax {
    let (Some(a), Some(b)) = (a.wide(), b.wide()) else {
        env.raise(flag::INVALID);
        return Vax::ZERO;
    };
    Vax::of_wide(exactly(|env| what(a, b, env)), how, env)
}

pub fn add(a: Vax, b: Vax, how: As, env: &mut Env) -> Vax {
    two(a, b, how, env, ops::add)
}
pub fn sub(a: Vax, b: Vax, how: As, env: &mut Env) -> Vax {
    two(a, b, how, env, ops::sub)
}
pub fn mul(a: Vax, b: Vax, how: As, env: &mut Env) -> Vax {
    two(a, b, how, env, ops::mul)
}
pub fn div(a: Vax, b: Vax, how: As, env: &mut Env) -> Vax {
    if a.wide().is_some() && b.wide() == Some(F128(0)) {
        env.raise(flag::DIVIDED_BY_ZERO);
        return Vax::ZERO;
    }
    two(a, b, how, env, ops::div)
}
/// Of a negative number it is invalid.
pub fn sqrt(a: Vax, how: As, env: &mut Env) -> Vax {
    if a.0 >> 63 != 0 {
        env.raise(flag::INVALID);
        return Vax::ZERO;
    }
    two(a, a, how, env, |a, _, env| ops::sqrt(a, env))
}
/// From G to F (CVTGF), or the same one again.
pub fn convert(a: Vax, how: As, env: &mut Env) -> Vax {
    two(a, a, how, env, |a, _, _| a)
}
/// `None`: one of them is reserved.
pub fn compare(a: Vax, b: Vax, env: &mut Env) -> Option<Ordering> {
    let (Some(a), Some(b)) = (a.wide(), b.wide()) else {
        env.raise(flag::INVALID);
        return None;
    };
    ops::compare(a, b, true, &mut Env::new(Rules::ARM))
}
/// CVTQF and CVTQG.
pub fn of_signed(n: i64, how: As, env: &mut Env) -> Vax {
    let wide = exactly(|env| crate::whole::of_signed(n.into(), 0, env));
    Vax::of_wide(wide, how, env)
}
/// CVTGQ: the last 64 bits of the whole number, and whether there were more.
pub fn to_turning(a: Vax, cut: bool, env: &mut Env) -> (i64, bool) {
    let Some(a) = a.wide() else {
        env.raise(flag::INVALID);
        return (0, false);
    };
    let mut its = Env::new(Rules::ALPHA);
    let (out, _) = crate::whole::to_turning(a, 64, if cut { Round::Zero } else { Round::Away }, &mut its);
    (out, its.flags & flag::INVALID != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: As = As { short: true, cut: false };
    const G: As = As { short: false, cut: false };

    fn chances() -> impl FnMut() -> u64 {
        let mut n = 7u64;
        move || {
            n ^= n << 13;
            n ^= n >> 7;
            n ^= n << 17;
            n.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
    }

    /// The bits of a G are those of a number of the IEEE four times greater, and with the digits of an F the 64 bits of the IEEE give what is exact or so near that it is rounded the same.
    #[test]
    fn as_the_processor_does_the_short_ones() {
        let mut chance = chances();
        let mut env = Env::new(Rules::ALPHA);
        for _ in 0..200_000 {
            let mut one = || {
                let n = chance();
                n & 1 << 63 | (1010 + (n >> 52) % 24) << 52 | if n & 7 == 0 { 0 } else { n & 0xF_FFFF_E000_0000 }
            };
            let (a, b) = (one(), one());
            let (x, y) = (f64::from_bits(a), f64::from_bits(b));
            let round = |v: f64| if v == 0.0 { 0 } else { (v.to_bits() + (1 << 28)) >> 29 << 29 };
            let cut = |v: f64| if v == 0.0 { 0 } else { v.to_bits() >> 29 << 29 };
            let (a, b) = (Vax(a), Vax(b));
            assert_eq!(add(a, b, F, &mut env).0, round(x + y), "{x} + {y}");
            assert_eq!(sub(a, b, F, &mut env).0, round(x - y), "{x} - {y}");
            assert_eq!(sub(a, b, As { cut: true, ..F }, &mut env).0, cut(x - y), "{x} - {y}");
            assert_eq!(mul(a, b, F, &mut env).0, round(x * y / 4.0), "{x} * {y}");
            assert_eq!(div(a, b, F, &mut env).0, round(x / y * 4.0), "{x} / {y}");
            let whole = (chance() as i64) >> (12 + chance() % 50);
            assert_eq!(of_signed(whole, F, &mut env).0, round(whole as f64 * 4.0), "{whole}");
            assert_eq!(to_turning(of_signed(whole, G, &mut env), false, &mut env), (whole, false));
        }
        assert_eq!(env.flags & (flag::INVALID | flag::OVERFLOW | flag::UNDERFLOW), 0);
    }

    /// The product of the 53 digits, in 128 bits.
    #[test]
    fn the_long_product() {
        let mut chance = chances();
        for _ in 0..200_000 {
            let mut one = || 1 << 52 | if chance() & 3 == 0 { chance() & 0xFF << 44 } else { chance() >> 12 };
            let (a, b) = (one(), one());
            let all = u128::from(a) * u128::from(b);
            let down = if all >> 105 != 0 { 53 } else { 52 };
            // Half goes away from zero. In a VAX the point is before the first digit.
            let digits = ((all + (1 << (down - 1))) >> down) as u64;
            let want = ((967 + down as u64) << 52) + digits;
            let of = |d: u64| Vax(1022 << 52 | d << 12 >> 12);
            assert_eq!(mul(of(a), of(b), G, &mut Env::new(Rules::ALPHA)).0, want - (1 << 52), "{a:x} {b:x}");
        }
    }

    #[test]
    fn what_is_not_a_number() {
        let one = Vax(1025 << 52);
        for bad in [1 << 63, 1, 1 << 63 | 5] {
            let mut env = Env::new(Rules::ALPHA);
            add(one, Vax(bad), G, &mut env);
            assert_eq!(env.flags, flag::INVALID, "{bad:x}");
        }
        let mut env = Env::new(Rules::ALPHA);
        assert_eq!((add(one, Vax::ZERO, G, &mut env), env.flags), (one, 0));
        div(one, Vax::ZERO, G, &mut env);
        assert_eq!(env.flags, flag::DIVIDED_BY_ZERO);
    }
}
