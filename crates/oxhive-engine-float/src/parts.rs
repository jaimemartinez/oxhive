// From: subprojects/berkeley-softfloat-3/source/s_roundPackToF64.c
// From: subprojects/berkeley-softfloat-3/source/s_roundPackToExtF80.c
// From: subprojects/berkeley-softfloat-3/source/8086/s_propagateNaNExtF80UI.c
// Public: IEEE 754-2019; ARM Architecture Reference Manual, FPRound and FPProcessNaNs; Intel SDM volume 1, 4.8.3.5, 4.9.1 and 10.2.3
//
// This is taken from parts of the SoftFloat IEEE Floating-Point Arithmetic Package, Release 3e, by John R. Hauser.
//
// Copyright 2011, 2012, 2013, 2014, 2015, 2016, 2017, 2018 The Regents of the University of California.  All rights reserved.
//
// Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions, and the following disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions, and the following disclaimer in the
//     documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the University nor the names of its contributors may be used to endorse or promote products derived from this software
//     without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE REGENTS AND CONTRIBUTORS "AS IS", AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE, ARE DISCLAIMED.  IN NO EVENT SHALL THE REGENTS OR CONTRIBUTORS BE
// LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
// SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF
// THE POSSIBILITY OF SUCH DAMAGE.
//! A number taken apart, and put together again: here it is rounded, here it is seen to be too big or too small, and here a NaN is chosen.

use crate::format::Format;
use crate::rules::{Env, Pick, Quiet, Round, Small, SmallOut, Tiny, flag};
use crate::word::{Bits, Word};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Zero,
    Number,
    Infinity,
    /// A NaN that is quiet, and one that is not.
    Quiet,
    Signalling,
    /// What the 387 refuses.
    Refused,
}

/// A number: its digits begin at the first bit of `digits`, that is always set, and the first one is worth 2^`exponent`. In a NaN they are those that it
/// carries, after that first bit.
#[derive(Clone, Copy, Debug)]
pub struct Parts<W> {
    pub kind: Kind,
    pub negative: bool,
    pub exponent: i32,
    pub digits: W,
}

impl<W: Word> Parts<W> {
    #[inline(always)]
    pub fn of(kind: Kind, negative: bool) -> Self {
        Parts { kind, negative, exponent: 0, digits: W::TOP }
    }
    #[inline(always)]
    pub fn number(negative: bool, exponent: i32, digits: W) -> Self {
        Parts { kind: Kind::Number, negative, exponent, digits }
    }
    /// Of digits that may begin anywhere, or be none: then it is `zero`.
    #[inline(always)]
    pub fn shifted(negative: bool, exponent: i32, digits: W, zero: bool) -> Self {
        if digits == W::ZERO {
            return Self::of(Kind::Zero, zero);
        }
        let by = digits.zeros();
        Self::number(negative, exponent - by as i32, digits.left(by))
    }
    #[inline(always)]
    pub fn is_nan(&self) -> bool {
        matches!(self.kind, Kind::Quiet | Kind::Signalling | Kind::Refused)
    }
    /// The same in another size of word.
    #[inline(always)]
    pub fn to<V: Word>(self) -> Parts<V> {
        // In a NaN what falls out is lost, without a trace.
        let all = self.digits.to_128();
        let all = if self.is_nan() && V::BITS < W::BITS { all >> (128 - V::BITS) << (128 - V::BITS) } else { all };
        Parts { kind: self.kind, negative: self.negative, exponent: self.exponent, digits: V::of_128(all) }
    }
}

/// Takes a number apart. The second one says that it was under the normal ones, and was not taken as zero.
#[inline(always)]
pub fn open<F: Format>(from: F, env: &mut Env) -> (Parts<F::Word>, bool) {
    let (negative, exponent, digits) = from.split();
    let first = F::Word::BITS - 1;
    let of = |kind| (Parts::of(kind, negative), false);
    if exponent.wrapping_sub(1) < F::LAST - 1 || (F::ONLY_NUMBERS && exponent == F::LAST) {
        let e = exponent as i32 - F::BIAS;
        if F::FIRST_IS_WRITTEN {
            if digits.right(F::DIGITS) == F::Word::ZERO {
                if env.rules.odd_80_invalid {
                    return of(Kind::Refused);
                }
                return (Parts::shifted(negative, e, digits.left(first - F::DIGITS), negative), false);
            }
            return (Parts::number(negative, e, digits.left(first - F::DIGITS)), false);
        }
        return (Parts::number(negative, e, digits.left(first - F::DIGITS).or(F::Word::TOP)), false);
    }
    if exponent == 0 {
        if digits == F::Word::ZERO {
            return of(Kind::Zero);
        }
        if env.rules.small_in == Small::Zero {
            env.raise(flag::ZEROED_IN);
            return of(Kind::Zero);
        }
        // What is written as normal in the 68881 is.
        let small = !low::<F>(env) || digits.right(F::DIGITS) == F::Word::ZERO;
        return (Parts::shifted(negative, least::<F>(env) - F::BIAS, digits.left(first - F::DIGITS), negative), small);
    }
    if F::FIRST_IS_WRITTEN && digits.right(F::DIGITS) == F::Word::ZERO && env.rules.odd_80_invalid {
        return of(Kind::Refused);
    }
    // The digit that 80 bits write goes out at the left.
    let carried = digits.left(first + 1 - F::DIGITS);
    if carried == F::Word::ZERO {
        return of(Kind::Infinity);
    }
    let kind = if (carried.and(F::Word::TOP) != F::Word::ZERO) == env.rules.set_is_signalling { Kind::Signalling } else { Kind::Quiet };
    (Parts { kind, negative, exponent: 0, digits: carried.right(1).or(F::Word::TOP) }, false)
}

