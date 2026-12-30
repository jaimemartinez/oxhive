// Public: Muller, Elementary Functions, 3 and 4
//! The functions of the 387 and the 68881: each result has to be the right one of the two numbers that it is between, whatever the rounding. Which one is
//! right is seen with 420 bits after the point and with nothing but the series of e^x, of the sine and of the cosine: a logarithm or an angle is looked at from
//! the other side, by what comes out of it.

mod model;

use model::cases::Chance;
use model::{Big, Value, divided, read};
use oxhive_engine_float::curve::m68k::Curve::{self, *};
use oxhive_engine_float::curve::{m68k, x87};
use oxhive_engine_float::*;
use std::cmp::Ordering;
use std::sync::OnceLock;

const POINT: i64 = 420;

/// A number with a sign, in units of 2^-420.
#[derive(Clone, Copy, Debug)]
struct Fixed(bool, Big);

impl Fixed {
    fn of(n: u128) -> Fixed {
        Fixed(false, Big::of(n).left(POINT))
    }
    fn read(v: F80) -> Fixed {
        let Value::Number { negative, size, exponent, .. } = read(v) else { panic!("{v:?}") };
        let by = exponent + POINT;
        assert!(by >= 0 || size.bits() == 0, "too small for this model");
        Fixed(negative, if by >= 0 { size.left(by) } else { size })
    }
    fn plus(self, b: Fixed) -> Fixed {
        if self.0 == b.0 {
            return Fixed(self.0, self.1.more(&b.1));
        }
        if self.1.compare(&b.1) == Ordering::Less { Fixed(b.0, b.1.less(&self.1)) } else { Fixed(self.0, self.1.less(&b.1)) }
    }
    fn opposite(self) -> Fixed {
        Fixed(!self.0, self.1)
    }
    fn less(self, b: Fixed) -> Fixed {
        self.plus(b.opposite())
    }
    fn by(self, b: Fixed) -> Fixed {
        Fixed(self.0 != b.0, self.1.times(&b.1).right(POINT))
    }
    fn over(self, b: Fixed) -> Fixed {
        Fixed(self.0 != b.0, if self.1.bits() == 0 { self.1 } else { divided(&self.1.left(POINT), &b.1) })
    }
    fn part(self, n: u128) -> Fixed {
        Fixed(self.0, if self.1.bits() < 12 { Big::of(0) } else { divided(&self.1, &Big::of(n)) })
    }
    fn sign(self) -> Ordering {
        match (self.1.bits(), self.0) {
            (0, _) => Ordering::Equal,
            (_, true) => Ordering::Less,
            _ => Ordering::Greater,
        }
    }
    fn compare(self, b: Fixed) -> Ordering {
        self.less(b).sign()
    }
}

/// 1/n + 1/3n^3 + ..., or with every other sign changed.
fn inverse(n: u128, less: bool) -> Fixed {
    let (mut term, mut out) = (Fixed::of(1).part(n), Fixed::of(0));
    for k in 0.. {
        if term.1.bits() == 0 {
            break;
        }
        let one = term.part(2 * k + 1);
        out = if less && k % 2 == 1 { out.less(one) } else { out.plus(one) };
        term = term.part(n * n);
    }
    out
}

struct Numbers {
    pi: Fixed,
    /// The one of the 387.
    short_pi: Fixed,
    ln_2: Fixed,
    ln_10: Fixed,
}

fn numbers() -> &'static Numbers {
    static ALL: OnceLock<Numbers> = OnceLock::new();
    ALL.get_or_init(|| {
        let times = |n: u128, v: Fixed| Fixed(v.0, v.1.times(&Big::of(n)));
        let ln_2 = times(2, inverse(3, false));
        Numbers {
            pi: times(16, inverse(5, true)).less(times(4, inverse(239, true))),
            short_pi: Fixed(false, Big::of(0xC_90FD_AA22_168C_234C).left(POINT - 66)),
            ln_2,
            ln_10: times(3, ln_2).plus(times(2, inverse(9, false))),
        }
    })
}

