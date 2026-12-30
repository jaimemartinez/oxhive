// Public: IEEE 754-2019, 5.4.1 and 5.8; ARM Architecture Reference Manual, FPToFixed, FPToFixedJS and FixedToFP
//! To and from whole numbers.

use crate::format::Format;
use crate::parts::{Kind, Parts, close, close_with, open};
use crate::rules::{End, Env, Round, Whole, flag};
use crate::word::{Bits, Word};

/// A number without its sign, cut at the point: what is over it (its last 128 bits, and whether there were more), and whether what is under
/// it is nothing, less than half, half or more.
#[inline(always)]
fn cut<W: Word>(p: &Parts<W>) -> (u128, bool, u8) {
    let last = W::BITS as i32 - 1;
    let e = p.exponent;
    if e >= last {
        let by = e - last;
        let all = p.digits.to_128() >> (128 - W::BITS);
        return if e < 128 { (all << by, false, 0) } else { (if by < 128 { all << by } else { 0 }, true, 0) };
    }
    if e < -1 {
        return (0, false, 1);
    }
    // The point is e + 1 digits from the left.
    let (over, under) = if e == -1 { (W::ZERO, p.digits) } else { (p.digits.right((last - e) as u32), p.digits.left(e as u32 + 1)) };
    let rest = if under == W::ZERO { 0 } else { 1 + u8::from(under >= W::TOP) + u8::from(under > W::TOP) };
    (over.to_128() >> (128 - W::BITS), false, rest)
}

/// The last 128 bits of the whole number without its sign, whether there were more, and what has to be raised if it was not one.
#[inline(always)]
fn rounded<W: Word>(p: &Parts<W>, round: Round) -> (u128, bool, u32) {
    let (over, more, rest) = cut(p);
    if rest == 0 {
        return (over, more, 0);
    }
    let up = match round {
        Round::Even => rest == 3 || (rest == 2 && over & 1 == 1),
        Round::Away => rest >= 2,
        Round::Zero => false,
        Round::Up => !p.negative,
        Round::Down => p.negative,
        Round::Odd | Round::OddInfinite => over & 1 == 0,
    };
    (over + u128::from(up), more, flag::INEXACT | if up { flag::GREW } else { 0 })
}

/// What is asked of a whole number: its rounding, whether it raises inexact, and by which power of two it is multiplied before (what ARM calls fixed point).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct To {
    pub round: Round,
    pub exact: bool,
    pub scale: i32,
}

impl To {
    pub const fn new(round: Round) -> To {
        To { round, exact: true, scale: 0 }
    }
}

/// Why there is no whole number to give.
enum Out {
    Nan,
    Above,
    Below,
}

impl Out {
    #[cold]
    fn end(self, of: &Whole) -> End {
        match self {
            Out::Nan => of.nan,
            Out::Above => of.above,
            Out::Below => of.below,
        }
    }
}

/// A number, how it comes out of place if it does, and what has to be raised if it was not whole.
#[inline(always)]
fn whole<F: Format>(a: F, how: To, env: &mut Env) -> Result<(bool, u128, u32), Out> {
    let (mut p, _) = open(a, env);
    match p.kind {
        Kind::Number => {}
        Kind::Zero => return Ok((p.negative, 0, 0)),
        Kind::Infinity => return Err(if p.negative { Out::Below } else { Out::Above }),
        k => {
            if k != Kind::Quiet {
                env.raise(flag::SIGNALLING);
            }
            return Err(Out::Nan);
        }
    }
    p.exponent += how.scale.clamp(-0x1_0000, 0x1_0000);
    let (all, more, rest) = rounded(&p, how.round);
    if more {
        return Err(if p.negative { Out::Below } else { Out::Above });
    }
    Ok((p.negative, all, rest))
}

#[cold]
fn nothing(how: To, nan: bool, env: &mut Env) {
    env.raise(flag::INVALID | flag::TO_WHOLE | if how.exact && !nan && env.rules.no_whole_is_inexact { flag::INEXACT } else { 0 });
}

/// To a whole number with a sign and so many bits, up to 128.
#[inline]
pub fn to_signed<F: Format>(a: F, bits: u32, how: To, env: &mut Env) -> i128 {
    let greatest = (u128::MAX >> 1 >> (128 - bits)) as i128;
    let end = match whole(a, how, env) {
        Ok((negative, all, rest)) if all <= greatest as u128 + u128::from(negative) => {
            if how.exact {
                env.raise(rest);
            }
            return if negative { (all as i128).wrapping_neg() } else { all as i128 };
        }
        Ok((negative, ..)) => (if negative { Out::Below } else { Out::Above }).end(&env.rules.signed),
        Err(out) => out.end(&env.rules.signed),
    };
    nothing(how, a.is_nan(), env);
    match end {
        End::Least => -greatest - 1,
        End::Greatest => greatest,
        End::Zero => 0,
        End::Ones => -1,
    }
}

/// To a whole number without a sign.
#[inline]
pub fn to_unsigned<F: Format>(a: F, bits: u32, how: To, env: &mut Env) -> u128 {
    let greatest = u128::MAX >> (128 - bits);
    let end = match whole(a, how, env) {
        Ok((negative, all, rest)) if all <= greatest && !(negative && all != 0) => {
            if how.exact {
                env.raise(rest);
            }
            return all;
        }
        Ok((negative, ..)) => (if negative { Out::Below } else { Out::Above }).end(&env.rules.unsigned),
        Err(out) => out.end(&env.rules.unsigned),
    };
    nothing(how, a.is_nan(), env);
    if matches!(end, End::Greatest | End::Ones) { greatest } else { 0 }
}

/// The last 64 bits of the whole number, as if it had no end: FJCVTZS of ARM and CVTTQ of Alpha. What does not fit in `bits` with a sign is invalid,
/// and a NaN and infinity give 0. The second one is whether it was that very number, and not minus zero.
pub fn to_turning<F: Format>(a: F, bits: u32, round: Round, env: &mut Env) -> (i64, bool) {
    let (p, _) = open(a, env);
    match p.kind {
        Kind::Number => {}
        Kind::Zero => return (0, !p.negative),
        _ => {
            env.raise(flag::INVALID | flag::TO_WHOLE);
            return (0, false);
        }
    }
    let (all, more, rest) = rounded(&p, round);
    let out = if p.negative { (all as u64).wrapping_neg() } else { all as u64 };
    if more || all > (1 << (bits - 1)) - u128::from(!p.negative) {
        env.raise(flag::INVALID | flag::TO_WHOLE);
        return (out as i64, false);
    }
    env.raise(rest);
    (out as i64, rest == 0)
}

/// From a whole number without a sign, times 2^scale.
#[inline]
pub fn of_unsigned<F: Format>(from: u128, scale: i32, env: &mut Env) -> F {
    of_size(false, from, scale, env)
}

#[inline]
pub fn of_signed<F: Format>(from: i128, scale: i32, env: &mut Env) -> F {
    of_size(from < 0, from.unsigned_abs(), scale, env)
}

#[inline(always)]
fn of_size<F: Format>(negative: bool, size: u128, scale: i32, env: &mut Env) -> F {
    let scale = scale.clamp(-0x1_0000, 0x1_0000);
    let small = size as u64;
    let p = if u128::from(small) == size {
        Parts::shifted(negative, 63 + scale, F::Word::of_64(small).left(F::Word::BITS - 64), false)
    } else {
        Parts::<u128>::shifted(negative, 127 + scale, size, false).to()
    };
    if F::FIRST_IS_WRITTEN { close_with(p, F::DIGITS + 1, env) } else { close(p, env) }
}
