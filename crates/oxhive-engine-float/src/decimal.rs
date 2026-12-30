// Public: IEEE 754-2019, 3.5 and 5; Power ISA 3.0B, book I, 5; Cowlishaw, Densely packed decimal encoding, IEE Proceedings 149
//! Decimal numbers, as POWER and S/390 have them: 7, 16 or 34 digits, three in each ten bits.
//!
//! A decimal number is a whole one by a power of ten, and the same amount can be written in several ways: 1.0 and 1.00 are not the same bits. Each operation has a power that it would like, and
//! takes the nearest one to it that has room for the digits. If something is lost, all the digits are used.

pub use crate::parts::Kind;
use crate::parts::{Parts, choose, invalid, made};
use crate::rules::{Env, Pick, flag};
use crate::word::{Bits, Pair, Word};
use std::cmp::Ordering;

/// To which side a result goes that does not fit. These are the eight of POWER.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Way {
    #[default]
    Even,
    Zero,
    Up,
    Down,
    /// The nearest one; in the middle, the one that is further from zero.
    HalfAway,
    /// The nearest one; in the middle, the one that is nearer to zero.
    HalfZero,
    /// Always further from zero.
    Away,
    /// To zero, but a last digit that is 0 or 5 grows: what is rounded again later comes out right.
    Shorter,
}

/// 32, 64 or 128 bits.
pub trait Decimal: Copy + Eq + std::fmt::Debug {
    const WIDTH: u32;
    const DIGITS: u32;
    /// What is added to a power of ten to write it.
    const BIAS: i32;
    /// The last one that can be written.
    const LAST: i32;
    fn bits(self) -> u128;
    fn of_bits(bits: u128) -> Self;
}

macro_rules! decimal {
    ($($(#[$doc:meta])* $name:ident $bits:ident $digits:literal $bias:literal $last:literal;)*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Debug)]
        pub struct $name(pub $bits);
        impl Decimal for $name {
            const WIDTH: u32 = $bits::BITS;
            const DIGITS: u32 = $digits;
            const BIAS: i32 = $bias;
            const LAST: i32 = $last;
            fn bits(self) -> u128 {
                self.0.into()
            }
            fn of_bits(bits: u128) -> Self {
                $name(bits as $bits)
            }
        }
    )*};
}
decimal! {
    D32 u32 7 101 191;
    D64 u64 16 398 767;
    D128 u128 34 6176 12287;
}

/// A decimal number taken apart: `digits` by 10^`power`. In a NaN, the digits are those that it carries.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Whole {
    pub kind: Kind,
    pub negative: bool,
    pub power: i32,
    pub digits: u128,
}

const TENS: [u128; 39] = {
    let mut out = [1; 39];
    let mut at = 1;
    while at < 39 {
        out[at] = out[at - 1] * 10;
        at += 1;
    }
    out
};

/// The three digits of ten bits.
const fn unpack(n: u16) -> u16 {
    let (pqr, stu, wxy, r, u, y) = (n >> 7 & 7, n >> 4 & 7, n & 7, n >> 7 & 1, n >> 4 & 1, n & 1);
    let (pq, st) = (n >> 8 & 3, n >> 5 & 3);
    let (a, b, c) = if n >> 3 & 1 == 0 {
        (pqr, stu, wxy)
    } else {
        match (n >> 1 & 3, st) {
            (0, _) => (pqr, stu, 8 + y),
            (1, _) => (pqr, 8 + u, st << 1 | y),
            (2, _) => (8 + r, stu, pq << 1 | y),
            (_, 0) => (8 + r, 8 + u, pq << 1 | y),
            (_, 1) => (8 + r, pq << 1 | u, 8 + y),
            (_, 2) => (pqr, 8 + u, 8 + y),
            _ => (8 + r, 8 + u, 8 + y),
        }
    };
    a * 100 + b * 10 + c
}
const OF_TEN_BITS: [u16; 1024] = {
    let mut out = [0; 1024];
    let mut at = 0;
    while at < 1024 {
        out[at] = unpack(at as u16);
        at += 1;
    }
    out
};
/// 24 numbers can be written in four ways: the one that is written is the least.
const TO_TEN_BITS: [u16; 1000] = {
    let mut out = [0; 1000];
    let mut at = 1024;
    while at > 0 {
        at -= 1;
        out[OF_TEN_BITS[at] as usize] = at as u16;
    }
    out
};