fn power(x: Fixed) -> Fixed {
    let (mut term, mut out) = (Fixed::of(1), Fixed::of(0));
    // Divided by 256, and eight squares.
    let x = Fixed(x.0, x.1.right(8));
    for n in 1.. {
        out = out.plus(term);
        term = term.by(x).part(n);
        if term.1.bits() == 0 {
            break;
        }
    }
    (0..8).fold(out, |out, _| out.by(out))
}

fn sine_and_cosine(x: Fixed, pi: Fixed) -> (Fixed, Fixed) {
    // Quarters of a turn are taken away with that pi up to the nearest one, and the rest goes by the series.
    let (quarter, negative) = (Fixed(false, pi.1.right(1)), x.0);
    let (mut x, mut turns) = (Fixed(false, x.1), 0);
    for by in (0..70).rev() {
        let some = Fixed(false, quarter.1.left(by));
        if x.compare(some) != Ordering::Less {
            (x, turns) = (x.less(some), turns + if by < 2 { 1 << by } else { 0 });
        }
    }
    if x.plus(x).compare(quarter) == Ordering::Greater {
        (x, turns) = (x.less(quarter), turns + 1);
    }
    let mut out = (Fixed::of(0), Fixed::of(0));
    let mut term = Fixed::of(1);
    for n in 1.. {
        let into = if n % 2 == 1 { &mut out.1 } else { &mut out.0 };
        *into = if (n - 1) / 2 % 2 == 0 { into.plus(term) } else { into.less(term) };
        term = term.by(x).part(n);
        if term.1.bits() == 0 {
            break;
        }
    }
    let (sine, cosine) = match turns % 4 {
        0 => out,
        1 => (out.1, out.0.opposite()),
        2 => (out.0.opposite(), out.1.opposite()),
        _ => (out.1.opposite(), out.0),
    };
    (if negative { sine.opposite() } else { sine }, cosine)
}

fn both(x: Fixed) -> (Fixed, Fixed) {
    sine_and_cosine(x, numbers().pi)
}

const ROUNDS: [Round; 4] = [Round::Even, Round::Down, Round::Up, Round::Zero];

fn next(v: F80) -> F80 {
    // Of a number over zero.
    let (digits, over) = v.digits.overflowing_add(1);
    F80 { head: v.head + u16::from(over), digits: digits | 1 << 63 }
}

/// `place`: where the exact result is from a number that is given to it.
fn right(name: &str, ours: impl Fn(&mut Env) -> F80, rules: Rules, place: impl Fn(Fixed) -> Ordering) {
    let [even, down, up, zero] = ROUNDS.map(|round| {
        let mut env = Env { round, ..Env::new(rules) };
        let out = ours(&mut env);
        assert_eq!(env.flags & flag::ALL, flag::INEXACT, "{name}: {out:x?}");
        out
    });
    let negative = down.is_negative();
    assert!(negative == up.is_negative(), "{name}");
    let (near, far) = if negative { (up, down) } else { (down, up) };
    assert!(far == next(near) && zero == near, "{name}: {near:x?} and {far:x?} with {zero:x?}");
    let (a, b) = (Fixed::read(near), Fixed::read(far));
    let further = if negative { Ordering::Less } else { Ordering::Greater };
    assert!(place(a) == further && place(b) == further.reverse(), "{name}: it is not between {near:x?} and {far:x?}");
    let middle = a.plus(b);
    let middle = Fixed(middle.0, middle.1.right(1));
    assert!(even == if place(middle) == further { far } else { near }, "{name}: {even:x?} is not the nearest one of {near:x?} and {far:x?}");
}

/// A number whose exponent is one of these.
fn between(chance: &mut Chance, least: i32, last: i32, signs: bool) -> F80 {
    let e = least + (chance.next() % (last - least + 1) as u64) as i32;
    let digits = match chance.next() % 8 {
        0 => 0,
        1 => u64::MAX,
        2 => 1 << (chance.next() % 63),
        3 => u64::MAX << (chance.next() % 63),
        _ => chance.next(),
    };
    F80 { head: (e + 16383) as u16 | if signs { (chance.next() as u16 & 1) << 15 } else { 0 }, digits: digits | 1 << 63 }
}

const ONE: F80 = F80 { head: 16383, digits: 1 << 63 };

