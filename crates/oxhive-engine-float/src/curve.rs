// Public: Intel SDM volume 1, 8.3.6 to 8.3.11, and volume 2, the pages of each instruction; MC68881/MC68882 User's Manual, 4; Muller, Elementary Functions
//! The functions of the 387 and of the 68881 that are not exact: circles, logarithms and powers.
//!
//! Each one is worked out with 128 digits, of which more than 100 are right, and rounded once to the 64 of the result, to the side that was asked. No real
//! processor gives always that last digit: Intel says that its own may be one unit away. What is defined is the same: the special cases, the flags, and
//! that the 387 goes round the circle with a number of 66 digits in place of pi.
//!
//! None of these results is ever exact but in a few places that are looked at one by one, so one more digit is always set: there was something more.

use crate::format::F80;
use crate::parts::{Kind, Parts, choose, close, close_with, invalid, open};
use crate::rules::{Env, Round, Rules, flag};
use crate::word::{Bits, Pair, Word};

type N = Parts<u128>;

const fn n(exponent: i32, digits: u128) -> N {
    Parts { kind: Kind::Number, negative: false, exponent, digits }
}

const ONE: N = n(0, 1 << 127);
const TWO: N = n(1, 1 << 127);
const LN_2: N = n(-1, 0xb17217f7_d1cf79ab_c9e3b398_03f2f6af);
const ONE_LN_2: N = n(0, 0xb8aa3b29_5c17f0bb_be87fed0_691d3e88);
const LN_10: N = n(1, 0x935d8ddd_aaa8ac16_ea56d62b_82d30a28);
const ONE_LN_10: N = n(-2, 0xde5bd8a9_37287195_355baaaf_ad33dc32);
const LOG2_10: N = n(1, 0xd49a784b_cd1b8afe_492bf6ff_4dafdb4c);
const LOG10_2: N = n(-2, 0x9a209a84_fbcff798_8f8959ac_0b7c9178);
const E: N = n(1, 0xadf85458_a2bb4a9a_afdc5620_273d3cf1);
const PI: N = n(1, 0xc90fdaa2_2168c234_c4c6628b_80dc1cd1);
const HALF_PI: N = n(0, PI.digits);
const ROOT_2: u128 = 0xb504f333_f9de6484_597d89b3_754abe9f;

/// Half a turn between two, from 2^0: the one of the 387, and one with 256 digits.
const SHORT: Pair = Pair(0xc90fdaa2_2168c234_c0000000_00000000, 0);
const LONG: Pair = Pair(PI.digits, 0x29024e08_8a67cc74_020bbea6_3b139b22);

impl N {
    fn by(self, b: N) -> N {
        if self.kind == Kind::Zero || b.kind == Kind::Zero {
            return Parts::of(Kind::Zero, self.negative ^ b.negative);
        }
        Parts::shifted(self.negative ^ b.negative, self.exponent + b.exponent + 1, u128::narrow(self.digits.times(b.digits)), false)
    }

    /// Between a number that is not zero.
    fn between(self, b: N) -> N {
        if self.kind == Kind::Zero {
            return Parts::of(Kind::Zero, self.negative ^ b.negative);
        }
        let below = self.digits < b.digits;
        let (high, low) = if below { (self.digits, 0) } else { (self.digits >> 1, self.digits << 127) };
        let (q, rest) = u128::divide(high, low, b.digits);
        Parts::number(self.negative ^ b.negative, self.exponent - b.exponent - i32::from(below), q | u128::from(rest != 0))
    }

    fn plus(self, b: N) -> N {
        match (self.kind, b.kind) {
            (Kind::Zero, _) => return b,
            (_, Kind::Zero) => return self,
            _ => {}
        }
        let (a, b) = if (self.exponent, self.digits) < (b.exponent, b.digits) { (b, self) } else { (self, b) };
        let other = b.digits.jam((a.exponent - b.exponent) as u32);
        if a.negative == b.negative {
            let (digits, carried) = a.digits.overflowing_add(other);
            return if carried { Parts::number(a.negative, a.exponent + 1, digits.jam(1) | u128::TOP) } else { Parts::number(a.negative, a.exponent, digits) };
        }
        Parts::shifted(a.negative, a.exponent, a.digits - other, false)
    }

    fn less(self, b: N) -> N {
        self.plus(b.opposite())
    }

    fn opposite(mut self) -> N {
        self.negative = !self.negative;
        self
    }

    fn size(mut self) -> N {
        self.negative = false;
        self
    }

    fn with_sign(mut self, negative: bool) -> N {
        self.negative = negative;
        self
    }

    /// Times 2^`by`.
    fn times_two(mut self, by: i32) -> N {
        self.exponent += by;
        self
    }

    /// Of a number that is not negative.
    fn root(self) -> N {
        if self.kind == Kind::Zero {
            return self;
        }
        Parts::number(false, self.exponent >> 1, if self.exponent & 1 == 0 { self.digits >> 1 } else { self.digits }.root())
    }

    fn count(whole: i32) -> N {
        Parts::shifted(whole < 0, 127, whole.unsigned_abs().into(), false)
    }

    /// The nearest whole number, up to 2^30.
    fn near(self) -> i32 {
        if self.kind == Kind::Zero || self.exponent < -1 {
            return 0;
        }
        let twice = (self.digits >> (126 - self.exponent.min(29))) as i32;
        let whole = (twice + 1) >> 1;
        if self.negative { -whole } else { whole }
    }