/// How many digits it has: none for zero.
fn digits(n: u128) -> u32 {
    TENS.partition_point(|t| *t <= n) as u32
}
fn digits_of_pair(n: Pair) -> u32 {
    if n.0 == 0 { digits(n.1) } else { 38 + digits(divide(n, TENS[38]).0.1) }
}

/// By 10^`by`. Whoever calls knows that it fits in 256 bits.
fn by_ten(n: Pair, by: u32) -> Pair {
    let mut n = n;
    let mut by = by;
    while by > 0 {
        let now = by.min(38);
        let low = n.1.times(TENS[now as usize]);
        n = Pair(low.0.wrapping_add(n.0.wrapping_mul(TENS[now as usize])), low.1);
        by -= now;
    }
    n
}

fn divide(n: Pair, by: u128) -> (Pair, u128) {
    let z = by.leading_zeros();
    let by = by << z;
    let first = if z == 0 { 0 } else { n.0 >> (128 - z) };
    let n = n.left(z);
    let (high, rest) = u128::divide(first, n.0, by);
    let (low, rest) = u128::divide(rest, n.1, by);
    (Pair(high, low), rest >> z)
}

/// What is left out of a number that is cut.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Rest {
    Nothing,
    Less,
    Half,
    More,
}

/// Without its last `by` digits. `more`: there was already something after them.
fn cut(n: Pair, by: u32, more: bool) -> (Pair, Rest) {
    if by == 0 {
        return (n, if more { Rest::Less } else { Rest::Nothing });
    }
    if by > 76 {
        return (Pair::ZERO, if more || n != Pair::ZERO { Rest::Less } else { Rest::Nothing });
    }
    // The last of those digits by itself says it, with whether there is anything after it.
    let (mut n, mut left, mut more) = (n, by - 1, more);
    while left > 0 {
        let now = left.min(38);
        let (q, rest) = divide(n, TENS[now as usize]);
        (n, more, left) = (q, more || rest != 0, left - now);
    }
    let (n, last) = divide(n, 10);
    let rest = match (last, more) {
        (0, false) => Rest::Nothing,
        (0..5, _) => Rest::Less,
        (5, false) => Rest::Half,
        _ => Rest::More,
    };
    (n, rest)
}

fn grows(way: Way, negative: bool, digits: u128, rest: Rest) -> bool {
    rest != Rest::Nothing
        && match way {
            Way::Even => rest == Rest::More || rest == Rest::Half && digits & 1 == 1,
            Way::Zero => false,
            Way::Up => !negative,
            Way::Down => negative,
            Way::HalfAway => rest >= Rest::Half,
            Way::HalfZero => rest == Rest::More,
            Way::Away => true,
            Way::Shorter => digits.is_multiple_of(5),
        }
}

pub fn open<D: Decimal>(from: D) -> Whole {
    let n = raw(from);
    Whole { digits: if n.kind == Kind::Infinity { 0 } else { n.digits }, ..n }
}

/// The same, but an infinity has also the digits that are written in it, that say nothing.
pub fn raw<D: Decimal>(from: D) -> Whole {
    let bits = from.bits();
    let groups = (D::DIGITS - 1) / 3;
    let more = D::WIDTH - 6 - 10 * groups;
    let negative = bits >> (D::WIDTH - 1) != 0;
    let first = (bits >> (D::WIDTH - 6)) as i32 & 31;
    let after = (bits >> (10 * groups)) as i32 & ((1 << more) - 1);
    let mut rest = 0;
    for n in (0..groups).rev() {
        rest = rest * 1000 + u128::from(OF_TEN_BITS[(bits >> (10 * n)) as usize & 1023]);
    }
    let (high, digit) = if first >> 3 != 3 { (first >> 3, first & 7) } else { (first >> 1 & 3, 8 | first & 1) };
    let kind = match first {
        30 => Kind::Infinity,
        31 => if after >> (more - 1) != 0 { Kind::Signalling } else { Kind::Quiet },
        _ => {
            let digits = digit as u128 * TENS[D::DIGITS as usize - 1] + rest;
            let kind = if digits == 0 { Kind::Zero } else { Kind::Number };
            return Whole { kind, negative, power: (high << more | after) - D::BIAS, digits };
        }
    };
    Whole { kind, negative, power: 0, digits: rest }
}