/// In several threads at once.
fn times(n: u64, what: impl Fn(&mut Chance) + Sync) {
    std::thread::scope(|s| {
        for seed in 0..4 {
            let what = &what;
            s.spawn(move || {
                let mut chance = Chance(seed);
                for _ in 0..n / 4 {
                    what(&mut chance);
                }
            });
        }
    });
}

#[test]
fn angles_of_the_387() {
    times(1200, |chance| {
        let a = between(chance, -90, 62, true);
        let pi = numbers().short_pi;
        let (sine, cosine) = sine_and_cosine(Fixed::read(a), pi);
        right(&format!("fsin {a:x?}"), |e| x87::sine(a, e).unwrap(), Rules::X87, |v| sine.compare(v));
        right(&format!("fcos {a:x?}"), |e| x87::cosine(a, e).unwrap(), Rules::X87, |v| cosine.compare(v));
        right(&format!("fptan {a:x?}"), |e| x87::tangent(a, e).unwrap(), Rules::X87, |v| if cosine.0 { sine.compare(v.by(cosine)).reverse() } else { sine.compare(v.by(cosine)) });
        let mut env = Env::new(Rules::X87);
        let all = x87::both(a, &mut env).unwrap();
        assert!(all == (x87::sine(a, &mut env).unwrap(), x87::cosine(a, &mut env).unwrap()));
    });
}

#[test]
fn the_angle_of_a_point() {
    times(1200, |chance| {
        let e = between(chance, -60, 60, true).head as i32 & 0x7FFF;
        let y = between(chance, (e - 16383 - 60).max(-90), (e - 16383 + 60).min(90), true);
        let x = F80 { head: e as u16 | (chance.next() as u16 & 1) << 15, digits: chance.next() | 1 << 63 };
        let (p, q) = (Fixed::read(y), Fixed::read(x));
        right(&format!("fpatan {y:x?} {x:x?}"), |e| x87::angle(y, x, e), Rules::X87, |v| {
            let (sine, cosine) = both(v);
            p.by(cosine).compare(q.by(sine))
        });
    });
}

#[test]
fn logarithms_and_powers_of_the_387() {
    times(1200, |chance| {
        let ln_2 = numbers().ln_2;
        let a = between(chance, -90, -1, true);
        let out = power(Fixed::read(a).by(ln_2)).less(Fixed::of(1));
        right(&format!("f2xm1 {a:x?}"), |e| x87::power_less_one(a, e), Rules::X87, |v| out.compare(v));

        let y = between(chance, -30, 30, true);
        let x = match chance.next() % 3 {
            0 => between(chance, -40, 40, false),
            1 => F80 { digits: ONE.digits | chance.next() >> (1 + chance.next() % 62) | 1, ..ONE },
            _ => F80 { head: 16382, digits: u64::MAX << (1 + chance.next() % 60) },
        };
        let place = |more: u128, x: F80| {
            let x = Fixed::read(x).plus(Fixed::of(more));
            move |v: Fixed| {
                let there = x.compare(power(v.over(Fixed::read(y)).by(ln_2)));
                if y.is_negative() { there.reverse() } else { there }
            }
        };
        if x.digits << 1 != 0 {
            right(&format!("fyl2x {y:x?} {x:x?}"), |e| x87::times_log2(y, x, e), Rules::X87, place(0, x));
        }
        let x = between(chance, -70, -2, true);
        right(&format!("fyl2xp1 {y:x?} {x:x?}"), |e| x87::times_log2_of_more(y, x, e), Rules::X87, place(1, x));
    });
}