    /// If it is a whole number of no more than 30 digits.
    fn whole(self) -> Option<i32> {
        if self.kind == Kind::Zero {
            return Some(0);
        }
        if !(0..30).contains(&self.exponent) || self.digits << (self.exponent + 1) != 0 {
            return None;
        }
        Some(self.near())
    }

    /// Its size as a part of 2^128. It is less than one.
    fn part(self) -> u128 {
        if self.kind == Kind::Zero { 0 } else { self.digits.checked_shr((-1 - self.exponent) as u32).unwrap_or(0) }
    }

    /// There is something more after the last digit.
    fn more(mut self) -> N {
        self.digits |= 1;
        self
    }

    /// Less than 2^-40: two steps of a series are enough.
    fn tiny(self) -> bool {
        self.kind == Kind::Zero || self.exponent < -40
    }

    /// x + `c` x^3.
    fn and_cube(self, c: N) -> N {
        self.by(ONE.plus(self.by(self).by(c)))
    }
}

/// One, and each one after it the one before between the next number and, if `by` is 2, also the one after that. Here 2^127 is one.
const fn factorials(from: u128, by: u128) -> [u128; 17] {
    let mut out = [1 << 127; 17];
    let mut at = 1;
    while at < 17 {
        let next = from + by * (at as u128 - 1);
        out[at] = out[at - 1] / if by == 2 { next * (next + 1) } else { next };
        at += 1;
    }
    out
}
/// 1 / (n + 1)!, 1 / (2 n + 1)! and 1 / (2 n)!: for (e^x - 1) / x, the sine and the cosine.
const POWER: [u128; 17] = factorials(2, 1);
const SINE: [u128; 17] = factorials(2, 2);
const COSINE: [u128; 17] = factorials(1, 2);
/// 1, 1 / 3, 1 / 5.
const ODD: [u128; 26] = {
    let mut out = [0; 26];
    let mut at = 0;
    while at < 26 {
        out[at] = (1 << 127) / (2 * at as u128 + 1);
        at += 1;
    }
    out
};

fn high(a: u128, b: u128) -> u128 {
    a.times(b).0
}

/// The first one, and `z` by the second one, and `z` by itself by the third one, or with every other sign changed. `z` is a part of 2^128.
fn series(z: u128, by: &[u128], less: bool) -> N {
    let sum = by.iter().rev().fold(0, |sum, c| if less { c - high(z, sum) } else { c + high(z, sum) });
    Parts::shifted(false, 0, sum, false)
}

/// e^x - 1, for no more than half of ln 2, or a little more.
fn small_power(x: N) -> N {
    let mut x = x;
    if x.kind == Kind::Zero {
        return x;
    }
    if x.tiny() {
        let third = Parts::shifted(false, 0, ODD[1], false);
        return x.by(ONE.plus(x.times_two(-1).by(ONE.plus(x.by(third)))));
    }
    // Divided by 64, and then six times twice: (1 + e)^2 - 1 is e (2 + e).
    let halves = (x.exponent + 8).clamp(0, 8);
    x.exponent -= halves;
    let mut out = x.by(series(x.part(), &POWER, x.negative));
    for _ in 0..halves {
        out = out.by(TWO.plus(out));
    }
    out
}

/// What is so big that its power has no place in any format. More does not change anything.
fn held(x: N) -> N {
    if x.kind == Kind::Number && x.exponent >= 20 { Parts::number(x.negative, 20, u128::TOP) } else { x }
}

/// 2^k (1 + e): both of them, for the power `x` of e.
fn power(x: N) -> (i32, N) {
    let k = x.by(ONE_LN_2).near();
    (k, small_power(if k == 0 { x } else { x.less(N::count(k).by(LN_2)) }))
}

/// The same for the power `x` of 2, where the whole part is exact.
fn power_of_two(x: N) -> (i32, N) {
    let k = x.near();
    (k, small_power(x.less(N::count(k)).by(LN_2)))
}

fn whole_power((k, e): (i32, N)) -> N {
    ONE.plus(e).times_two(k)
}

fn power_less_one((k, e): (i32, N)) -> N {
    if k == 0 { e } else { whole_power((k, e)).less(ONE) }
}

/// The number whose hyperbolic tangent is `s`, that is less than 0.18.
fn hyperbolic_angle(s: N) -> N {
    let z = s.by(s);
    if z.kind == Kind::Zero { s } else { s.by(series(z.part(), &ODD, false)) }
}

/// The whole part of the logarithm in base 2, and that of what is left, natural.
fn logarithm(x: N) -> (i32, N) {
    let over = x.digits > ROOT_2;
    let m = Parts::number(false, -i32::from(over), x.digits);
    (x.exponent + i32::from(over), hyperbolic_angle(m.less(ONE).between(m.plus(ONE))).times_two(1))
}

fn natural(x: N) -> N {
    let (k, rest) = logarithm(x);
    N::count(k).by(LN_2).plus(rest)
}

fn of_two(x: N) -> N {
    let (k, rest) = logarithm(x);
    N::count(k).plus(rest.by(ONE_LN_2))
}

/// The natural logarithm of 1 + x, with x over -1.
fn natural_of_more(x: N) -> N {
    if x.tiny() {
        // x (1 - x / 2 (1 - 2 x / 3))
        let third = Parts::shifted(false, 0, ODD[1], false);
        return x.by(ONE.less(x.times_two(-1).by(ONE.less(x.times_two(1).by(third)))));
    }
    // Between the root of one half and that of two, near enough.
    if x.exponent < -2 { hyperbolic_angle(x.between(TWO.plus(x))).times_two(1) } else { natural(ONE.plus(x)) }
}