/// Written as it is: it has to fit.
fn join<D: Decimal>(n: Whole) -> D {
    let groups = (D::DIGITS - 1) / 3;
    let more = D::WIDTH - 6 - 10 * groups;
    let mut rest = n.digits;
    let mut out = 0;
    for at in 0..groups {
        out |= u128::from(TO_TEN_BITS[(rest % 1000) as usize]) << (10 * at);
        rest /= 1000;
    }
    let (first, after) = match n.kind {
        Kind::Infinity => (30, 0),
        Kind::Zero | Kind::Number => {
            let (power, digit) = ((n.power + D::BIAS) as u32, (rest % 10) as u32);
            let high = power >> more;
            (if digit < 8 { high << 3 | digit } else { 24 | high << 1 | digit & 1 }, power & ((1 << more) - 1))
        }
        kind => (31, u32::from(kind == Kind::Signalling) << (more - 1)),
    };
    D::of_bits(u128::from(n.negative) << (D::WIDTH - 1) | u128::from(first) << (D::WIDTH - 6) | u128::from(after) << (10 * groups) | out)
}

fn number(negative: bool, power: i32, digits: u128) -> Whole {
    Whole { kind: if digits == 0 { Kind::Zero } else { Kind::Number }, negative, power, digits }
}

fn infinity(negative: bool) -> Whole {
    Whole { kind: Kind::Infinity, negative, power: 0, digits: 0 }
}

/// The nearest one to `digits` 10^`power`, and a little more if `more`, whose power is the nearest one to `wanted`.
fn close<D: Decimal>(negative: bool, digits_in: Pair, power: i32, more: bool, wanted: i32, way: Way, env: &mut Env) -> D {
    let (least, last) = (-D::BIAS, D::LAST - D::BIAS);
    let had = digits_of_pair(digits_in) as i32;
    if had == 0 && !more {
        return join(number(negative, wanted.clamp(least, last), 0));
    }
    let tiny = power + had - 1 < least + D::DIGITS as i32 - 1;
    let by = (had - D::DIGITS as i32).max(least - power).max(0);
    let (all, rest) = cut(digits_in, by as u32, more);
    let (mut all, mut power) = (all.1, power + by);
    if rest != Rest::Nothing {
        env.raise(flag::INEXACT | if tiny { flag::UNDERFLOW } else { 0 });
        if grows(way, negative, all, rest) {
            env.raise(flag::GREW);
            all += 1;
            if all == TENS[D::DIGITS as usize] {
                (all, power) = (all / 10, power + 1);
            }
        }
    } else {
        while power < wanted && all.is_multiple_of(10) {
            (all, power) = (all / 10, power + 1);
        }
    }
    // More zeros at the right, if it wants a smaller power, or if its own cannot be written.
    let to = if rest == Rest::Nothing { wanted.max(least).min(last) } else { last };
    if power > to && all != 0 {
        let room = (D::DIGITS - digits(all)).min((power - to) as u32);
        (all, power) = (all * TENS[room as usize], power - room as i32);
    }
    if power > last {
        env.raise(flag::OVERFLOW | flag::INEXACT);
        let stays = match way {
            Way::Zero | Way::Shorter => true,
            Way::Up => negative,
            Way::Down => !negative,
            _ => false,
        };
        if !stays {
            env.raise(flag::GREW);
        }
        return join(if stays { number(negative, last, TENS[D::DIGITS as usize] - 1) } else { infinity(negative) });
    }
    join(number(negative, power, all))
}

/// The NaN that comes out. Which one is chosen as with the binary ones, and it is written with what fits of what it carried.
fn nan<D: Decimal, const N: usize>(all: [Whole; N], env: &mut Env) -> D {
    // The one that signals goes before the other, also where with binary numbers it is not so (POWER).
    let pick = std::mem::replace(&mut env.rules.pick, Pick::SignallingFirst);
    let which = choose(all.map(|n| Parts { kind: n.kind, negative: n.negative, exponent: 0, digits: u128::TOP | n.digits }), env);
    env.rules.pick = pick;
    keep_nan(Whole { kind: Kind::Quiet, negative: which.negative, power: 0, digits: which.digits & ((1 << 113) - 1) })
}

fn keep_nan<D: Decimal>(n: Whole) -> D {
    join(Whole { digits: n.digits % TENS[D::DIGITS as usize - 1], ..n })
}

