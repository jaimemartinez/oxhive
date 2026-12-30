// Public: IEEE 754-2019, 3.3, 4.3, 5 and 7
//! What every operation gives, worked out again in the slowest and plainest way: with whole numbers of 1024 bits, digit by digit, from the words of the
//! standard. It shares nothing with what it judges but the names.

#![allow(dead_code)] // Each program of tests uses a part of it.

pub mod cases;

use oxhive_engine_float::*;
use std::cmp::Ordering;

/// A whole number of 1024 bits, from the last ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Big([u64; 16]);

impl Big {
    pub fn of(n: u128) -> Big {
        let mut out = [0; 16];
        (out[0], out[1]) = (n as u64, (n >> 64) as u64);
        Big(out)
    }
    pub fn bits(&self) -> i64 {
        (0..16).rev().find(|&n| self.0[n] != 0).map_or(0, |n| n as i64 * 64 + 64 - i64::from(self.0[n].leading_zeros()))
    }
    pub fn left(&self, by: i64) -> Big {
        assert!(by >= 0 && self.bits() + by <= 1024, "the model has no room");
        let (far, by) = (by as usize / 64, by % 64);
        let mut out = [0; 16];
        for n in far..16 {
            out[n] = self.0[n - far] << by | if by > 0 && n > far { self.0[n - far - 1] >> (64 - by) } else { 0 };
        }
        Big(out)
    }
    pub fn right(&self, by: i64) -> Big {
        if by >= 1024 {
            return Big([0; 16]);
        }
        let (far, by) = (by as usize / 64, by % 64);
        let mut out = [0; 16];
        for n in 0..16 - far {
            out[n] = self.0[n + far] >> by | if by > 0 && n + far < 15 { self.0[n + far + 1] << (64 - by) } else { 0 };
        }
        Big(out)
    }
    pub fn more(&self, other: &Big) -> Big {
        let (mut out, mut up) = ([0; 16], false);
        for n in 0..16 {
            let (a, x) = self.0[n].overflowing_add(other.0[n]);
            let (a, y) = a.overflowing_add(u64::from(up));
            (out[n], up) = (a, x | y);
        }
        assert!(!up);
        Big(out)
    }
    pub fn less(&self, other: &Big) -> Big {
        let (mut out, mut down) = ([0; 16], false);
        for n in 0..16 {
            let (a, x) = self.0[n].overflowing_sub(other.0[n]);
            let (a, y) = a.overflowing_sub(u64::from(down));
            (out[n], down) = (a, x | y);
        }
        assert!(!down);
        Big(out)
    }
    pub fn times(&self, other: &Big) -> Big {
        let mut out = [0u64; 16];
        for a in 0..16 {
            let mut up = 0u128;
            for b in 0..16 - a {
                let all = u128::from(self.0[a]) * u128::from(other.0[b]) + u128::from(out[a + b]) + up;
                (out[a + b], up) = (all as u64, all >> 64);
            }
        }
        Big(out)
    }
    pub fn compare(&self, other: &Big) -> Ordering {
        self.0.iter().rev().cmp(other.0.iter().rev())
    }
    pub fn low(&self) -> u128 {
        u128::from(self.0[1]) << 64 | u128::from(self.0[0])
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Value {
    Nan { signalling: bool },
    Infinity { negative: bool },
    /// `size` * 2^`exponent`, and a little more if `more`.
    Number { negative: bool, size: Big, exponent: i64, more: bool },
}
use Value::*;

pub const INVALID: Value = Nan { signalling: false };

/// A format, and its patterns as whole numbers.
pub trait Known: Format + Send + Sync {
    const NAME: &'static str;
    const WIDTH: u32;
    fn of(bits: u128) -> Self;
    fn bits(self) -> u128;
}
macro_rules! known {
    ($($name:ident $kind:ty, $width:literal;)*) => {$(
        impl Known for $name {
            const NAME: &'static str = stringify!($name);
            const WIDTH: u32 = $width;
            fn of(bits: u128) -> Self {
                $name(bits as $kind)
            }
            fn bits(self) -> u128 {
                u128::from(self.0)
            }
        }
    )*};
}
known! { F16 u16, 16; Bf16 u16, 16; F32 u32, 32; F64 u64, 64; F128 u128, 128; }
impl Known for F80 {
    const NAME: &'static str = "F80";
    const WIDTH: u32 = 80;
    fn of(bits: u128) -> Self {
        F80 { head: (bits >> 64) as u16, digits: bits as u64 }
    }
    fn bits(self) -> u128 {
        u128::from(self.head) << 64 | u128::from(self.digits)
    }
}

/// Puts a pattern together from its three parts.
pub fn pattern<F: Known>(negative: bool, exponent: u32, digits: u128) -> F {
    let first = u128::from(F::FIRST_IS_WRITTEN && exponent != 0) << F::DIGITS;
    let place = F::WIDTH - 1 - F::EXPONENT;
    F::of(u128::from(negative) << (F::WIDTH - 1) | u128::from(exponent) << place | first | digits)
}

pub fn read<F: Known>(from: F) -> Value {
    read_with(from, 1)
}

/// `least`: the exponent of those that are under the normal ones, 1 or, in the 68881, 0.
pub fn read_with<F: Known>(from: F, least: u32) -> Value {
    let bits = from.bits();
    let place = F::WIDTH - 1 - F::EXPONENT;
    let negative = bits >> (F::WIDTH - 1) != 0;
    let exponent = (bits >> place) as u32 & F::LAST;
    let digits = bits & ((1 << F::DIGITS) - 1);
    if exponent == F::LAST {
        return if digits == 0 { Infinity { negative } } else { Nan { signalling: digits >> (F::DIGITS - 1) == 0 } };
    }
    let first = if F::FIRST_IS_WRITTEN { bits >> F::DIGITS & 1 } else { u128::from(exponent != 0) };
    Number { negative, size: Big::of(first << F::DIGITS | digits), exponent: i64::from(exponent.max(least)) - i64::from(F::BIAS) - i64::from(F::DIGITS), more: false }
}

/// A whole number near `size` / 2^`by`, and what was left out: 0 nothing, 1 less than half, 2 half, 3 more.
fn cut(size: &Big, by: i64, more: bool) -> (Big, u8) {
    if by <= 0 {
        return (size.left(-by), u8::from(more));
    }
    let whole = size.right(by);
    let half = size.right(by - 1).low() & 1 == 1;
    let under = more || (by > 1 && if by > 1024 { size.bits() != 0 } else { whole.left(by).more(&Big::of(u128::from(half)).left(by - 1)) != *size });
    (whole, u8::from(half) * 2 + u8::from(under))
}

fn goes_up(round: Round, negative: bool, odd: bool, rest: u8) -> bool {
    rest != 0
        && match round {
            Round::Even => rest == 3 || (rest == 2 && odd),
            Round::Away => rest >= 2,
            Round::Zero => false,
            Round::Up => !negative,
            Round::Down => negative,
            Round::Odd | Round::OddInfinite => !odd,
        }
}

fn rounded(size: &Big, by: i64, more: bool, negative: bool, round: Round) -> (Big, bool) {
    let (whole, rest) = cut(size, by, more);
    let up = goes_up(round, negative, whole.low() & 1 == 1, rest);
    (if up { whole.more(&Big::of(1)) } else { whole }, rest != 0)
}

/// The pattern of a result and the flags of IEEE 754. `None`: any quiet NaN.
pub fn write<F: Known>(value: Value, env: &Env) -> (Option<F>, u32) {
    let keep = match env.rules.digits_80 {
        _ if !F::FIRST_IS_WRITTEN => F::DIGITS + 1,
        Digits80::All => 64,
        Digits80::As64 => 53,
        Digits80::As32 => 24,
    };
    write_with(value, keep, env)
}

pub fn write_with<F: Known>(value: Value, keep: u32, env: &Env) -> (Option<F>, u32) {
    let low = F::FIRST_IS_WRITTEN && env.rules.low_80;
    let (negative, size, exponent, more) = match value {
        Nan { .. } => return (None, 0),
        Infinity { negative } => return (Some(infinity(negative, low)), 0),
        Number { negative, size, exponent, more } => (negative, size, exponent, more),
    };
    if size.bits() == 0 {
        assert!(!more);
        return (Some(pattern(negative, 0, 0)), 0);
    }
    let least = i64::from(!low) - i64::from(F::BIAS);
    let last = i64::from(F::BIAS);
    let keep = i64::from(keep);
    // As if the exponent had no end.
    let free = exponent + size.bits() - keep;
    let (whole, _) = rounded(&size, free - exponent, more, negative, env.round);
    let small = if env.rules.tiny == Tiny::After { free + whole.bits() - 1 < least } else { exponent + size.bits() - 1 < least };
    // And with its end: the last digit cannot be worth less than that of the least one.
    let place = free.max(least - keep + 1);
    let (whole, inexact) = rounded(&size, place - exponent, more, negative, env.round);
    let mut flags = if inexact { flag::INEXACT } else { 0 };
    if inexact && small {
        flags |= flag::UNDERFLOW;
    }
    if place + whole.bits() - 1 > last {
        let greatest = match env.round {
            Round::Zero | Round::Odd => true,
            Round::Up => negative,
            Round::Down => !negative,
            _ => false,
        };
        let digits = ((1u128 << (keep - 1)) - 1) << (i64::from(F::DIGITS) + 1 - keep);
        return (Some(if greatest { pattern(negative, F::LAST - 1, digits) } else { infinity(negative, low) }), flag::OVERFLOW | flag::INEXACT);
    }
    // Its digits, where the format has them.
    let top = place + whole.bits() - 1;
    let field = if whole.bits() == 0 || top < least { 0 } else { top + i64::from(F::BIAS) };
    let unit = field.max(i64::from(!low)) - i64::from(F::BIAS) - i64::from(F::DIGITS);
    let digits = if place >= unit { whole.left(place - unit) } else { whole.right(unit - place) }.low() & ((1 << F::DIGITS) - 1);
    if low && field == 0 && top == least {
        return (Some(F::of(u128::from(negative) << (F::WIDTH - 1) | 1 << F::DIGITS | digits)), flags);
    }
    (Some(pattern(negative, field as u32, digits)), flags)
}

fn infinity<F: Known>(negative: bool, low: bool) -> F {
    if low { F::of((u128::from(negative) << F::EXPONENT | u128::from(F::LAST)) << (F::WIDTH - 1 - F::EXPONENT)) } else { pattern(negative, F::LAST, 0) }
}

fn zero(negative: bool) -> Value {
    Number { negative, size: Big::of(0), exponent: 0, more: false }
}

fn is_zero(v: &Value) -> bool {
    matches!(v, Number { size, .. } if size.bits() == 0)
}

fn negative(v: &Value) -> bool {
    matches!(v, Infinity { negative: true } | Number { negative: true, .. })
}

/// What NaNs do before anything else: invalid if one is signalling.
fn nans(all: &[Value]) -> Option<(Value, u32)> {
    all.iter().any(|v| matches!(v, Nan { .. })).then(|| (INVALID, if all.contains(&Nan { signalling: true }) { flag::INVALID } else { 0 }))
}

pub fn sum(a: Value, b: Value, env: &Env) -> (Value, u32) {
    if let Some(out) = nans(&[a, b]) {
        return out;
    }
    match (a, b) {
        (Infinity { negative: x }, Infinity { negative: y }) if x != y => (INVALID, flag::INVALID),
        (Infinity { .. }, _) => (a, 0),
        (_, Infinity { .. }) => (b, 0),
        (Number { negative: x, size: mut p, exponent: mut e, .. }, Number { negative: y, size: mut q, exponent: mut f, .. }) => {
            let nothing = zero(if x == y { x } else { env.round == Round::Down });
            if p.bits() == 0 || q.bits() == 0 {
                return (if p.bits() != 0 { a } else if q.bits() != 0 { b } else { nothing }, 0);
            }
            let (mut x, mut y) = (x, y);
            if e + p.bits() < f + q.bits() {
                (x, y, p, q, e, f) = (y, x, q, p, f, e);
            }
            if e - (f + q.bits()) > 200 {
                // So far away that all that matters of the second one is its side: a little more, or one less of a very small unit and a little more.
                let far = p.left(200);
                let size = if x == y { far } else { far.less(&Big::of(1)) };
                return (Number { negative: x, size, exponent: e - 200, more: true }, 0);
            }
            let unit = e.min(f);
            let (p, q) = (p.left(e - unit), q.left(f - unit));
            if x == y {
                return (Number { negative: x, size: p.more(&q), exponent: unit, more: false }, 0);
            }
            match p.compare(&q) {
                Ordering::Equal => (nothing, 0),
                Ordering::Greater => (Number { negative: x, size: p.less(&q), exponent: unit, more: false }, 0),
                Ordering::Less => (Number { negative: y, size: q.less(&p), exponent: unit, more: false }, 0),
            }
        }
        _ => unreachable!(),
    }
}

pub fn opposite(v: Value) -> Value {
    match v {
        Infinity { negative } => Infinity { negative: !negative },
        Number { negative, size, exponent, more } => Number { negative: !negative, size, exponent, more },
        nan => nan,
    }
}

pub fn product(a: Value, b: Value) -> (Value, u32) {
    if let Some(out) = nans(&[a, b]) {
        return out;
    }
    let sign = negative(&a) != negative(&b);
    match (a, b) {
        (Infinity { .. }, other) | (other, Infinity { .. }) => if is_zero(&other) { (INVALID, flag::INVALID) } else { (Infinity { negative: sign }, 0) },
        (Number { size: p, exponent: e, .. }, Number { size: q, exponent: f, .. }) => (Number { negative: sign, size: p.times(&q), exponent: e + f, more: false }, 0),
        _ => unreachable!(),
    }
}

pub fn product_and_sum(a: Value, b: Value, c: Value, env: &Env) -> (Value, u32) {
    // Infinity by zero is invalid also if a quiet NaN is added.
    let (p, lost) = if nans(&[a, b]).is_none() { product(a, b) } else { (INVALID, 0) };
    if let Some((nan, flags)) = nans(&[a, b, c]) {
        return (nan, flags | lost);
    }
    if lost != 0 {
        return (INVALID, lost);
    }
    sum(p, c, env)
}

pub fn quotient(a: Value, b: Value) -> (Value, u32) {
    if let Some(out) = nans(&[a, b]) {
        return out;
    }
    let sign = negative(&a) != negative(&b);
    match (a, b) {
        (Infinity { .. }, Infinity { .. }) => (INVALID, flag::INVALID),
        (Infinity { .. }, _) => (Infinity { negative: sign }, 0),
        (_, Infinity { .. }) => (zero(sign), 0),
        _ if is_zero(&a) && is_zero(&b) => (INVALID, flag::INVALID),
        _ if is_zero(&b) => (Infinity { negative: sign }, flag::DIVIDED_BY_ZERO),
        _ if is_zero(&a) => (zero(sign), 0),
        (Number { size: p, exponent: e, .. }, Number { size: q, exponent: f, .. }) => {
            // Both with the same number of digits, and one digit of the quotient after another.
            let (x, y) = (p.bits(), q.bits());
            let (mut rest, by) = (p.low() << (114 - x), q.low() << (114 - y));
            let mut out = 0u128;
            for _ in 0..120 {
                out <<= 1;
                if rest >= by {
                    rest -= by;
                    out |= 1;
                }
                rest <<= 1;
            }
            (Number { negative: sign, size: Big::of(out), exponent: e + x - f - y - 119, more: rest != 0 }, 0)
        }
        _ => unreachable!(),
    }
}

pub fn root(a: Value) -> (Value, u32) {
    if let Some(out) = nans(&[a]) {
        return out;
    }
    match a {
        _ if is_zero(&a) => (a, 0),
        _ if negative(&a) => (INVALID, flag::INVALID),
        Number { size, exponent, .. } => {
            let (mut size, mut exponent) = (size.low(), exponent);
            // Its first digit where the first two come down from.
            let mut by = i64::from(size.leading_zeros()) - 13;
            by += (exponent - by) & 1;
            (size, exponent) = (size << by, exponent - by);
            // As by hand: two digits come down and one goes up.
            let (mut out, mut rest) = (0u128, 0u128);
            for turn in 0..118 {
                let two = if turn < 58 { size >> (114 - 2 * turn) & 3 } else { 0 };
                rest = rest << 2 | two;
                let next = out << 2 | 1;
                out <<= 1;
                if rest >= next {
                    rest -= next;
                    out |= 1;
                }
            }
            (Number { negative: false, size: Big::of(out), exponent: exponent / 2 - 60, more: rest != 0 }, 0)
        }
        _ => (a, 0),
    }
}

/// `a` less the nearest whole number of times `b` (or the one towards zero), and the last bits of that number.
pub fn remainder(a: Value, b: Value, near: bool) -> (Value, u32, u64) {
    if let Some((nan, flags)) = nans(&[a, b]) {
        return (nan, flags, 0);
    }
    match (a, b) {
        (Infinity { .. }, _) => (INVALID, flag::INVALID, 0),
        _ if is_zero(&b) => (INVALID, flag::INVALID, 0),
        (_, Infinity { .. }) => (a, 0, 0),
        _ if is_zero(&a) => (a, 0, 0),
        (Number { negative, size: p, exponent: e, .. }, Number { size: q, exponent: f, .. }) => {
            let (p, q) = (p.low(), q.low());
            // In units of the smaller one of both, `b` may be too long: then `a` is less than half of it, or it is brought there.
            let (mut rest, mut times, by, unit);
            if e >= f {
                (rest, times, by, unit) = (p % q, (p / q) as u64, q, f);
                for _ in 0..e - f {
                    (rest, times) = (rest << 1, times << 1);
                    if rest >= q {
                        (rest, times) = (rest - q, times | 1);
                    }
                }
            } else {
                if f - e > 12 && (128 - i64::from(q.leading_zeros())) + f - e > 126 {
                    return (a, 0, 0);
                }
                (by, unit) = (q << (f - e), e);
                (rest, times) = (p % by, (p / by) as u64);
            }
            let mut sign = negative;
            if near && (rest << 1 > by || (rest << 1 == by && times & 1 == 1)) {
                (rest, times, sign) = (by - rest, times.wrapping_add(1), !sign);
            }
            (if rest == 0 { zero(negative) } else { Number { negative: sign, size: Big::of(rest), exponent: unit, more: false } }, 0, times)
        }
        _ => unreachable!(),
    }
}

/// To a whole number, that is still of the format.
pub fn whole(a: Value, round: Round) -> (Value, u32) {
    if let Some(out) = nans(&[a]) {
        return out;
    }
    match a {
        Number { negative, size, exponent, .. } if exponent < 0 => {
            let (size, inexact) = rounded(&size, -exponent, false, negative, round);
            (Number { negative, size, exponent: 0, more: false }, if inexact { flag::INEXACT } else { 0 })
        }
        _ => (a, 0),
    }
}

/// To a whole number of so many bits: `None` if there is none.
pub fn integer(a: Value, round: Round, signed: bool, bits: u32) -> (Option<i128>, u32) {
    let (v, flags) = whole(a, round);
    if let Number { negative, size, exponent, .. } = v {
        let most = if signed { (1u128 << (bits - 1)) - u128::from(!negative) } else if negative { 0 } else { u128::MAX >> (128 - bits) };
        if size.bits() + exponent <= 128 || size.bits() == 0 {
            let size = if size.bits() == 0 { 0 } else { size.left(exponent).low() };
            if size <= most {
                return (Some(if negative { (size as i128).wrapping_neg() } else { size as i128 }), flags);
            }
        }
    }
    (None, flag::INVALID)
}

pub fn of_integer(n: i128) -> Value {
    Number { negative: n < 0, size: Big::of(n.unsigned_abs()), exponent: 0, more: false }
}

pub fn order(a: Value, b: Value) -> Option<Ordering> {
    let env = Env::new(Rules::ARM);
    match (a, b) {
        (Nan { .. }, _) | (_, Nan { .. }) => None,
        (Infinity { negative: x }, Infinity { negative: y }) => Some(y.cmp(&x)),
        (Infinity { negative }, _) => Some(if negative { Ordering::Less } else { Ordering::Greater }),
        (_, Infinity { negative }) => Some(if negative { Ordering::Greater } else { Ordering::Less }),
        _ => {
            let (d, _) = sum(a, opposite(b), &env);
            Some(if is_zero(&d) { Ordering::Equal } else if negative(&d) { Ordering::Less } else { Ordering::Greater })
        }
    }
}

/// The logarithm in base 2 of a number over zero, with 180 bits after the point: that of its digits by the series of atanh, divided between that of 2.
pub fn log2(a: Value) -> Value {
    const POINT: i64 = 180;
    let Number { size, exponent, .. } = a else { panic!() };
    let e = exponent + size.bits() - 1;
    // (m - 1) / (m + 1), with m from 1 to 2.
    let one = Big::of(1).left(size.bits() - 1);
    let part = |up: Big, down: Big| divided(&up.left(POINT), &down);
    let series = |t: Big| {
        let square = t.times(&t).right(POINT);
        let (mut term, mut out) = (t, Big::of(0));
        for n in 0.. {
            if term.bits() == 0 {
                break;
            }
            out = out.more(&divided(&term, &Big::of(2 * n + 1)));
            term = term.times(&square).right(POINT);
        }
        out
    };
    let two = series(part(Big::of(1), Big::of(3)));
    let digits = divided(&series(part(size.less(&one), size.more(&one))).left(POINT), &two);
    if digits.bits() == 0 {
        return of_integer(e.into());
    }
    let whole = Big::of(u128::from(e.unsigned_abs())).left(POINT);
    let (negative, size) = if e >= 0 { (false, whole.more(&digits)) } else { (true, whole.less(&digits)) };
    Number { negative, size, exponent: -POINT, more: true }
}

pub fn divided(a: &Big, by: &Big) -> Big {
    let (mut rest, mut out) = (*a, Big::of(0));
    for place in (0..=a.bits() - by.bits()).rev() {
        let one = by.left(place);
        if rest.compare(&one) != Ordering::Less {
            rest = rest.less(&one);
            out = out.more(&Big::of(1).left(place));
        }
    }
    out
}