/// The angle whose tangent is `q`, from 0 to 1.
fn angle(mut q: N) -> N {
    if q.tiny() {
        return if q.kind == Kind::Zero { q } else { q.and_cube(Parts::shifted(true, 0, ODD[1], false)) };
    }
    let mut twice = 0;
    while q.exponent >= -3 {
        q = q.between(ONE.plus(ONE.plus(q.by(q)).root()));
        twice += 1;
    }
    q.by(series(q.by(q).part(), &ODD[..21], true)).times_two(twice)
}

/// The angle of the point (x, y), neither of them zero.
fn direction(y: N, x: N) -> N {
    let (a, b) = (y.size(), x.size());
    let out = if (a.exponent, a.digits) <= (b.exponent, b.digits) { angle(a.between(b)) } else { HALF_PI.less(angle(b.between(a))) };
    (if x.negative { PI.less(out) } else { out }).with_sign(y.negative)
}

/// In which quarter of the circle an angle ends, and what is left to the nearest one. `quarter` is how long one is.
fn round_the_circle(x: N, quarter: Pair) -> (u32, N) {
    if x.exponent < -1 {
        return (0, x);
    }
    // Everything is in units of the last digit of `quarter`.
    let (mut rest, mut turns) = (Pair(x.digits, 0), 0u32);
    if x.exponent < 0 {
        rest = rest.jam(1);
    }
    for turn in 0..=x.exponent.max(0) {
        let over = turn > 0 && rest.0 >> 127 != 0;
        if turn > 0 {
            (rest, turns) = (rest.left(1), turns << 1);
        }
        if over || rest >= quarter {
            (rest, turns) = (rest.less(quarter), turns | 1);
        }
    }
    let other = quarter.less(rest);
    let mut negative = x.negative;
    if rest > other {
        (rest, turns, negative) = (other, turns.wrapping_add(1), !negative);
    }
    let turns = if x.negative { turns.wrapping_neg() } else { turns };
    let by = rest.zeros();
    if by == 256 {
        return (turns & 3, Parts::of(Kind::Zero, negative));
    }
    (turns & 3, Parts::number(negative, -(by as i32), u128::narrow(rest.left(by))))
}

/// The sine and the cosine.
fn circle(x: N, quarter: Pair) -> (N, N) {
    let (turns, r) = round_the_circle(x, quarter);
    let (sine, cosine) = if r.tiny() {
        let sixth = N { negative: true, ..Parts::shifted(false, 0, ODD[1] >> 1, false) };
        (if r.kind == Kind::Zero { r } else { r.and_cube(sixth) }, ONE.less(r.by(r).times_two(-1)))
    } else {
        let z = r.by(r).part();
        (r.by(series(z, &SINE, true)), series(z, &COSINE, true))
    };
    match turns {
        0 => (sine, cosine),
        1 => (cosine, sine.opposite()),
        2 => (sine.opposite(), cosine.opposite()),
        _ => (cosine.opposite(), sine),
    }
}

fn tangent(x: N, quarter: Pair) -> N {
    if x.tiny() {
        return x.and_cube(Parts::shifted(false, 0, ODD[1], false));
    }
    let (sine, cosine) = circle(x, quarter);
    sine.between(cosine)
}

/// The first step of the 387: the same with some 90 digits right in place of more than 100, and nothing where those are not enough to know the 64 of the result.
mod quick {
    use super::*;

    /// How much may be wrong, in units of the last one of 128 digits. It is less than 2^40.
    const DOUBT: u64 = 1 << 42;

    /// If what is after the 64 digits is so near of nothing, of a half or of one more that another answer could be the right one, it is not known.
    fn sure(p: N) -> Option<N> {
        let after = p.digits as u64;
        let far = |from: u64| after.wrapping_sub(from).wrapping_add(DOUBT) > 2 * DOUBT;
        (far(0) && far(1 << 63)).then_some(p)
    }

    /// [`high`], up to three less.
    const fn near(a: u128, b: u128) -> u128 {
        let (a1, a0, b1, b0) = (a >> 64, a as u64 as u128, b >> 64, b as u64 as u128);
        a1 * b1 + ((a1 * b0) >> 64) + ((a0 * b1) >> 64)
    }

    /// The last terms of a series, with 64 digits: 2^`down` is their unit.
    const fn last<const N: usize>(of: &[u128; 17], from: usize, down: u32) -> [u64; N] {
        let mut out = [0; N];
        let mut at = 0;
        while at < N {
            out[at] = (of[from + at] >> down) as u64;
            at += 1;
        }
        out
    }

    /// [`series`] with those last ones by themselves.
    #[inline(always)]
    fn sum<const N: usize>(z: u128, by: &[u128], last: &[u64; N], down: u32, less: bool) -> u128 {
        let top = z >> 64;
        let end = last.iter().rev().fold(0u64, |sum, c| {
            let next = ((top * u128::from(sum)) >> 64) as u64;
            if less { c - next } else { c + next }
        });
        by.iter().rev().fold(u128::from(end) << down, |sum, c| if less { c - near(z, sum) } else { c + near(z, sum) })
    }

    const SINE_LAST: [u64; 8] = last(&SINE, 6, 36);
    const COSINE_LAST: [u64; 8] = last(&COSINE, 6, 36);
    const POWER_LAST: [u64; 7] = last(&POWER, 4, 58);