fn nothing<D: Decimal>(why: u32, env: &mut Env) -> D {
    let _: Parts<u128> = invalid(why, env);
    join(Whole { kind: Kind::Quiet, negative: made::<u128>(env).negative, power: 0, digits: 0 })
}

fn is_nan(n: &Whole) -> bool {
    matches!(n.kind, Kind::Quiet | Kind::Signalling)
}

pub fn add<D: Decimal>(a: D, b: D, way: Way, env: &mut Env) -> D {
    total(open(a), open(b), way, env)
}

pub fn sub<D: Decimal>(a: D, b: D, way: Way, env: &mut Env) -> D {
    let mut b = open(b);
    // A NaN keeps its sign.
    b.negative ^= !is_nan(&b);
    total(open(a), b, way, env)
}

fn total<D: Decimal>(a: Whole, b: Whole, way: Way, env: &mut Env) -> D {
    match (a.kind, b.kind) {
        _ if is_nan(&a) || is_nan(&b) => return nan([a, b], env),
        (Kind::Infinity, Kind::Infinity) if a.negative != b.negative => return nothing(flag::INFINITY_LESS_INFINITY, env),
        (Kind::Infinity, _) => return join(a),
        (_, Kind::Infinity) => return join(b),
        _ => {}
    }
    let wanted = a.power.min(b.power);
    let (high, low) = if a.power >= b.power { (a, b) } else { (b, a) };
    let zero = if a.negative == b.negative { a.negative } else { way == Way::Down };
    if high.digits == 0 || low.digits == 0 {
        let one = if high.digits == 0 { low } else { high };
        let negative = if one.digits == 0 { zero } else { one.negative };
        return close(negative, Pair(0, one.digits), one.power, false, wanted, way, env);
    }
    // 38 digits more are enough: what is still further to the right only says that there is something.
    let far = (high.power - low.power) as u32;
    let by = far.min(38);
    let big = by_ten(Pair(0, high.digits), by);
    let (little, rest) = cut(Pair(0, low.digits), far - by, false);
    let (power, more) = (high.power - by as i32, rest != Rest::Nothing);
    if high.negative == low.negative {
        return close(high.negative, big.sum(little).0, power, more, wanted, way, env);
    }
    let (negative, digits) = match big.cmp(&little) {
        Ordering::Equal => return close(zero, Pair::ZERO, power, false, wanted, way, env),
        Ordering::Less => (low.negative, little.less(big)),
        // What is left over of the little one is taken away too.
        Ordering::Greater => (high.negative, big.less(little).less(Pair(0, more.into()))),
    };
    close(negative, digits, power, more, wanted, way, env)
}

pub fn mul<D: Decimal>(a: D, b: D, way: Way, env: &mut Env) -> D {
    let (a, b) = (open(a), open(b));
    let negative = a.negative ^ b.negative;
    match (a.kind, b.kind) {
        _ if is_nan(&a) || is_nan(&b) => nan([a, b], env),
        (Kind::Infinity, Kind::Zero) | (Kind::Zero, Kind::Infinity) => nothing(flag::INFINITY_BY_ZERO, env),
        (Kind::Infinity, _) | (_, Kind::Infinity) => join(infinity(negative)),
        _ => close(negative, a.digits.times(b.digits), a.power + b.power, false, a.power + b.power, way, env),
    }
}

pub fn div<D: Decimal>(a: D, b: D, way: Way, env: &mut Env) -> D {
    let (a, b) = (open(a), open(b));
    let negative = a.negative ^ b.negative;
    let wanted = a.power - b.power;
    match (a.kind, b.kind) {
        _ if is_nan(&a) || is_nan(&b) => nan([a, b], env),
        (Kind::Infinity, Kind::Infinity) => nothing(flag::INFINITY_BETWEEN_INFINITY, env),
        (Kind::Zero, Kind::Zero) => nothing(flag::ZERO_BETWEEN_ZERO, env),
        (Kind::Infinity, _) => join(infinity(negative)),
        (_, Kind::Infinity) => join(number(negative, -D::BIAS, 0)),
        (_, Kind::Zero) => {
            env.raise(flag::DIVIDED_BY_ZERO);
            join(infinity(negative))
        }
        (Kind::Zero, _) => close(negative, Pair::ZERO, wanted, false, wanted, way, env),
        _ => {
            let by = (D::DIGITS + 1 + digits(b.digits)).saturating_sub(digits(a.digits));
            let (q, rest) = divide(by_ten(Pair(0, a.digits), by), b.digits);
            close(negative, q, wanted - by as i32, rest != 0, wanted, way, env)
        }
    }
}

