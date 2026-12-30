// Public: IEEE 754-2019, 5.3 to 5.11, 6 and 9.6; Intel SDM volume 1, 8.3 and 14.5; ARM Architecture Reference Manual, FPMulAdd, FPMin and FPMinNum
//! What is done with one, two or three numbers. Each one is worked out exactly and rounded once.

use crate::format::Format;
use crate::parts::{Kind, Parts, choose, close, close_with, infinity, invalid, open};
use crate::rules::{Env, InfinityByZero, Round, flag};
use crate::word::{Bits, Word};
use std::cmp::Ordering;

/// Says that a number under the normal ones was worked with, unless something else came first.
#[inline(always)]
fn small(any: bool, env: &mut Env) {
    if any {
        env.raise(flag::SMALL_IN);
    }
}

/// Which of two NaNs.
#[cold]
fn nan<W: Word>(a: Parts<W>, b: Parts<W>, env: &mut Env) -> Parts<W> {
    if env.rules.second_first { choose([b, a], env) } else { choose([a, b], env) }
}

/// Two numbers with their signs, added.
#[inline(always)]
fn total<W: Word>(a: Parts<W>, b: Parts<W>, env: &mut Env) -> Parts<W> {
    let nothing = env.round == Round::Down;
    match (a.kind, b.kind) {
        (Kind::Number, Kind::Number) => {}
        _ if a.is_nan() || b.is_nan() => return nan(a, b, env),
        (Kind::Infinity, Kind::Infinity) if a.negative != b.negative => return invalid(flag::INFINITY_LESS_INFINITY, env),
        (Kind::Infinity, _) | (_, Kind::Zero) if a.kind != Kind::Zero || a.negative == b.negative => return a,
        (Kind::Zero, Kind::Zero) => return Parts::of(Kind::Zero, nothing),
        _ => return b,
    }
    let (a, b) = if (a.exponent, a.digits) < (b.exponent, b.digits) { (b, a) } else { (a, b) };
    // There are always ten digits or more of room, so what is lost at the right is only seen in the last one.
    let other = b.digits.jam((a.exponent - b.exponent) as u32);
    if a.negative == b.negative {
        let (digits, carried) = a.digits.sum(other);
        if carried {
            return Parts::number(a.negative, a.exponent + 1, digits.jam(1).or(W::TOP));
        }
        return Parts::number(a.negative, a.exponent, digits);
    }
    Parts::shifted(a.negative, a.exponent, a.digits.less(other), nothing)
}

#[inline]
fn add_parts<F: Format>(a: F, b: F, less: bool, env: &mut Env) -> Parts<F::Word> {
    let ((a, s), (mut b, t)) = (open(a, env), open(b, env));
    if !b.is_nan() {
        b.negative ^= less;
    }
    let out = total(a, b, env);
    small((s || t) && !out.is_nan(), env);
    out
}

#[inline(always)]
pub fn add<F: Format>(a: F, b: F, env: &mut Env) -> F {
    if let Some(out) = a.quick_add(b, env) { out } else { add_to(a, b, env) }
}

#[inline(always)]
pub fn sub<F: Format>(a: F, b: F, env: &mut Env) -> F {
    // A NaN keeps its sign: the quick way never takes one.
    if let Some(out) = a.quick_add(b.negated(), env) { out } else { sub_to(a, b, env) }
}

/// Added with all their digits, and rounded once to another format.
#[inline(never)]
pub fn add_to<F: Format, R: Format>(a: F, b: F, env: &mut Env) -> R {
    let out = add_parts(a, b, false, env);
    close(out.to(), env)
}

#[inline(never)]
pub fn sub_to<F: Format, R: Format>(a: F, b: F, env: &mut Env) -> R {
    let out = add_parts(a, b, true, env);
    close(out.to(), env)
}

#[inline(always)]
pub fn mul<F: Format>(a: F, b: F, env: &mut Env) -> F {
    if let Some(out) = a.quick_mul(b, env) { out } else { mul_to(a, b, env) }
}