/// Whether 80 bits are those of the 68881.
#[inline(always)]
fn low<F: Format>(env: &Env) -> bool {
    F::FIRST_IS_WRITTEN && env.rules.low_80
}

/// The exponent, as it is written, that the numbers without a first digit have.
#[inline(always)]
fn least<F: Format>(env: &Env) -> i32 {
    i32::from(!low::<F>(env))
}

/// What is added so that cutting the digits rounds them.
#[inline(always)]
fn more<W: Word>(round: Round, negative: bool, under: W) -> W {
    let up = match round {
        Round::Even | Round::Away => return under.right(1).sum(W::ONE).0,
        Round::Zero | Round::Odd | Round::OddInfinite => false,
        Round::Up => !negative,
        Round::Down => negative,
    };
    if up { under } else { W::ZERO }
}

/// Puts a number together, rounded.
#[inline(always)]
pub fn close<F: Format>(p: Parts<F::Word>, env: &mut Env) -> F {
    let keep = if F::FIRST_IS_WRITTEN { env.rules.precision_80() } else { F::DIGITS + 1 };
    close_with(p, keep, env)
}

/// The same, with the first `keep` digits.
#[inline(always)]
pub fn close_with<F: Format>(p: Parts<F::Word>, keep: u32, env: &mut Env) -> F {
    let (zero, one, top) = (F::Word::ZERO, F::Word::ONE, F::Word::TOP);
    let out = F::Word::BITS - 1 - F::DIGITS;
    match p.kind {
        Kind::Number => {}
        Kind::Zero => return F::join(p.negative, 0, zero),
        Kind::Infinity if F::ONLY_NUMBERS => {
            env.raise(flag::INVALID);
            return greatest::<F>(p.negative, F::DIGITS + 1);
        }
        Kind::Infinity => return infinity(p.negative, env),
        _ if F::ONLY_NUMBERS => {
            env.raise(flag::INVALID);
            return F::join(p.negative, 0, zero);
        }
        _ if F::FIRST_IS_WRITTEN => return F::join(p.negative, F::LAST, p.digits.right(out)),
        _ => {
            let carried = p.digits.left(1).right(out + 1);
            // Without any digit left it would be infinity.
            let carried = if carried == zero { made::<F::Word>(env).digits.left(1).right(out + 1) } else { carried };
            return F::join(p.negative, F::LAST, carried);
        }
    }
    let under = one.left(F::Word::BITS - keep).less(one);
    let add = more(env.round, p.negative, under);
    let half = under.right(1).sum(one).0;
    let odd = matches!(env.round, Round::Odd | Round::OddInfinite);
    let mut e = p.exponent + F::BIAS;
    let mut digits = p.digits;
    let least = least::<F>(env);
    let small = e < least;
    if small {
        // Whether it would still be small if the exponent had no end.
        let tiny = env.rules.tiny == Tiny::Before || e < least - 1 || !digits.sum(add).1;
        match env.rules.small_out {
            SmallOut::Before => {
                env.raise(flag::UNDERFLOW | flag::ZEROED_OUT);
                return F::join(p.negative, 0, zero);
            }
            SmallOut::Quiet if tiny => {
                env.raise(flag::ZEROED_OUT);
                return F::join(p.negative, 0, zero);
            }
            SmallOut::Seen if tiny => {
                env.raise(flag::UNDERFLOW | flag::INEXACT | flag::ZEROED_OUT);
                return F::join(p.negative, 0, zero);
            }
            _ => {}
        }
        digits = digits.jam((least - e) as u32);
        if digits.and(under) != zero && tiny {
            env.raise(flag::UNDERFLOW);
        }
    }
    let rest = digits.and(under);
    let (mut all, carried) = digits.sum(add);
    if carried {
        // Only zeros are left.
        all = top;
        e += 1;
    }
    all = all.and(under.not());
    if rest != zero {
        // The one that ends in 0, in the middle, and the one that ends in 1.
        let last = under.sum(one).0;
        if env.round == Round::Even && rest == half {
            all = all.and(last.not());
        } else if odd {
            all = all.or(last);
        }
    }
    // Once the first digit is carried, what is left looks smaller than it is.
    let inexact = flag::INEXACT | if carried || all > digits { flag::GREW } else { 0 };
    if small {
        if rest != zero {
            env.raise(inexact);
        }
        // If it has become a normal one, its first digit is one more in the exponent.
        let first = if F::FIRST_IS_WRITTEN && all.and(top) != zero { least as u32 } else { 0 };
        return F::join(p.negative, first, all.right(out));
    }
    if e >= F::LAST as i32 + i32::from(F::ONLY_NUMBERS) {
        if F::ONLY_NUMBERS {
            env.raise(flag::INVALID);
            return greatest::<F>(p.negative, F::DIGITS + 1);
        }
        env.raise(flag::OVERFLOW | flag::INEXACT);
        return match env.round {
            Round::Zero | Round::Odd => greatest(p.negative, keep),
            Round::Up if p.negative => greatest(p.negative, keep),
            Round::Down if !p.negative => greatest(p.negative, keep),
            _ => {
                env.raise(flag::GREW);
                infinity(p.negative, env)
            }
        };
    }
    if rest != zero {
        env.raise(inexact);
    }
    if F::FIRST_IS_WRITTEN { F::join(p.negative, e as u32, all.right(out)) } else { F::join(p.negative, e as u32, all.left(1).right(out + 1)) }
}