/// `None` with a NaN. `quiet`: one that does not signal is accepted.
pub fn compare<D: Decimal>(a: D, b: D, quiet: bool, env: &mut Env) -> Option<Ordering> {
    let (a, b) = (open(a), open(b));
    if is_nan(&a) || is_nan(&b) {
        if a.kind == Kind::Signalling || b.kind == Kind::Signalling {
            env.raise(flag::INVALID | flag::SIGNALLING);
        }
        if !quiet {
            env.raise(flag::INVALID | flag::COMPARED);
        }
        return None;
    }
    let sign = |n: &Whole| if n.kind == Kind::Zero { 0 } else if n.negative { -1 } else { 1 };
    if sign(&a) != sign(&b) || sign(&a) == 0 {
        return Some(sign(&a).cmp(&sign(&b)));
    }
    let size = match (a.kind, b.kind) {
        (Kind::Infinity, Kind::Infinity) => Ordering::Equal,
        (Kind::Infinity, _) => Ordering::Greater,
        (_, Kind::Infinity) => Ordering::Less,
        _ => (a.power + digits(a.digits) as i32).cmp(&(b.power + digits(b.digits) as i32)).then_with(|| {
            // Their first digits are worth the same, so they are no more than 33 places apart.
            let far = a.power - b.power;
            by_ten(Pair(0, a.digits), far.max(0) as u32).cmp(&by_ten(Pair(0, b.digits), (-far).max(0) as u32))
        }),
    };
    Some(if a.negative { size.reverse() } else { size })
}

/// The same amount with that power of ten (DQUA). Invalid if it does not fit. `exact`: say what was lost.
pub fn with_power<D: Decimal>(a: D, power: i32, way: Way, exact: bool, env: &mut Env) -> D {
    let n = open(a);
    match n.kind {
        Kind::Quiet | Kind::Signalling => return nan([n], env),
        Kind::Infinity => return nothing(flag::TO_WHOLE, env),
        _ => {}
    }
    if !(-D::BIAS..=D::LAST - D::BIAS).contains(&power) {
        return nothing(flag::TO_WHOLE, env);
    }
    if power <= n.power {
        let by = (n.power - power) as u32;
        if n.digits != 0 && digits(n.digits) + by > D::DIGITS {
            return nothing(flag::TO_WHOLE, env);
        }
        return join(number(n.negative, power, if n.digits == 0 { 0 } else { n.digits * TENS[by as usize] }));
    }
    let (all, rest) = cut(Pair(0, n.digits), (power - n.power) as u32, false);
    let up = grows(way, n.negative, all.1, rest);
    let all = all.1 + u128::from(up);
    if all == TENS[D::DIGITS as usize] {
        return nothing(flag::TO_WHOLE, env);
    }
    if exact && rest != Rest::Nothing {
        env.raise(flag::INEXACT | if up { flag::GREW } else { 0 });
    }
    join(number(n.negative, power, all))
}

/// To the power of another one (DQUA).
pub fn like<D: Decimal>(a: D, model: D, way: Way, env: &mut Env) -> D {
    let (n, m) = (open(a), open(model));
    match (n.kind, m.kind) {
        _ if is_nan(&n) || is_nan(&m) => nan([m, n], env),
        (Kind::Infinity, Kind::Infinity) => join(n),
        (_, Kind::Infinity) => nothing(flag::TO_WHOLE, env),
        _ => with_power(a, m.power, way, true, env),
    }
}

/// With no more than so many digits (DRRND), or as it is if `keep` is 0.
pub fn with_digits<D: Decimal>(a: D, keep: u32, way: Way, env: &mut Env) -> D {
    let n = open(a);
    let had = digits(n.digits);
    match n.kind {
        Kind::Quiet | Kind::Signalling => nan([n], env),
        Kind::Number if keep != 0 && had > keep => {
            let (all, rest) = cut(Pair(0, n.digits), had - keep, false);
            let up = grows(way, n.negative, all.1, rest);
            let (mut all, mut power) = (all.1 + u128::from(up), n.power + (had - keep) as i32);
            if all == TENS[keep as usize] {
                (all, power) = (all / 10, power + 1);
            }
            if power > D::LAST - D::BIAS {
                return nothing(flag::TO_WHOLE, env);
            }
            if rest != Rest::Nothing {
                env.raise(flag::INEXACT | if up { flag::GREW } else { 0 });
            }
            join(number(n.negative, power, all))
        }
        _ => join(n),
    }
}