#[inline(never)]
pub fn mul_to<F: Format, R: Format>(a: F, b: F, env: &mut Env) -> R {
    let ((a, s), (b, t)) = (open(a, env), open(b, env));
    let negative = a.negative ^ b.negative;
    let out = match (a.kind, b.kind) {
        (Kind::Number, Kind::Number) => {
            let digits = <F::Word as Word>::narrow(a.digits.times(b.digits));
            Parts::shifted(negative, a.exponent + b.exponent + 1, digits, false)
        }
        _ if a.is_nan() || b.is_nan() => nan(a, b, env),
        (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero) => invalid(flag::INFINITY_BY_ZERO, env),
        (Kind::Infinity, _) | (_, Kind::Infinity) => Parts::of(Kind::Infinity, negative),
        _ => Parts::of(Kind::Zero, negative),
    };
    small((s || t) && !out.is_nan(), env);
    close(out.to(), env)
}

#[inline(always)]
pub fn div<F: Format>(a: F, b: F, env: &mut Env) -> F {
    if let Some(out) = a.quick_div(b, env) { out } else { div_to(a, b, env) }
}

#[inline(never)]
pub fn div_to<F: Format, R: Format>(a: F, b: F, env: &mut Env) -> R {
    let ((a, s), (b, t)) = (open(a, env), open(b, env));
    let negative = a.negative ^ b.negative;
    let mut seen = s || t;
    let out = match (a.kind, b.kind) {
        (Kind::Number, Kind::Number) => {
            let below = a.digits < b.digits;
            let (high, low) = if below { (a.digits, F::Word::ZERO) } else { (a.digits.right(1), a.digits.left(F::Word::BITS - 1)) };
            let (q, rest) = Word::divide(high, low, b.digits);
            let digits = if rest == F::Word::ZERO { q } else { q.or(F::Word::ONE) };
            Parts::number(negative, a.exponent - b.exponent - i32::from(below), digits)
        }
        _ if a.is_nan() || b.is_nan() => nan(a, b, env),
        (Kind::Zero, Kind::Zero) => invalid(flag::ZERO_BETWEEN_ZERO, env),
        (Kind::Infinity, Kind::Infinity) => invalid(flag::INFINITY_BETWEEN_INFINITY, env),
        (Kind::Number, Kind::Zero) => {
            env.raise(flag::DIVIDED_BY_ZERO);
            seen = false;
            Parts::of(Kind::Infinity, negative)
        }
        (Kind::Infinity, _) => Parts::of(Kind::Infinity, negative),
        _ => Parts::of(Kind::Zero, negative),
    };
    small(seen && !out.is_nan(), env);
    close(out.to(), env)
}

#[inline(always)]
pub fn sqrt<F: Format>(a: F, env: &mut Env) -> F {
    if let Some(out) = a.quick_sqrt(env) { out } else { sqrt_to(a, env) }
}

#[inline(never)]
pub fn sqrt_to<F: Format, R: Format>(a: F, env: &mut Env) -> R {
    let (a, s) = open(a, env);
    let out = match a.kind {
        Kind::Zero => a,
        _ if a.is_nan() => choose([a], env),
        _ if a.negative => invalid(flag::ROOT_OF_NEGATIVE, env),
        Kind::Number => {
            // An even exponent, so that half of it is a whole number.
            let digits = if a.exponent & 1 == 0 { a.digits.right(1) } else { a.digits };
            Parts::number(false, a.exponent >> 1, digits.root())
        }
        _ => a,
    };
    small(s && !out.is_nan(), env);
    close(out.to(), env)
}

/// What changes in a product that is added: signs of what goes in, that of what comes out (not of a NaN), and by which power of two it is multiplied before it is rounded.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Fused {
    pub less_product: bool,
    pub less_added: bool,
    pub less_result: bool,
    pub scale: i32,
}

/// a * b + c, rounded once.
#[inline(always)]
pub fn mul_add<F: Format>(a: F, b: F, c: F, env: &mut Env) -> F {
    if let Some(out) = a.quick_mul_add(b, c, env) { out } else { mul_add_to(a, b, c, Fused::default(), env) }
}

/// The same with other signs.
#[inline(always)]
pub fn mul_add_with<F: Format>(a: F, b: F, c: F, how: Fused, env: &mut Env) -> F {
    // The sign of the result changes after it is rounded.
    if how.scale == 0
        && let Some(out) = (if how.less_product { a.negated() } else { a }).quick_mul_add(b, if how.less_added { c.negated() } else { c }, env)
    {
        return if how.less_result { out.negated() } else { out };
    }
    mul_add_to(a, b, c, how, env)
}