    /// [`round_the_circle`] with [`SHORT`] for a number of 64 digits, that is less than 2^63.
    pub fn round_short(x: N) -> (u32, N) {
        if x.exponent < -1 {
            return (0, x);
        }
        // In units of 2^-65 both are whole.
        const QUARTER: u128 = SHORT.0 >> 62;
        let all = x.digits >> 64 << (x.exponent + 2);
        let (mut turns, mut rest) = if all < QUARTER { (0, all) } else if all < 2 * QUARTER { (1, all - QUARTER) } else { ((all / QUARTER) as u32, all % QUARTER) };
        let mut negative = x.negative;
        if rest > QUARTER - rest {
            (rest, turns, negative) = (QUARTER - rest, turns.wrapping_add(1), !negative);
        }
        let turns = if x.negative { turns.wrapping_neg() } else { turns };
        (turns & 3, if rest == 0 { zero(negative) } else { Parts::shifted(negative, 62, rest, false) })
    }

    /// The sine, or the cosine, of what [`round_short`] left.
    pub fn circle((turns, r): (u32, N), cosine: bool) -> Option<N> {
        if r.tiny() {
            return None;
        }
        let part = r.part();
        let z = near(part, part);
        let turns = turns + u32::from(cosine);
        let p = if turns & 1 == 0 {
            Parts::shifted(r.negative ^ (turns & 2 != 0), r.exponent + 1, near(r.digits, sum(z, &SINE[..6], &SINE_LAST, 36, true)), false)
        } else {
            Parts::shifted(turns & 2 != 0, 0, sum(z, &COSINE[..6], &COSINE_LAST, 36, true), false)
        };
        sure(p)
    }

    /// The root of `a`, that is from one to two. One is 2^127.
    const fn root(a: u128) -> u128 {
        // The square that is looked for is a 2^127.
        let (high, low) = (a >> 1, a << 127);
        let (mut out, mut bit) = (0u128, 1u128 << 127);
        while bit != 0 {
            let n = out | bit;
            let (n1, n0) = (n >> 64, n as u64 as u128);
            let middle = n1 * n0;
            let (square_low, carried) = (n0 * n0).overflowing_add(middle << 65);
            let square_high = n1 * n1 + (middle >> 63) + carried as u128;
            if square_high < high || square_high == high && square_low <= low {
                out = n;
            }
            bit >>= 1;
        }
        out
    }

    /// 2^(n / 64), up to some units of the last digit less. One is 2^127.
    const STEPS: [u128; 64] = {
        let mut out = [1 << 127; 64];
        let (mut bit, mut by) = (32, root((1 << 127) + ((1 << 127) - 1)));
        while bit != 0 {
            let mut at = 0;
            while at < 64 {
                if at & bit != 0 {
                    out[at] = near(out[at], by) << 1;
                }
                at += 1;
            }
            by = root(by);
            bit >>= 1;
        }
        out
    };