/// A whole number, still as a decimal one (DRINTX, and DRINTN if not `exact`).
pub fn round_to_whole<D: Decimal>(a: D, way: Way, exact: bool, env: &mut Env) -> D {
    let n = open(a);
    if matches!(n.kind, Kind::Zero | Kind::Number) && n.power < 0 { with_power(a, 0, way, exact, env) } else if is_nan(&n) { nan([n], env) } else { join(n) }
}

/// In another size. Longer, all of it stays the same; shorter, it is rounded.
pub fn convert<D: Decimal, R: Decimal>(a: D, way: Way, env: &mut Env) -> R {
    let n = open(a);
    match n.kind {
        Kind::Quiet | Kind::Signalling => nan([n], env),
        Kind::Infinity => join(n),
        _ => close(n.negative, Pair(0, n.digits), n.power, false, n.power, way, env),
    }
}

/// In another size as it is kept in memory: a NaN that signals goes on signalling, and nothing is raised (DCTDP, and DRSP of a NaN).
pub fn longer<D: Decimal, R: Decimal>(a: D) -> R {
    let n = open(a);
    if is_nan(&n) { keep_nan(n) } else { join(n) }
}

pub fn of_signed<D: Decimal>(n: i128, way: Way, env: &mut Env) -> D {
    close(n < 0, Pair(0, n.unsigned_abs()), 0, false, 0, way, env)
}

/// To a whole number of so many bits, with sign. What does not fit gives the nearest one that there is, and a NaN the least one.
pub fn to_signed<D: Decimal>(a: D, bits: u32, way: Way, env: &mut Env) -> i128 {
    let n = open(a);
    let (least, last) = (i128::MIN >> (128 - bits), i128::MAX >> (128 - bits));
    let out = |env: &mut Env| {
        env.raise(flag::INVALID | flag::TO_WHOLE);
        if n.negative { least } else { last }
    };
    match n.kind {
        Kind::Quiet | Kind::Signalling => {
            env.raise(flag::INVALID | flag::TO_WHOLE | if n.kind == Kind::Signalling { flag::SIGNALLING } else { 0 });
            return least;
        }
        Kind::Zero => return 0,
        Kind::Infinity => return out(env),
        _ => {}
    }
    if n.power + digits(n.digits) as i32 > 38 {
        return out(env);
    }
    let (all, rest) = if n.power >= 0 { (n.digits * TENS[n.power as usize], Rest::Nothing) } else {
        let (all, rest) = cut(Pair(0, n.digits), n.power.unsigned_abs(), false);
        (all.1, rest)
    };
    let up = grows(way, n.negative, all, rest);
    let all = all + u128::from(up);
    if all > last as u128 + u128::from(n.negative) {
        return out(env);
    }
    if rest != Rest::Nothing {
        env.raise(flag::INEXACT | if up { flag::GREW } else { 0 });
    }
    if n.negative { (all as i128).wrapping_neg() } else { all as i128 }
}

/// Its digits, as they are, for the instructions that take a number apart or put it together. `None`: they do not fit in the format.
pub fn made_of<D: Decimal>(n: Whole) -> Option<D> {
    let fits = match n.kind {
        Kind::Zero | Kind::Number => n.digits < TENS[D::DIGITS as usize] && (-D::BIAS..=D::LAST - D::BIAS).contains(&n.power),
        Kind::Refused => false,
        _ => n.digits < TENS[D::DIGITS as usize - 1],
    };
    fits.then(|| join(n))
}

/// Its digits so many places to the left, or to the right if `by` is negative: what goes out is lost, and the power stays (DSCLI, DSCRI).
pub fn moved<D: Decimal>(a: D, by: i32) -> D {
    let n = raw(a);
    let room = D::DIGITS - u32::from(is_nan(&n) || n.kind == Kind::Infinity);
    let far = by.unsigned_abs();
    let digits = if far >= room { 0 } else if by < 0 { n.digits / TENS[far as usize] } else { n.digits % TENS[(room - far) as usize] * TENS[far as usize] };
    join(Whole { digits, kind: if matches!(n.kind, Kind::Zero | Kind::Number) { number(false, 0, digits).kind } else { n.kind }, ..n })
}