#[inline(never)]
pub fn mul_add_to<F: Format, R: Format>(a: F, b: F, c: F, how: Fused, env: &mut Env) -> R {
    let ((a, s), (b, t), (c, u)) = (open(a, env), open(b, env), open(c, env));
    let mut out: Parts<F::Word> = fused(a, b, c, how, env);
    small((s || t || u) && !out.is_nan(), env);
    out.exponent += how.scale.clamp(-0x1_0000, 0x1_0000);
    let done: R = close(out.to(), env);
    if how.less_result && !out.is_nan() { done.negated() } else { done }
}

#[inline(always)]
pub(crate) fn fused<W: Word>(a: Parts<W>, b: Parts<W>, mut c: Parts<W>, how: Fused, env: &mut Env) -> Parts<W> {
    let negative = a.negative ^ b.negative ^ how.less_product;
    let lost = matches!((a.kind, b.kind), (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero));
    if a.is_nan() || b.is_nan() || c.is_nan() {
        if lost && c.kind != Kind::Refused {
            match env.rules.infinity_by_zero {
                InfinityByZero::Default if c.kind == Kind::Quiet => return invalid(flag::INFINITY_BY_ZERO, env),
                InfinityByZero::Nothing => {}
                _ => env.raise(flag::INVALID | flag::INFINITY_BY_ZERO),
            }
        }
        let all = [a, b, c];
        return choose(env.rules.order.map(|n| all[usize::from(n % 3)]), env);
    }
    if lost {
        return invalid(flag::INFINITY_BY_ZERO, env);
    }
    c.negative ^= how.less_added;
    if a.kind == Kind::Infinity || b.kind == Kind::Infinity {
        if c.kind == Kind::Infinity && c.negative != negative {
            return invalid(flag::INFINITY_LESS_INFINITY, env);
        }
        return Parts::of(Kind::Infinity, negative);
    }
    if a.kind == Kind::Zero || b.kind == Kind::Zero {
        return total(Parts::of(Kind::Zero, negative), c, env);
    }
    if c.kind == Kind::Infinity {
        return c;
    }
    // With twice the digits nothing of the product is lost.
    let product = a.digits.times(b.digits);
    let by = product.zeros();
    let (product, exponent) = (product.left(by), a.exponent + b.exponent + 1 - by as i32);
    if c.kind == Kind::Zero {
        return Parts::number(negative, exponent, W::narrow(product));
    }
    let added = c.digits.widen();
    let ahead = (exponent, product) >= (c.exponent, added);
    let (first, second, high, sign) = if ahead { (product, added, exponent, negative) } else { (added, product, c.exponent, c.negative) };
    let second = second.jam((exponent - c.exponent).unsigned_abs());
    if negative == c.negative {
        let (digits, carried) = first.sum(second);
        if carried {
            return Parts::number(sign, high + 1, W::narrow(digits).jam(1).or(W::TOP));
        }
        return Parts::number(sign, high, W::narrow(digits));
    }
    let digits = first.less(second);
    if digits == W::Wide::ZERO {
        return Parts::of(Kind::Zero, env.round == Round::Down);
    }
    let by = digits.zeros();
    Parts::number(sign, high - by as i32, W::narrow(digits.left(by)))
}

/// What is left of `a` after taking `b` from it a whole number of times, and the last 64 bits of that number. It is always exact.
/// `near`: the nearest whole number, as IEEE 754 wants (FPREM1). Else the one towards zero (FPREM, `fmod`).
#[inline(never)]
pub fn rem<F: Format>(a: F, b: F, near: bool, env: &mut Env) -> (F, u64) {
    let ((x, s), (y, t)) = (open(a, env), open(b, env));
    let whole = |p, env: &mut Env| close_with(p, F::DIGITS + 1, env);
    if x.is_nan() || y.is_nan() {
        let p = nan(x, y, env);
        return (whole(p, env), 0);
    }
    if x.kind == Kind::Infinity || y.kind == Kind::Zero {
        return (whole(invalid(0, env), env), 0);
    }
    small(s || t, env);
    let far = x.exponent - y.exponent;
    if x.kind == Kind::Zero || y.kind == Kind::Infinity || far < -1 || (far < 0 && !near) {
        return (whole(x, env), 0);
    }
    let by = y.digits;
    let (mut rest, mut times) = (x.digits, 0u64);
    if far < 0 {
        rest = rest.right(1);
    } else if rest >= by {
        (rest, times) = (rest.less(by), 1);
    }
    let mut far = far.max(0) as u32;
    while far > 0 {
        // The guest does not choose how long this takes: 260 turns at most, with 128 bits.
        let now = far.min(F::Word::BITS - 1);
        let (q, r) = Word::divide(rest.right(F::Word::BITS - now), rest.left(now), by);
        times = times.checked_shl(now).unwrap_or(0) | q.low();
        rest = r;
        far -= now;
    }
    let mut negative = x.negative;
    if near {
        let other = by.less(rest);
        if rest > other || (rest == other && times & 1 == 1) {
            (rest, negative, times) = (other, !negative, times.wrapping_add(1));
        }
    }
    (whole(Parts::shifted(negative, y.exponent, rest, x.negative), env), times)
}