#[test]
fn those_of_the_68881() {
    let one = Fixed::of(1);
    let all: [(Curve, i32, i32, bool); 18] = [
        (ArcCosine, -70, -1, true),
        (ArcSine, -70, -1, true),
        (ArcTangent, -70, 60, true),
        (HyperbolicArcTangent, -70, -1, true),
        (Cosine, -60, 66, true),
        (Sine, -70, 66, true),
        (Tangent, -70, 66, true),
        (HyperbolicCosine, -60, 4, true),
        (HyperbolicSine, -70, 4, true),
        (HyperbolicTangent, -70, 3, true),
        (PowerOfE, -60, 4, true),
        (PowerOfELessOne, -70, 4, true),
        (PowerOf10, -60, 3, true),
        (PowerOf2, -60, 4, true),
        (LogarithmOfE, -40, 40, false),
        (LogarithmOfEOfMore, -70, 40, false),
        (LogarithmOf10, -40, 40, false),
        (LogarithmOf2, -40, 40, false),
    ];
    times(all.len() as u64 * 600, |chance| {
        let (what, least, last, signs) = all[chance.of(all.len())];
        let a = between(chance, least, last, signs);
        // Those that are exact are looked at by themselves.
        let whole = {
            let mut env = Env::new(Rules::M68K);
            round_to_whole(a, Round::Zero, true, &mut env) == a
        };
        if whole && matches!(what, PowerOf10 | PowerOf2) || a.digits << 1 == 0 && what == LogarithmOf2 || a == ONE && matches!(what, LogarithmOfE | LogarithmOf10) {
            return;
        }
        let x = Fixed::read(a);
        let numbers = numbers();
        let (sine, cosine) = if matches!(what, Sine | Cosine | Tangent) { both(x) } else { (one, one) };
        let e = if matches!(what, HyperbolicCosine | HyperbolicSine | HyperbolicTangent | PowerOfE | PowerOfELessOne) { power(x) } else { one };
        let other = if matches!(what, HyperbolicCosine | HyperbolicSine | HyperbolicTangent) { one.over(e) } else { one };
        let twice = |v: Fixed| v.plus(v);
        let place = |v: Fixed| match what {
            ArcCosine => both(v).1.compare(x),
            ArcSine => x.compare(both(v).0),
            ArcTangent => {
                let (s, c) = both(v);
                x.by(c).compare(s)
            }
            HyperbolicArcTangent => {
                // (1 + x) / (1 - x) and the square of e^v.
                let p = power(v);
                one.plus(x).compare(p.by(p).by(one.less(x)))
            }
            Cosine => cosine.compare(v),
            Sine => sine.compare(v),
            Tangent => if cosine.0 { sine.compare(v.by(cosine)).reverse() } else { sine.compare(v.by(cosine)) },
            HyperbolicCosine => e.plus(other).compare(twice(v)),
            HyperbolicSine => e.less(other).compare(twice(v)),
            HyperbolicTangent => e.less(other).compare(v.by(e.plus(other))),
            PowerOfE => e.compare(v),
            PowerOfELessOne => e.less(one).compare(v),
            PowerOf10 => power(x.by(numbers.ln_10)).compare(v),
            PowerOf2 => power(x.by(numbers.ln_2)).compare(v),
            LogarithmOfE => x.compare(power(v)),
            LogarithmOfEOfMore => one.plus(x).compare(power(v)),
            LogarithmOf10 => x.compare(power(v.by(numbers.ln_10))),
            LogarithmOf2 => x.compare(power(v.by(numbers.ln_2))),
            Exponent | Digits => unreachable!(),
        };
        right(&format!("{what:?} {a:x?}"), |env| m68k::of(what, a, env), Rules::M68K, place);
    });
}

/// Next to nothing each of these is the number itself, and a little more or a little less.
#[test]
fn of_almost_nothing() {
    type Of = fn(F80, &mut Env) -> F80;
    let all: [(&str, Of, bool); 13] = [
        ("fsin", |a, e| x87::sine(a, e).unwrap(), false),
        ("fptan", |a, e| x87::tangent(a, e).unwrap(), true),
        ("fpatan", |a, e| x87::angle(a, ONE, e), false),
        ("sine", |a, e| m68k::of(Sine, a, e), false),
        ("tangent", |a, e| m68k::of(Tangent, a, e), true),
        ("arc sine", |a, e| m68k::of(ArcSine, a, e), true),
        ("arc tangent", |a, e| m68k::of(ArcTangent, a, e), false),
        ("hyperbolic sine", |a, e| m68k::of(HyperbolicSine, a, e), true),
        ("hyperbolic tangent", |a, e| m68k::of(HyperbolicTangent, a, e), false),
        ("hyperbolic arc tangent", |a, e| m68k::of(HyperbolicArcTangent, a, e), true),
        ("e^x - 1", |a, e| m68k::of(PowerOfELessOne, a, e), true),
        ("ln(1 + x)", |a, e| m68k::of(LogarithmOfEOfMore, a, e), false),
        ("fpatan, twice", |a, e| x87::angle(F80 { head: a.head + 1, ..a }, F80 { head: 16384, ..ONE }, e), false),
    ];
    let mut chance = Chance(5);
    for (name, of, more) in all {
        for _ in 0..20_000 {
            let a = between(&mut chance, -16000, -66, true);
            // With a sign these two go to the other side.
            let more = more ^ (a.is_negative() && matches!(name, "e^x - 1" | "ln(1 + x)"));
            for round in ROUNDS {
                let mut env = Env { round, ..Env::new(Rules::X87) };
                let got = of(a, &mut env);
                let away = round == if a.is_negative() { Round::Down } else { Round::Up };
                let want = if round == Round::Even || away != more { a } else if more { next(a) } else { before(a) };
                assert!(got == want && env.flags & flag::ALL == flag::INEXACT, "{name} {a:x?} {round:?}: {got:x?} and not {want:x?}");
            }
        }
    }
}