/// How the sign goes in a row of digits of four bits (DDEDPD): there is none, or it is the last one, 13 for less and this other for more.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Sign {
    None,
    Last(u8),
}

/// Its last digits, each one in four bits: as many as there is room for in the width of the format.
pub fn to_four_bits<D: Decimal>(a: D, sign: Sign) -> u128 {
    let n = raw(a);
    let (mut out, mut at) = match sign {
        Sign::None => (0, 0),
        Sign::Last(more) => (u128::from(if n.negative { 13 } else { more & 15 }), 4),
    };
    let mut rest = n.digits;
    while at < D::WIDTH {
        out |= (rest % 10) << at;
        (rest, at) = (rest / 10, at + 4);
    }
    out
}

/// A whole number from its digits in four bits each, with the sign after them if `signed` (DENBCD). Invalid if one is not a digit, or not a sign.
pub fn of_four_bits<D: Decimal>(bits: u128, signed: bool, env: &mut Env) -> D {
    let (mut digits, mut at, mut negative) = (0, D::WIDTH, false);
    while at > 0 {
        at -= 4;
        let one = bits >> at & 15;
        if signed && at == 0 {
            if one < 10 {
                return nothing(flag::TO_WHOLE, env);
            }
            negative = matches!(one, 11 | 13);
        } else if one > 9 {
            return nothing(flag::TO_WHOLE, env);
        } else {
            digits = digits * 10 + one;
        }
    }
    join(number(negative, 0, digits))
}

/// Its power as it is written, or -1 for an infinity, -2 for a NaN and -3 for one that signals (DXEX).
pub fn power_of<D: Decimal>(a: D) -> i64 {
    let n = raw(a);
    match n.kind {
        Kind::Zero | Kind::Number => i64::from(n.power + D::BIAS),
        Kind::Infinity => -1,
        Kind::Signalling => -3,
        _ => -2,
    }
}

/// The same digits and sign with a power as [`power_of`] gives it (DIEX). What is none of them makes a NaN.
pub fn with_power_of<D: Decimal>(a: D, power: i64) -> D {
    let n = raw(a);
    let kind = match power {
        0.. if power <= i64::from(D::LAST) => return join(number(n.negative, power as i32 - D::BIAS, n.digits)),
        -1 => Kind::Infinity,
        -3 => Kind::Signalling,
        _ => Kind::Quiet,
    };
    join(Whole { kind, power: 0, ..n })
}

/// Of which class it is, as one of the six bits of DTSTDC: zero, small, normal, infinity, NaN, NaN that signals.
pub fn class<D: Decimal>(a: D) -> u8 {
    let n = open(a);
    match n.kind {
        Kind::Zero => 32,
        Kind::Number if n.power + digits(n.digits) as i32 - 1 < D::DIGITS as i32 - 1 - D::BIAS => 16,
        Kind::Number => 8,
        Kind::Infinity => 4,
        Kind::Signalling => 1,
        _ => 2,
    }
}

/// Which of two powers is greater (DTSTEX): two infinities are equal, and two NaN; nothing else that is not a number can be compared.
pub fn compare_power<D: Decimal>(a: D, b: D) -> Option<Ordering> {
    let (a, b) = (open(a), open(b));
    let finite = |n: &Whole| matches!(n.kind, Kind::Zero | Kind::Number);
    match (finite(&a), finite(&b)) {
        (true, true) => Some(a.power.cmp(&b.power)),
        (false, false) if is_nan(&a) == is_nan(&b) => Some(Ordering::Equal),
        _ => None,
    }
}

/// So many digits, beside those that it has (DTSTSF). One that is not a number cannot be compared.
pub fn compare_digits<D: Decimal>(many: u32, a: D) -> Option<Ordering> {
    let n = open(a);
    match n.kind {
        // None at all is always more than what a zero has.
        Kind::Zero => Some(Ordering::Greater),
        Kind::Number if many == 0 => Some(Ordering::Greater),
        Kind::Number => Some(many.cmp(&digits(n.digits))),
        _ => None,
    }
}