/// To a whole number that is still of this format. `exact`: it raises inexact if it was not one.
#[inline(never)]
pub fn round_to_whole<F: Format>(a: F, round: Round, exact: bool, env: &mut Env) -> F {
    let (mut p, s) = open(a, env);
    // FRNDINT says it; ROUNDSD, FIST and CVTSD2SI do not.
    small(s && F::FIRST_IS_WRITTEN, env);
    if p.is_nan() {
        p = choose([p], env);
    } else if p.kind == Kind::Number && p.exponent < F::DIGITS as i32 {
        // Its digits are cut where the point is: that is rounding it to so many.
        if p.exponent < -1 {
            p.digits = F::Word::TOP.or(F::Word::ONE);
            p.exponent = -2;
        }
        let (one, last) = (F::Word::ONE, F::Word::BITS - 1);
        // Two places further to the right, so that there is always a digit over the point.
        let digits = p.digits.jam((1 - p.exponent.min(1)).max(0) as u32);
        let place = p.exponent.max(1);
        let under = one.left(last - place as u32).less(one);
        let rest = digits.and(under);
        let half = under.right(1).sum(one).0;
        let odd = digits.and(under.sum(one).0) != F::Word::ZERO;
        let up = rest != F::Word::ZERO
            && match round {
                Round::Even => rest > half || (rest == half && odd),
                Round::Away => rest >= half,
                Round::Zero => false,
                Round::Up => !p.negative,
                Round::Down => p.negative,
                Round::Odd | Round::OddInfinite => !odd,
            };
        let mut all = digits.and(under.not());
        let mut exponent = place;
        if up {
            let (more, carried) = all.sum(under.sum(one).0);
            all = if carried { more.right(1).or(F::Word::TOP) } else { more };
            exponent += i32::from(carried);
        }
        if rest != F::Word::ZERO && exact {
            env.raise(flag::INEXACT | if up { flag::GREW } else { 0 });
        }
        p = Parts::shifted(p.negative, exponent, all, p.negative);
    }
    close_with(p, F::DIGITS + 1, env)
}

/// How two numbers are, or `None` if there is a NaN. `quiet`: only a signalling one is invalid.
#[inline(always)]
pub fn compare<F: Format>(a: F, b: F, quiet: bool, env: &mut Env) -> Option<Ordering> {
    let ((a, s), (b, t)) = (open(a, env), open(b, env));
    if a.is_nan() || b.is_nan() {
        let signalling = matches!(a.kind, Kind::Signalling | Kind::Refused) || matches!(b.kind, Kind::Signalling | Kind::Refused);
        if signalling || !quiet {
            env.raise(flag::INVALID | if signalling { flag::SIGNALLING } else { 0 } | if quiet { 0 } else { flag::COMPARED });
        }
        return None;
    }
    small(s || t, env);
    Some(order(&a, &b))
}

#[inline(always)]
fn order<W: Word>(a: &Parts<W>, b: &Parts<W>) -> Ordering {
    let size = |p: &Parts<W>| match p.kind {
        Kind::Zero => (i32::MIN, W::ZERO),
        Kind::Infinity => (i32::MAX, W::ZERO),
        _ => (p.exponent, p.digits),
    };
    match (size(a), size(b)) {
        (x, y) if x.0 == i32::MIN && y.0 == i32::MIN => Ordering::Equal,
        _ if a.negative != b.negative => b.negative.cmp(&a.negative),
        (x, y) if a.negative => y.cmp(&x),
        (x, y) => x.cmp(&y),
    }
}

/// What the least and the greatest of two do with a NaN.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Extreme {
    /// It comes out (`minimum` of 2019, FMIN of ARM).
    Nan,
    /// A number goes before a quiet one, and a signalling one comes out (`minNum` of 2008, FMINNM of ARM).
    Number,
    /// A number goes before any (`minimumNumber` of 2019, RISC-V).
    OnlyNumber,
    /// The second one if there is any, invalid even if it is quiet, and also if both are zero (MINPS of x86).
    Second,
}