fn before(v: F80) -> F80 {
    if v.digits == 1 << 63 { F80 { head: v.head - 1, digits: u64::MAX } } else { F80 { digits: v.digits - 1, ..v } }
}

#[test]
fn what_is_exact() {
    let of = |n: i128| of_signed::<F80>(n, 0, &mut Env::new(Rules::M68K));
    for round in ROUNDS {
        let mut env = Env { round, ..Env::new(Rules::M68K) };
        for n in 0..=27 {
            assert_eq!(m68k::of(PowerOf10, of(n), &mut env), of(10i128.pow(n as u32)));
            assert_eq!(m68k::of(LogarithmOf10, of(10i128.pow(n as u32)), &mut env), of(n));
        }
        for n in -16382..=16383 {
            let power = scale(ONE, n, &mut env);
            assert_eq!(m68k::of(PowerOf2, of(n.into()), &mut env), power);
            assert_eq!(m68k::of(LogarithmOf2, power, &mut env), if n == 0 { of(0) } else { of(n.into()) });
            assert_eq!(m68k::of(Exponent, power, &mut env), of(n.into()));
            assert_eq!(x87::times_log2(of(3), power, &mut env), of(3 * i128::from(n)));
        }
        for n in [1, -1] {
            let half = scale(ONE, -1, &mut env);
            assert_eq!(x87::power_less_one(of(n), &mut env), if n == 1 { ONE } else { half.negated() });
        }
        assert_eq!(x87::times_log2_of_more(of(5), of(1), &mut env), of(5));
        assert_eq!(env.flags & flag::ALL, 0);
    }
}

/// Whatever is given, nothing breaks: also patterns that are no numbers, and the greatest and the least ones.
#[test]
fn anything_goes_in() {
    let mut chance = Chance(9);
    let few = model::cases::few::<F80>();
    let curves = [
        ArcCosine, ArcSine, ArcTangent, HyperbolicArcTangent, Cosine, Sine, Tangent, HyperbolicCosine, HyperbolicSine, HyperbolicTangent, PowerOfE, PowerOfELessOne, PowerOf10, PowerOf2, LogarithmOfE,
        LogarithmOfEOfMore, LogarithmOf10, LogarithmOf2, Exponent, Digits,
    ];
    for n in 0..300_000 {
        let mut one = || if chance.next() & 1 == 0 { few[chance.of(few.len())] } else { F80 { head: chance.next() as u16, digits: chance.next() } };
        let (a, b) = (one(), one());
        for rules in [Rules::X87, Rules::M68K] {
            let mut env = Env { round: ROUNDS[n % 4], ..Env::new(rules) };
            for what in curves {
                m68k::of(what, a, &mut env);
            }
            let _ = (x87::sine(a, &mut env), x87::cosine(a, &mut env), x87::both(a, &mut env), x87::tangent(a, &mut env), x87::power_less_one(a, &mut env), x87::apart(a, &mut env));
            let _ = (x87::angle(a, b, &mut env), x87::times_log2(a, b, &mut env), x87::times_log2_of_more(a, b, &mut env), x87::scale(a, b, &mut env));
            let _ = (m68k::scale(a, b, &mut env), m68k::single(a, b, n % 8 < 4, &mut env), m68k::known(n as u8, &mut env));
        }
    }
}