/// The greatest number with so many digits.
fn greatest<F: Format>(negative: bool, keep: u32) -> F {
    let digits = F::Word::ONE.left(keep).less(F::Word::ONE).left(F::DIGITS + 1 - keep);
    let digits = if F::FIRST_IS_WRITTEN { digits } else { digits.and(F::Word::ONE.left(F::DIGITS).less(F::Word::ONE)) };
    F::join(negative, if F::ONLY_NUMBERS { F::LAST } else { F::LAST - 1 }, digits)
}

#[inline(always)]
pub fn infinity<F: Format>(negative: bool, env: &Env) -> F {
    F::join(negative, F::LAST, if F::FIRST_IS_WRITTEN && !env.rules.low_80 { F::Word::ONE.left(F::DIGITS) } else { F::Word::ZERO })
}

/// The NaN that this processor makes.
#[cold]
pub fn made<W: Word>(env: &Env) -> Parts<W> {
    let n = env.rules.nan;
    let rest = if n & 1 != 0 { W::TOP.right(6).less(W::ONE) } else { W::ZERO };
    let first = W::of_64(u64::from(n >> 1 & 63)).left(W::BITS - 7);
    Parts { kind: Kind::Quiet, negative: n >> 7 != 0, exponent: 0, digits: W::TOP.or(first).or(rest) }
}

/// Nothing comes out of this operation.
#[cold]
pub fn invalid<W: Word>(why: u32, env: &mut Env) -> Parts<W> {
    env.raise(flag::INVALID | why);
    made(env)
}

/// The NaN that comes out when at least one of these is one. They are looked at in this order.
#[cold]
pub fn choose<W: Word, const N: usize>(all: [Parts<W>; N], env: &mut Env) -> Parts<W> {
    if all.iter().any(|p| p.kind == Kind::Refused) {
        return invalid(0, env);
    }
    if all.iter().any(|p| p.kind == Kind::Signalling) {
        env.raise(flag::INVALID | flag::SIGNALLING);
    }
    if env.rules.only_that_nan {
        return made(env);
    }
    let nans = || all.iter().filter(|p| p.is_nan());
    let one = match env.rules.pick {
        Pick::First => nans().next(),
        Pick::SignallingFirst => nans().find(|p| p.kind == Kind::Signalling).or(nans().next()),
        Pick::Greatest => {
            let quiet = nans().any(|p| p.kind == Kind::Quiet);
            nans().filter(|p| !quiet || p.kind == Kind::Quiet).reduce(|a, b| if a.digits > b.digits || (a.digits == b.digits && !a.negative) { a } else { b })
        }
    };
    one.map_or_else(|| made(env), |p| quiet(*p, env))
}

/// A NaN that signals no more.
fn quiet<W: Word>(mut p: Parts<W>, env: &Env) -> Parts<W> {
    let (first, second) = (W::TOP.right(1), W::TOP.right(2));
    if p.kind == Kind::Signalling {
        match env.rules.quiet {
            Quiet::Set => p.digits = p.digits.or(first),
            Quiet::Default => return made(env),
            Quiet::Next => p.digits = p.digits.and(first.not()).or(second),
        }
        p.kind = Kind::Quiet;
    }
    p
}