/// The greatest, or else the least. `sizes`: the one that is further from zero, or nearer. Zero with a sign is less than without.
#[inline]
pub fn extreme<F: Format>(a: F, b: F, greatest: bool, sizes: bool, how: Extreme, env: &mut Env) -> F {
    let ((x, s), (y, t)) = (open(a, env), open(b, env));
    let own = |first: bool, p: Parts<F::Word>| {
        // As it was, unless it was taken as zero. In x86 it comes out as it went in.
        if p.kind == Kind::Zero { F::join(p.negative, 0, F::Word::ZERO) } else if first { a } else { b }
    };
    if x.is_nan() || y.is_nan() {
        let signalling = matches!(x.kind, Kind::Signalling | Kind::Refused) || matches!(y.kind, Kind::Signalling | Kind::Refused);
        let both = x.is_nan() && y.is_nan();
        match how {
            Extreme::Second => {
                env.raise(flag::INVALID | if signalling { flag::SIGNALLING } else { 0 });
                return if y.is_nan() { b } else { own(false, y) };
            }
            Extreme::Number if both || signalling => {}
            Extreme::OnlyNumber if both => {}
            Extreme::Nan => {}
            _ => {
                if signalling {
                    env.raise(flag::INVALID | flag::SIGNALLING);
                }
                return if x.is_nan() { own(false, y) } else { own(true, x) };
            }
        }
        let p = nan(x, y, env);
        return close_with(p, F::DIGITS + 1, env);
    }
    small(s || t, env);
    let mut by = order(&x, &y);
    if sizes {
        let size = |mut p: Parts<F::Word>| {
            p.negative = false;
            p
        };
        by = order(&size(x), &size(y)).then(by);
    }
    if how == Extreme::Second {
        return if by == (if greatest { Ordering::Greater } else { Ordering::Less }) { own(true, x) } else { own(false, y) };
    }
    let by = by.then(y.negative.cmp(&x.negative));
    if (by == Ordering::Greater) == greatest { own(true, x) } else { own(false, y) }
}

/// a * 2^by.
#[inline(never)]
pub fn scale<F: Format>(a: F, by: i32, env: &mut Env) -> F {
    let (mut p, s) = open(a, env);
    if p.is_nan() {
        p = choose([p], env);
    } else {
        small(s, env);
        p.exponent += by.clamp(-0x1_0000, 0x1_0000);
    }
    close(p, env)
}

/// The same number in another format.
#[inline]
pub fn convert<F: Format, R: Format>(a: F, env: &mut Env) -> R {
    let (p, s) = open(a, env);
    if p.is_nan() {
        if R::ONLY_NUMBERS {
            // It is lost: there is nothing to choose.
            return close(Parts::of(Kind::Quiet, p.negative), env);
        }
        let p = choose([p], env);
        return close_with(p.to(), R::DIGITS + 1, env);
    }
    // FLD says it, and FST does not.
    small(s && !F::FIRST_IS_WRITTEN, env);
    // To load a number of 80 bits is not to work with it: its digits are not cut.
    close_with(p.to(), R::DIGITS + 1, env)
}

/// The logarithm in base 2, up to 64 bits. It is worked out with 116 bits after the point and rounded once.
#[inline(never)]
pub fn log2<F: Format<Word = u64>>(a: F, env: &mut Env) -> F {
    let (a, s) = open(a, env);
    match a.kind {
        Kind::Zero => {
            env.raise(flag::DIVIDED_BY_ZERO);
            return infinity(true, env);
        }
        _ if a.is_nan() => {
            let p = choose([a], env);
            return close(p, env);
        }
        _ if a.negative => return close(invalid(0, env), env),
        Kind::Number => {}
        _ => return infinity(false, env),
    }
    small(s, env);
    const POINT: u32 = 116;
    let mut m = a.digits.to_128();
    let mut all = i128::from(a.exponent) << POINT;
    let exact = m == u128::TOP;
    if !exact {
        // Squaring doubles the logarithm: each time that it goes over 2, there is a one.
        for place in (0..POINT).rev() {
            let square = m.times(m);
            if square.zeros() == 0 {
                all |= 1 << place;
                m = u128::narrow(square);
            } else {
                m = u128::narrow(square.left(1));
            }
        }
        all |= 1;
    }
    let p = Parts::shifted(all < 0, (127 - POINT) as i32, all.unsigned_abs(), false);
    close(p.to(), env)
}