    /// 2^x - 1, for a number of 64 digits from 2^-40 to less than one.
    pub fn power_less_one(x: N) -> Option<N> {
        if x.exponent >= 0 || x.exponent < -40 {
            return None;
        }
        // In units of 2^-126. A step is 2^120.
        let all = (x.digits >> (1 - x.exponent)) as i128;
        let all = if x.negative { -all } else { all };
        let step = (all + (1 << 119)) >> 120;
        let rest = all - (step << 120);
        let less = rest < 0;
        // What is left by ln 2, in units of 2^-134: no more than 2^-7.
        let r = near(rest.unsigned_abs() << 8, LN_2.digits);
        // e^r - 1, in units of 2^-133.
        let e = near(r, sum(r >> 6, &POWER[..4], &POWER_LAST, 58, less));
        if step == 0 {
            return if e == 0 { None } else { sure(Parts::shifted(less, -6, e, false)) };
        }
        let by = STEPS[(step & 63) as usize];
        let more = near(by, e) >> 5;
        let power = if less { by - more } else { by + more };
        sure(match step >> 6 {
            -1 => Parts::shifted(true, 0, (1 << 127) - (power >> 1), false),
            0 => Parts::shifted(false, 0, power - (1 << 127), false),
            _ => Parts::shifted(false, 1, power - (1 << 126), false),
        })
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What it says is what the long way says, to every side, and it is seldom that it says nothing.
        #[test]
        fn the_first_step_is_the_long_way() {
            let mut seed = 7u64;
            let mut next = || {
                seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
                let a = (seed ^ seed >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
                let a = (a ^ a >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
                a ^ a >> 31
            };
            // Those by chance, and those of few digits, whose cosine may have few too.
            let (mut silent, mut far) = ([0, 0], 0);
            let mut look = |quick: Option<N>, long: N, x: N, n: u32| {
                let Some(q) = quick else {
                    silent[usize::from(n % 8 < 3)] += 1;
                    return;
                };
                assert_eq!((q.negative, q.exponent, q.digits >> 64, q.digits >> 63 & 1), (long.negative, long.exponent, long.digits >> 64, long.digits >> 63 & 1), "{x:?}");
                far = far.max(q.digits.abs_diff(long.digits));
            };
            for n in 0..2_000_000u32 {
                let (a, b) = (next(), next());
                // By chance, and near the ends of a step and of a quarter.
                let digits = match n % 8 {
                    0 => (a >> 58 | 64) << 57 | b >> 40,
                    1 => ((a >> 58 | 64) << 57).wrapping_sub(b >> 40) | 1 << 63,
                    2 => (SHORT.0 >> 64) as u64 ^ b >> (20 + a % 40),
                    _ => a | 1 << 63,
                };
                let of = |least: i32, last: i32| N { negative: b & 1 != 0, ..super::n(least + (b >> 33) as i32 % (last - least + 1), u128::from(digits) << 64) };
                let x = if n % 3 == 0 { of(-39, 62) } else { of(-4, 3) };
                let (long, short) = (round_the_circle(x, SHORT), round_short(x));
                let all = |(turns, p): (u32, N)| (turns, p.kind, p.negative, p.exponent, p.digits);
                assert_eq!(all(long), all(short), "{x:?}");
                let all = super::super::circle(x, SHORT);
                // Almost nothing goes always by the long way, that has only two steps there.
                // Nor does it know when the cosine is one, or the sine the angle, up to the last digit.
                if !short.1.tiny() && short.1.exponent > -30 {
                    look(circle(short, false), all.0, x, n);
                    look(circle(short, true), all.1, x, n);
                }
                let x = if n % 3 == 0 { of(-40, -1) } else { of(-3, -1) };
                look(power_less_one(x), super::super::power_less_one(power_of_two(x)), x, n);
            }
            assert!(silent[0] < 200 && silent[1] < 20_000 && far < 1 << 40, "{silent:?} times nothing, and {far:#x} away");
        }
    }
}

/// A number as `Parts<u128>`, and whether it was under the normal ones.
fn taken(a: F80, env: &mut Env) -> (N, bool) {
    let (p, s) = open(a, env);
    (p.to(), s)
}

fn small(any: bool, env: &mut Env) {
    if any {
        env.raise(flag::SMALL_IN);
    }
}

fn zero(negative: bool) -> N {
    Parts::of(Kind::Zero, negative)
}

fn endless(negative: bool) -> N {
    Parts::of(Kind::Infinity, negative)
}

/// The 387. A result has always its 64 digits, whatever the precision that was asked for.
pub mod x87 {
    use super::*;

    fn all(p: N, env: &mut Env) -> F80 {
        close_with(p.to(), 64, env)
    }

    /// A function of a number that is not zero. `None`: the angle is too big, and nothing happened (C2 is set).
    fn of_angle<T>(a: F80, env: &mut Env, nothing: impl FnOnce(bool, &mut Env) -> T, no: impl FnOnce(N, &mut Env) -> T, yes: impl FnOnce(N, &mut Env) -> T) -> Option<T> {
        let (x, s) = taken(a, env);
        if x.is_nan() {
            let p = choose([x], env);
            return Some(no(p, env));
        }
        match x.kind {
            Kind::Zero => Some(nothing(x.negative, env)),
            Kind::Number if x.exponent >= 63 => None,
            Kind::Number => {
                small(s, env);
                Some(yes(x, env))
            }
            _ => {
                let p = invalid(0, env);
                Some(no(p, env))
            }
        }
    }

    /// The sine, or the cosine.
    fn one_of_both(x: N, cosine: bool) -> N {
        quick::circle(quick::round_short(x), cosine).unwrap_or_else(|| {
            let both = circle(x, SHORT);
            if cosine { both.1 } else { both.0 }
        })
    }

    /// FSIN.
    pub fn sine(a: F80, env: &mut Env) -> Option<F80> {
        of_angle(a, env, |sign, env| all(zero(sign), env), all, |x, env| all(one_of_both(x, false).more(), env))
    }

    /// FCOS.
    pub fn cosine(a: F80, env: &mut Env) -> Option<F80> {
        of_angle(a, env, |_, env| all(ONE, env), all, |x, env| all(one_of_both(x, true).more(), env))
    }

    /// FSINCOS: the sine and the cosine.
    pub fn both(a: F80, env: &mut Env) -> Option<(F80, F80)> {
        of_angle(
            a,
            env,
            |sign, env| (all(zero(sign), env), all(ONE, env)),
            |nan, env| (all(nan, env), all(nan, env)),
            |x, env| {
                let short = quick::round_short(x);
                let (sine, cosine) = quick::circle(short, false).zip(quick::circle(short, true)).unwrap_or_else(|| circle(x, SHORT));
                (all(sine.more(), env), all(cosine.more(), env))
            },
        )
    }

    /// FPTAN, without the 1 that it leaves after it. (With a NaN it leaves that NaN twice.)
    pub fn tangent(a: F80, env: &mut Env) -> Option<F80> {
        of_angle(a, env, |sign, env| all(zero(sign), env), all, |x, env| all(super::tangent(x, SHORT).more(), env))
    }

    /// FPATAN: the angle of the point (x, y), where x is ST(0) and y is ST(1).
    pub fn angle(y: F80, x: F80, env: &mut Env) -> F80 {
        let ((y, s), (x, t)) = (taken(y, env), taken(x, env));
        if x.is_nan() || y.is_nan() {
            let p = choose([y, x], env);
            return all(p, env);
        }
        small(s || t, env);
        let out = match (y.kind, x.kind) {
            (Kind::Infinity, Kind::Infinity) => {
                let eighth = PI.times_two(-2);
                if x.negative { PI.less(eighth) } else { eighth }
            }
            (Kind::Infinity, _) => HALF_PI,
            (Kind::Zero, _) | (_, Kind::Infinity) => {
                if !x.negative {
                    return all(zero(y.negative), env);
                }
                PI
            }
            (_, Kind::Zero) => HALF_PI,
            _ => direction(y, x),
        };
        all(out.with_sign(y.negative).more(), env)
    }

    /// F2XM1: 2^x - 1. It is defined from -1 to 1; further away this is still what it says.
    pub fn power_less_one(a: F80, env: &mut Env) -> F80 {
        let (x, s) = taken(a, env);
        let out = match x.kind {
            _ if x.is_nan() => choose([x], env),
            Kind::Zero => x,
            Kind::Infinity => if x.negative { ONE.opposite() } else { x },
            _ => {
                small(s, env);
                if let Some(out) = quick::power_less_one(x) {
                    return all(out.more(), env);
                }
                let x = held(x);
                let out = super::power_less_one(power_of_two(x));
                if x.whole().is_some() { out } else { out.more() }
            }
        };
        all(out, env)
    }

    /// y times a logarithm. `sign`: that of the logarithm, or `None` if it is zero.
    fn times_logarithm(y: N, sign: Option<bool>, logarithm: impl FnOnce() -> N, exact: bool, env: &mut Env) -> F80 {
        let out = match (y.kind, sign) {
            (Kind::Infinity, None) => invalid(flag::INFINITY_BY_ZERO, env),
            (Kind::Infinity, Some(sign)) => endless(sign ^ y.negative),
            (_, None) => zero(y.negative),
            (Kind::Zero, Some(sign)) => zero(sign ^ y.negative),
            _ => {
                let out = y.by(logarithm());
                if exact { out } else { out.more() }
            }
        };
        all(out, env)
    }

    /// FYL2X: y log2(x), where x is ST(0) and y is ST(1).
    pub fn times_log2(y: F80, x: F80, env: &mut Env) -> F80 {
        let ((y, s), (x, t)) = (taken(y, env), taken(x, env));
        if x.is_nan() || y.is_nan() {
            let p = choose([y, x], env);
            return all(p, env);
        }
        let out = match x.kind {
            Kind::Zero if y.kind == Kind::Zero => invalid(0, env),
            Kind::Zero => {
                if y.kind == Kind::Number {
                    env.raise(flag::DIVIDED_BY_ZERO);
                }
                endless(!y.negative)
            }
            _ if x.negative => invalid(0, env),
            Kind::Infinity if y.kind == Kind::Zero => invalid(flag::INFINITY_BY_ZERO, env),
            Kind::Infinity => {
                small(s, env);
                endless(y.negative)
            }
            _ => {
                small(s || t, env);
                let exact = x.digits == u128::TOP;
                let sign = if exact && x.exponent == 0 { None } else { Some(x.exponent < 0) };
                return times_logarithm(y, sign, || of_two(x), exact, env);
            }
        };
        all(out, env)
    }

    /// FYL2XP1: y log2(1 + x). It is defined while 1 + x is between the root of one half and that of two; further away this is still what it says.
    pub fn times_log2_of_more(y: F80, x: F80, env: &mut Env) -> F80 {
        let ((y, s), (x, t)) = (taken(y, env), taken(x, env));
        if x.is_nan() || y.is_nan() {
            let p = choose([y, x], env);
            return all(p, env);
        }
        if x.negative && x.kind != Kind::Zero && (x.kind == Kind::Infinity || x.exponent >= 0) {
            let p = invalid(0, env);
            return all(p, env);
        }
        if x.kind == Kind::Infinity {
            small(s, env);
            let p = if y.kind == Kind::Zero { invalid(flag::INFINITY_BY_ZERO, env) } else { endless(y.negative) };
            return all(p, env);
        }
        small(s || t, env);
        if x.kind == Kind::Zero && y.kind != Kind::Infinity {
            return all(zero(x.negative ^ y.negative), env);
        }
        let more = ONE.plus(x);
        let exact = x.exponent > -64 && more.digits == u128::TOP;
        times_logarithm(y, (x.kind != Kind::Zero).then_some(x.negative), || if exact { of_two(more) } else { natural_of_more(x).by(ONE_LN_2) }, exact, env)
    }

    /// FXTRACT: the exponent, and the digits as a number from 1 to 2.
    pub fn apart(a: F80, env: &mut Env) -> (F80, F80) {
        let (x, s) = taken(a, env);
        let (exponent, digits) = match x.kind {
            _ if x.is_nan() => {
                let p = choose([x], env);
                (p, p)
            }
            Kind::Zero => {
                env.raise(flag::DIVIDED_BY_ZERO);
                (endless(true), x)
            }
            Kind::Infinity => (endless(false), x),
            _ => {
                small(s, env);
                (N::count(x.exponent), Parts { exponent: 0, ..x })
            }
        };
        (all(exponent, env), all(digits, env))
    }

    /// FSCALE: a 2^b, with b cut to a whole number.
    pub fn scale(a: F80, by: F80, env: &mut Env) -> F80 {
        let ((x, s), (by, t)) = (taken(a, env), taken(by, env));
        let out = match (x.kind, by.kind) {
            _ if x.is_nan() || by.is_nan() => choose([x, by], env),
            (Kind::Zero, Kind::Infinity) if !by.negative => invalid(flag::INFINITY_BY_ZERO, env),
            (Kind::Infinity, Kind::Infinity) if by.negative => invalid(flag::INFINITY_BY_ZERO, env),
            (_, Kind::Infinity) => {
                small(s, env);
                if by.negative { zero(x.negative) } else { endless(x.negative) }
            }
            _ => {
                small(s || t, env);
                super::scaled(x, by)
            }
        };
        all(out, env)
    }

    /// The numbers that FLDL2T and the others after it load.
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Known {
        Log2Of10,
        Log2OfE,
        Pi,
        Log10Of2,
        LnOf2,
    }

    /// One of them, rounded to that side. It raises nothing.
    pub fn known(which: Known, round: Round) -> F80 {
        let p = match which {
            Known::Log2Of10 => LOG2_10,
            Known::Log2OfE => ONE_LN_2,
            Known::Pi => PI,
            Known::Log10Of2 => LOG10_2,
            Known::LnOf2 => LN_2,
        };
        all(p, &mut Env { round, ..Env::new(Rules::X87) })
    }
}

/// x 2^by, with `by` cut.
fn scaled(x: N, by: N) -> N {
    if by.kind == Kind::Zero || by.exponent < 0 || x.kind != Kind::Number {
        return x;
    }
    let size = if by.exponent > 16 { 0x1_FFFF } else { (by.digits >> (127 - by.exponent)) as i32 };
    x.times_two(if by.negative { -size } else { size })
}

/// The 68881, the 68882 and what the 68040 does by program. What comes out has as many digits as `Rules::digits_80` says.
pub mod m68k {
    use super::*;

    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum Curve {
        /// FACOS, FASIN, FATAN, FATANH.
        ArcCosine,
        ArcSine,
        ArcTangent,
        HyperbolicArcTangent,
        /// FCOS, FSIN, FTAN.
        Cosine,
        Sine,
        Tangent,
        /// FCOSH, FSINH, FTANH.
        HyperbolicCosine,
        HyperbolicSine,
        HyperbolicTangent,
        /// FETOX, FETOXM1, FTENTOX, FTWOTOX.
        PowerOfE,
        PowerOfELessOne,
        PowerOf10,
        PowerOf2,
        /// FLOGN, FLOGNP1, FLOG10, FLOG2.
        LogarithmOfE,
        LogarithmOfEOfMore,
        LogarithmOf10,
        LogarithmOf2,
        /// FGETEXP, FGETMAN.
        Exponent,
        Digits,
    }
    use Curve::*;

    fn by_zero(negative: bool, env: &mut Env) -> N {
        env.raise(flag::DIVIDED_BY_ZERO);
        endless(negative)
    }

    pub fn of(what: Curve, a: F80, env: &mut Env) -> F80 {
        let (x, s) = taken(a, env);
        if x.is_nan() {
            let p = choose([x], env);
            return close(p.to(), env);
        }
        small(s, env);
        let out = match x.kind {
            Kind::Zero => match what {
                ArcCosine => HALF_PI.more(),
                Cosine | HyperbolicCosine | PowerOfE | PowerOf10 | PowerOf2 => ONE,
                LogarithmOfE | LogarithmOf10 | LogarithmOf2 => by_zero(true, env),
                _ => x,
            },
            Kind::Number => number(what, x, env),
            _ => match what {
                ArcTangent => HALF_PI.with_sign(x.negative).more(),
                HyperbolicSine => x,
                HyperbolicCosine => x.size(),
                HyperbolicTangent => ONE.with_sign(x.negative),
                PowerOfE | PowerOf10 | PowerOf2 => if x.negative { zero(false) } else { x },
                PowerOfELessOne => if x.negative { ONE.opposite() } else { x },
                LogarithmOfE | LogarithmOfEOfMore | LogarithmOf10 | LogarithmOf2 if !x.negative => x,
                _ => invalid(0, env),
            },
        };
        close(out.to(), env)
    }

    fn number(what: Curve, x: N, env: &mut Env) -> N {
        let third = Parts::shifted(false, 0, ODD[1], false);
        let one = x.exponent == 0 && x.digits == u128::TOP;
        let out = match what {
            ArcCosine | ArcSine | HyperbolicArcTangent if x.exponent >= 0 && !one => return invalid(0, env),
            ArcCosine if one => {
                if !x.negative {
                    return zero(false);
                }
                PI
            }
            ArcSine if one => HALF_PI.with_sign(x.negative),
            HyperbolicArcTangent if one => return by_zero(x.negative, env),
            // Twice the angle whose tangent is the root of (1 - x) / (1 + x).
            ArcCosine => direction(ONE.less(x).root(), ONE.plus(x).root()).times_two(1),
            ArcSine if x.tiny() => x.and_cube(third.times_two(-1)),
            ArcSine => direction(x, ONE.less(x).by(ONE.plus(x)).root()),
            ArcTangent => direction(x, ONE),
            HyperbolicArcTangent if x.exponent < -3 => if x.tiny() { x.and_cube(third) } else { hyperbolic_angle(x) },
            HyperbolicArcTangent => natural(ONE.plus(x).between(ONE.less(x))).times_two(-1),
            Cosine => circle(x, LONG).1,
            Sine => circle(x, LONG).0,
            Tangent => tangent(x, LONG),
            HyperbolicCosine => {
                let e = power_less_one(power(held(x).size()));
                ONE.plus(e.by(e).between(ONE.plus(e)).times_two(-1))
            }
            HyperbolicSine if x.tiny() => x.and_cube(third.times_two(-1)),
            HyperbolicSine => {
                let e = power_less_one(power(held(x).size()));
                e.plus(e.between(ONE.plus(e))).times_two(-1).with_sign(x.negative)
            }
            HyperbolicTangent if x.tiny() => x.and_cube(third.opposite()),
            HyperbolicTangent => {
                let e = power_less_one(power(held(x).size().times_two(1)));
                e.between(e.plus(TWO)).with_sign(x.negative)
            }
            PowerOfE => whole_power(power(held(x))),
            PowerOfELessOne => power_less_one(power(held(x))),
            PowerOf2 if x.whole().is_some() => return whole_power(power_of_two(held(x))),
            PowerOf2 => whole_power(power_of_two(held(x))),
            PowerOf10 => {
                if let Some(n @ 0..=27) = x.whole() {
                    return Parts::shifted(false, 127, 10u128.pow(n as u32), false);
                }
                let x = held(x);
                let k = x.by(LOG2_10).near();
                whole_power((k, small_power(x.by(LN_10).less(N::count(k).by(LN_2)))))
            }
            LogarithmOfEOfMore if x.negative && x.exponent >= 0 => return if one { by_zero(true, env) } else { invalid(0, env) },
            LogarithmOfEOfMore => natural_of_more(x),
            LogarithmOfE | LogarithmOf10 | LogarithmOf2 if x.negative => return invalid(0, env),
            LogarithmOfE | LogarithmOf10 | LogarithmOf2 if one => return zero(false),
            LogarithmOfE => natural(x),
            LogarithmOf2 if x.digits == u128::TOP => return N::count(x.exponent),
            LogarithmOf2 => of_two(x),
            LogarithmOf10 => {
                let out = natural(x).by(ONE_LN_10);
                let n = out.near();
                if (1..=27).contains(&n) {
                    let power = Parts::shifted(false, 127, 10u128.pow(n as u32), false);
                    if (power.exponent, power.digits) == (x.exponent, x.digits) {
                        return N::count(n);
                    }
                }
                out
            }
            Exponent => return N::count(x.exponent),
            Digits => return Parts { exponent: 0, ..x },
        };
        out.more()
    }

    /// FSINCOS: the sine and the cosine.
    pub fn both(a: F80, env: &mut Env) -> (F80, F80) {
        (of(Sine, a, env), of(Cosine, a, env))
    }

    /// FSCALE: a 2^by, with `by` cut to a whole number.
    pub fn scale(a: F80, by: F80, env: &mut Env) -> F80 {
        let ((x, s), (by, t)) = (taken(a, env), taken(by, env));
        let out = match by.kind {
            _ if x.is_nan() || by.is_nan() => choose([x, by], env),
            Kind::Infinity => invalid(0, env),
            _ => {
                small(s || t, env);
                super::scaled(x, by)
            }
        };
        close(out.to(), env)
    }

    /// FSGLMUL and FSGLDIV: the result has 24 digits, and as much room for its size as any other. Only 24 of each one are looked at: to
    /// divide, Motorola promises nothing of the rest.
    pub fn single(a: F80, b: F80, divide: bool, env: &mut Env) -> F80 {
        let ((mut x, s), (mut y, t)) = (taken(a, env), taken(b, env));
        let negative = x.negative ^ y.negative;
        let out = match (x.kind, y.kind) {
            _ if x.is_nan() || y.is_nan() => choose([x, y], env),
            (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero) if !divide => invalid(flag::INFINITY_BY_ZERO, env),
            (Kind::Zero, Kind::Zero) if divide => invalid(flag::ZERO_BETWEEN_ZERO, env),
            (Kind::Infinity, Kind::Infinity) if divide => invalid(flag::INFINITY_BETWEEN_INFINITY, env),
            (Kind::Number, Kind::Zero) if divide => by_zero(negative, env),
            (Kind::Infinity, _) => endless(negative),
            (_, Kind::Infinity) => if divide { zero(negative) } else { endless(negative) },
            (Kind::Zero, _) | (_, Kind::Zero) => zero(negative),
            _ => {
                small(s || t, env);
                (x.digits, y.digits) = (x.digits >> 104 << 104, y.digits >> 104 << 104);
                if divide { x.between(y) } else { x.by(y) }
            }
        };
        close_with(out.to(), 24, env)
    }

    /// FMOVECR: the numbers that it keeps. Those that have no name there are zero.
    pub fn known(at: u8, env: &mut Env) -> F80 {
        let p = match at {
            0x00 => PI,
            // The nearest one that these two have is the one before the nearest one that there is.
            0x0B => N { digits: LOG10_2.digits >> 64 << 64 | 1 << 62, ..LOG10_2 },
            0x0C => N { digits: E.digits >> 64 << 64 | 1 << 62, ..E },
            0x0D => ONE_LN_2,
            0x0E => ONE_LN_10,
            0x30 => LN_2,
            0x31 => LN_10,
            0x32 => ONE,
            0x33..=0x37 => Parts::shifted(false, 127, 10u128.pow(1 << (at - 0x33)), false),
            0x38 => n(106, 0x9dc5ada8_2b70b59d_f0200000_00000000),
            0x39 => n(212, 0xc2781f49_ffcfa6d5_3cbf6b71_c76b25fb),
            0x3A => n(425, 0x93ba47c9_80e98cdf_c66f336c_36b10137),
            0x3B => n(850, 0xaa7eebfb_9df9de8d_ddbb901b_98feeab7),
            0x3C => n(1700, 0xe319a0ae_a60e91c6_cc655c54_bc5058f8),
            0x3D => n(3401, 0xc9767586_81750c17_650d3d28_f18b50ce),
            0x3E => n(6803, 0x9e8b3b5d_c53d5de4_a74d28ce_329ace52),
            0x3F => n(13606, 0xc4605202_8a20979a_c94c153f_804a4a92),
            _ => zero(false),
        };
        close(p.to(), env)
    }
}
