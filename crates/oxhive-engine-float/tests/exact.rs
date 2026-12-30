// Public: IEEE 754-2019
//! Every operation against the plain model of `model`, bit by bit and flag by flag: all roundings, smallness seen before and after, and the three
//! precisions of 80 bits. Each test says how many cases it did, and fails if there are fewer than there have to be.
//! Those with `fp_test_` are ours beside the 18 of QEMU.

mod model;

use model::cases::{Chance, few, one};
use model::{Known, Value, integer, of_integer, opposite, order, product, product_and_sum, quotient, read, remainder, root, sum, whole, write, write_with};
use oxhive_engine_float::*;
use std::cmp::Ordering;

const ROUNDS: [Round; 6] = [Round::Even, Round::Zero, Round::Down, Round::Up, Round::Away, Round::Odd];

/// Every way of working that changes the result of a format.
fn ways<F: Known>() -> Vec<Env> {
    let mut out = vec![];
    for round in ROUNDS {
        for tiny in [Tiny::Before, Tiny::After] {
            for digits_80 in if F::WIDTH == 80 { &[Digits80::All, Digits80::As64, Digits80::As32][..] } else { &[Digits80::All] } {
                out.push(Env { round, ..Env::new(Rules { tiny, digits_80: *digits_80, ..Rules::ARM }) });
            }
        }
    }
    out
}

fn check<F: Known>(name: &str, what: &dyn Fn() -> String, got: F, flags: u32, want: (Option<F>, u32)) {
    let same = match want.0 {
        Some(v) => v == got,
        None => matches!(read(got), Value::Nan { signalling: false }),
    };
    assert!(same && flags & flag::ALL == want.1, "{name} {} {}: gave {:x} with {:#x}, and it is {:x?} with {:#x}", F::NAME, what(), got.bits(), flags & flag::ALL, want.0.map(Known::bits), want.1);
}

/// One thing for each format, at the same time.
macro_rules! each {
    ($($name:ident),*; $do:ident $with:tt) => {
        std::thread::scope(|s| {
            let all = [$(s.spawn(|| $do::<$name> $with)),*];
            all.into_iter().map(|t| t.join().unwrap()).sum::<u64>()
        })
    };
}

fn enough(name: &str, did: u64, least: u64) {
    println!("{name}: {did} cases");
    assert!(did >= least, "{name}: only {did} cases, and there have to be {least}");
}

const PAIRS: u64 = 88 * 88 * 6;

fn two<F: Known>(name: &'static str, ours: fn(F, F, &mut Env) -> F, exact: fn(Value, Value, &Env) -> (Value, u32), chosen: bool) -> u64 {
    let mut chance = Chance(1);
    let all = few::<F>();
    let ways = if chosen { ways::<F>() } else { vec![Env::new(Rules::ARM)] };
    let mut did = 0;
    for n in 0..PAIRS as usize {
        let (a, b) = if n < all.len() * all.len() {
            (all[n / all.len()], all[n % all.len()])
        } else if n % 3 == 0 {
            (all[chance.of(all.len())], chance.number())
        } else {
            (chance.number(), chance.number())
        };
        let mut found = [None, None];
        for way in &ways {
            // What is exact depends on the rounding only for the sign of nothing.
            let (value, before) = *found[usize::from(way.round == Round::Down)].get_or_insert_with(|| exact(read(a), read(b), way));
            let (want, flags) = write::<F>(value, way);
            let mut env = *way;
            let got = ours(a, b, &mut env);
            check(name, &|| format!("{:x} {:x} {way:?}", a.bits(), b.bits()), got, env.flags, (want, before | flags));
            // Once more with inexact already raised, that is another way.
            let mut env = Env { flags: flag::INEXACT, ..*way };
            let again = ours(a, b, &mut env);
            assert!(again == got && env.flags & flag::ALL == before | flags | flag::INEXACT, "{name} {:x} {:x} {way:?}", a.bits(), b.bits());
            did += 1;
        }
    }
    did
}

#[test]
fn fp_test_add() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; two("add", add, sum, true));
    enough("add", did, PAIRS * 12 * 8);
}

#[test]
fn fp_test_sub() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; two("sub", sub, |a, b, env| sum(a, opposite(b), env), true));
    enough("sub", did, PAIRS * 12 * 8);
}

#[test]
fn fp_test_mul() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; two("mul", mul, |a, b, _| product(a, b), true));
    enough("mul", did, PAIRS * 12 * 8);
}

#[test]
fn fp_test_div() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; two("div", div, |a, b, _| quotient(a, b), true));
    enough("div", did, PAIRS * 12 * 8);
}

fn both_remainders<F: Known>() -> u64 {
    let mut chance = Chance(2);
    let all = few::<F>();
    let mut did = 0;
    for n in 0..PAIRS as usize {
        let (a, b): (F, F) = if n < all.len() * all.len() { (all[n / all.len()], all[n % all.len()]) } else { (chance.number(), chance.number()) };
        for near in [true, false] {
            let (value, flags, times) = remainder(read(a), read(b), near);
            for way in [Env::new(Rules::ARM), Env { round: Round::Down, ..Env::new(Rules { digits_80: Digits80::As32, tiny: Tiny::After, ..Rules::ARM }) }] {
                let mut env = way;
                let (got, count) = rem(a, b, near, &mut env);
                // What is left is always exact, whatever the rounding and the precision.
                let (want, more) = write_with::<F>(value, F::DIGITS + 1, &way);
                check("rem", &|| format!("{:x} {:x} {near}", a.bits(), b.bits()), got, env.flags, (want, flags | more));
                assert!(want.is_none() || count == times, "rem {} {:x} {:x} {near}: {count} times, and they are {times}", F::NAME, a.bits(), b.bits());
                did += 1;
            }
        }
    }
    did
}

#[test]
fn fp_test_rem() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; both_remainders());
    enough("rem", did, PAIRS * 4 * 6);
}

fn every_root<F: Known>() -> u64 {
    let (all, ways) = (one::<F>(&mut Chance(3), 30_000), ways::<F>());
    for &a in &all {
        let (value, before) = root(read(a));
        for way in &ways {
            let mut env = *way;
            let got = sqrt(a, &mut env);
            let (want, flags) = write::<F>(value, way);
            check("sqrt", &|| format!("{:x} {way:?}", a.bits()), got, env.flags, (want, before | flags));
            // Once more with inexact already raised, that is another way.
            let mut env = Env { flags: flag::INEXACT, ..*way };
            let again = sqrt(a, &mut env);
            assert!(again == got && env.flags & flag::ALL == before | flags | flag::INEXACT, "sqrt {:x} {way:?}", a.bits());
        }
    }
    (all.len() * ways.len()) as u64
}

#[test]
fn fp_test_sqrt() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; every_root());
    enough("sqrt", did, 30_000 * 12 * 8);
}

fn three<F: Known>(turns: usize) -> u64 {
    let mut chance = Chance(4);
    let all = few::<F>();
    let ways = ways::<F>();
    let cube = all.len().pow(3);
    for n in 0..turns {
        let (a, b, c) = if n < cube {
            (all[n / all.len() / all.len()], all[n / all.len() % all.len()], all[n % all.len()])
        } else {
            let (a, b) = (chance.number::<F>(), chance.number::<F>());
            // A third of them almost take the product away.
            let c = if n % 3 == 0 {
                let mut env = Env::new(Rules::ARM);
                let near = mul(a, b, &mut env).negated();
                if near.is_nan() { near } else { F::of(near.bits() ^ chance.next() as u128 & 3) }
            } else {
                chance.number()
            };
            (a, b, c)
        };
        let mut found = [None, None];
        // All the ways for those that TestFloat puts together, and one after another for the rest.
        let some = if n < cube { &ways[..] } else { let w = n % ways.len(); &ways[w..=w] };
        for way in some {
            let (value, before) = *found[usize::from(way.round == Round::Down)].get_or_insert_with(|| product_and_sum(read(a), read(b), read(c), way));
            let (want, flags) = write::<F>(value, way);
            let mut env = *way;
            let got = mul_add(a, b, c, &mut env);
            check("mulAdd", &|| format!("{:x} {:x} {:x} {way:?}", a.bits(), b.bits(), c.bits()), got, env.flags, (want, before | flags));
            // Once more with inexact already raised, that is another way in 64 bits.
            if F::WIDTH == 64 {
                let mut env = Env { flags: flag::INEXACT, ..*way };
                let again = mul_add(a, b, c, &mut env);
                assert!(again == got && env.flags & flag::ALL == before | flags | flag::INEXACT, "mulAdd {:x} {:x} {:x} {way:?}", a.bits(), b.bits(), c.bits());
            }
        }
    }
    (cube * ways.len() + turns.saturating_sub(cube)) as u64
}

#[test]
fn fp_test_mul_add() {
    const TURNS: usize = 9 * 88 * 88 * 88;
    let did = each!(F16, Bf16, F32, F64, F80, F128; three(TURNS));
    enough("mulAdd", did, 6 * TURNS as u64 + 88 * 88 * 88 * 11 * 6);
}

/// Other signs, another scale and another format are the same operation with other numbers.
#[test]
fn what_changes_in_a_product_that_is_added() {
    let mut chance = Chance(5);
    let mut did = 0u64;
    for n in 0..2_000_000 {
        let (a, b, c) = (chance.number::<F64>(), chance.number::<F64>(), chance.number::<F64>());
        let how = Fused { less_product: n & 1 != 0, less_added: n & 2 != 0, less_result: n & 4 != 0, scale: [0, 0, -1, 1, -40][n % 5] };
        let way = Env { round: ROUNDS[n % 6], ..Env::new(Rules::ARM) };
        let given = if how.less_product { opposite(read(a)) } else { read(a) };
        let (value, before) = product_and_sum(given, read(b), if how.less_added { opposite(read(c)) } else { read(c) }, &way);
        let value = match value {
            Value::Number { negative, size, exponent, more } => Value::Number { negative, size, exponent: exponent + i64::from(how.scale), more },
            v => v,
        };
        let turned = |v: Option<u128>, top: u32| if how.less_result { v.map(|v| v ^ 1 << top) } else { v };
        let mut env = way;
        let got = mul_add_with(a, b, c, how, &mut env);
        let (want, flags) = write::<F64>(value, &way);
        check("mulAdd", &|| format!("{:x} {:x} {:x} {how:?} {way:?}", a.0, b.0, c.0), got, env.flags, (turned(want.map(Known::bits), 63).map(F64::of), before | flags));
        let mut env = way;
        let got: F32 = mul_add_to(a, b, c, how, &mut env);
        let (want, flags) = write::<F32>(value, &way);
        check("mulAdd to", &|| format!("{:x} {:x} {:x} {how:?} {way:?}", a.0, b.0, c.0), got, env.flags, (turned(want.map(Known::bits), 31).map(F32::of), before | flags));
        did += 2;
    }
    enough("mulAdd, with other signs", did, 4_000_000);
}

type Shorter = fn(F64, F64, &mut Env) -> F32;

/// Rounded once to a smaller format.
#[test]
fn from_one_format_to_a_smaller_one_in_one_step() {
    let mut chance = Chance(6);
    for n in 0..1_000_000 {
        let (a, b) = (chance.number::<F64>(), chance.number::<F64>());
        let way = Env { round: ROUNDS[n % 6], ..Env::new(if n & 64 != 0 { Rules::SSE } else { Rules::ARM }) };
        let all: [(&str, Shorter, (Value, u32)); 5] = [
            ("add", add_to, sum(read(a), read(b), &way)),
            ("sub", sub_to, sum(read(a), opposite(read(b)), &way)),
            ("mul", mul_to, product(read(a), read(b))),
            ("div", div_to, quotient(read(a), read(b))),
            ("sqrt", |a, _, env| sqrt_to(a, env), root(read(a))),
        ];
        for (name, ours, (value, before)) in all {
            let mut env = way;
            let got = ours(a, b, &mut env);
            let (want, flags) = write::<F32>(value, &way);
            check(name, &|| format!("to 32 {:x} {:x} {way:?}", a.0, b.0), got, env.flags, (want, before | flags));
        }
    }
}

fn compared<F: Known>(quiet: bool, right: fn(Option<Ordering>) -> bool) -> u64 {
    let mut chance = Chance(7);
    let all = few::<F>();
    for n in 0..PAIRS as usize {
        let (a, b) = if n < all.len() * all.len() {
            (all[n / all.len()], all[n % all.len()])
        } else {
            let a = chance.number::<F>();
            (a, if n % 4 == 0 { F::of(a.bits() ^ 1) } else if n % 4 == 1 { a } else { chance.number() })
        };
        let mut env = Env::new(Rules::ARM);
        let got = compare(a, b, quiet, &mut env);
        let want = order(read(a), read(b));
        let signalling = [read(a), read(b)].contains(&Value::Nan { signalling: true });
        let flags = if want.is_none() && (signalling || !quiet) { flag::INVALID } else { 0 };
        assert!(got == want && right(got) == right(want) && env.flags & flag::ALL == flags, "{} {:x} {:x}: {got:?}, and it is {want:?}", F::NAME, a.bits(), b.bits());
    }
    PAIRS
}

macro_rules! compared {
    ($($name:ident $quiet:literal $right:expr;)*) => {$(
        #[test]
        fn $name() {
            let did = each!(F16, Bf16, F32, F64, F80, F128; compared($quiet, $right));
            enough(stringify!($name), did, PAIRS * 6);
        }
    )*};
}
compared! {
    fp_test_eq_signaling false |o| o == Some(Ordering::Equal);
    fp_test_le false |o| o.is_some_and(Ordering::is_le);
    fp_test_le_quiet true |o| o.is_some_and(Ordering::is_le);
    fp_test_lt_quiet true |o| o.is_some_and(Ordering::is_lt);
    eq true |o| o == Some(Ordering::Equal);
    lt false |o| o.is_some_and(Ordering::is_lt);
}

fn to_whole<F: Known>() -> u64 {
    let all = one::<F>(&mut Chance(8), 30_000);
    for &a in &all {
        for round in ROUNDS {
            let (value, flags) = whole(read(a), round);
            for exact in [true, false] {
                let mut env = Env::new(Rules { digits_80: Digits80::As32, ..Rules::ARM });
                let got = round_to_whole(a, round, exact, &mut env);
                let (want, more) = write_with::<F>(value, F::DIGITS + 1, &Env::new(Rules::ARM));
                assert_eq!(more, 0);
                check("round to whole", &|| format!("{:x} {round:?} {exact}", a.bits()), got, env.flags, (want, if exact { flags } else { flags & !flag::INEXACT }));
            }
        }
    }
    all.len() as u64 * 12
}

#[test]
fn fp_test_round_to_integer() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; to_whole());
    enough("round to whole", did, 30_000 * 12 * 6);
}

fn converted_to<F: Known, R: Known>(all: &[F]) -> u64 {
    for &a in all {
        // The precision of 80 bits is not for what is only loaded.
        for way in ways::<F32>() {
            let mut env = Env { rules: Rules { digits_80: Digits80::As32, ..way.rules }, ..way };
            let got: R = convert(a, &mut env);
            let value = read(a);
            let before = if value == (Value::Nan { signalling: true }) { flag::INVALID } else { 0 };
            let (want, flags) = write::<R>(value, &way);
            check("convert", &|| format!("from {} {:x} {way:?}", F::NAME, a.bits()), got, env.flags, (want, before | flags));
        }
    }
    all.len() as u64 * 12
}

fn converted<F: Known>() -> u64 {
    let all = one::<F>(&mut Chance(9), 20_000);
    converted_to::<F, F16>(&all) + converted_to::<F, Bf16>(&all) + converted_to::<F, F32>(&all) + converted_to::<F, F64>(&all) + converted_to::<F, F80>(&all) + converted_to::<F, F128>(&all)
}

#[test]
fn fp_test_float_to_float() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; converted());
    enough("convert", did, 20_000 * 12 * 36);
}

fn to_integers<F: Known>(signed: bool) -> u64 {
    let all = one::<F>(&mut Chance(10), 30_000);
    let mut did = 0;
    for &a in &all {
        for bits in [8, 16, 32, 64, 128] {
            for round in ROUNDS {
                let (want, flags) = integer(read(a), round, signed, bits);
                for (exact, scale) in [(true, 0), (false, 0), (true, 7)] {
                    let (want, flags) = if scale == 0 {
                        (want, flags)
                    } else {
                        let value = match read(a) {
                            Value::Number { negative, size, exponent, more } => Value::Number { negative, size, exponent: exponent + i64::from(scale), more },
                            v => v,
                        };
                        integer(value, round, signed, bits)
                    };
                    let mut env = Env::new(Rules::ARM);
                    let how = To { round, exact, scale };
                    let got = if signed { to_signed(a, bits, how, &mut env) } else { to_unsigned(a, bits, how, &mut env) as i128 };
                    // Those of ARM: nothing for a NaN, and else the end that is nearer.
                    let want = want.unwrap_or_else(|| {
                        let least = if signed { i128::MIN >> (128 - bits) } else { 0 };
                        let greatest = if signed { i128::MAX >> (128 - bits) } else { (u128::MAX >> (128 - bits)) as i128 };
                        if a.is_nan() { 0 } else if a.is_negative() { least } else { greatest }
                    });
                    let flags = if exact { flags } else { flags & !flag::INEXACT };
                    assert!(got == want && env.flags & flag::ALL == flags, "{} {:x} to {bits} bits {how:?}: {got:x} with {:#x}, and it is {want:x} with {flags:#x}", F::NAME, a.bits(), env.flags & flag::ALL);
                    did += 1;
                }
            }
        }
    }
    did
}

#[test]
fn fp_test_float_to_int() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; to_integers(true));
    enough("to whole numbers with sign", did, 30_000 * 90 * 6);
}

#[test]
fn fp_test_float_to_uint() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; to_integers(false));
    enough("to whole numbers without sign", did, 30_000 * 90 * 6);
}

fn of_integers<F: Known>(signed: bool) -> u64 {
    let mut chance = Chance(11);
    let mut did = 0;
    for bits in [32, 64, 127] {
        for n in 0..30_000u32 {
            let long = if n % 3 == 0 { chance.long() } else { chance.digits::<F128>().rotate_left(n) } >> (chance.next() % 126);
            let long = if signed { (long as i128) << (128 - bits) >> (128 - bits) } else { (long << (128 - bits) >> (128 - bits)) as i128 };
            for way in ways::<F>().iter().step_by(ways::<F>().len() / 12 + usize::from(F::WIDTH == 80)) {
                let mut env = *way;
                let got: F = if signed { of_signed(long, 0, &mut env) } else { of_unsigned(long as u128, 0, &mut env) };
                let (want, flags) = write_with::<F>(of_integer(long), F::DIGITS + 1, way);
                check("of a whole number", &|| format!("{long} {way:?}"), got, env.flags, (want, flags));
                did += 1;
            }
        }
    }
    did
}

#[test]
fn fp_test_int_to_float() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; of_integers(true));
    enough("of whole numbers with sign", did, 30_000 * 3 * 9 * 6);
}

#[test]
fn fp_test_uint_to_float() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; of_integers(false));
    enough("of whole numbers without sign", did, 30_000 * 3 * 9 * 6);
}

/// Rounded once to the nearest of 64 bits: none may be even one unit away.
#[test]
fn fp_test_log2() {
    let near = |x: f64| {
        let mut env = Env::new(Rules::ARM);
        f64::from_bits(log2(F64(x.to_bits()), &mut env).0)
    };
    for (x, y) in [(0.0, f64::NEG_INFINITY), (1.0, 0.0), (2.0, 1.0), (4.0, 2.0), (18446744073709551616.0, 64.0), (f64::INFINITY, f64::INFINITY), (0.5, -1.0), (f64::from_bits(1), -1074.0)] {
        assert_eq!(near(x).to_bits(), y.to_bits(), "{x}");
    }
    let mut env = Env::new(Rules::ARM);
    assert!(log2(F64((-1f64).to_bits()), &mut env).is_nan() && env.flags & flag::ALL == flag::INVALID);
    let each = |seed: u64| {
        let mut chance = Chance(seed);
        for n in 0..8_000 {
            let by_chance = f64::from_bits(chance.next() >> 12 | 0x3FF << 52) - 1.0;
            let x = match n % 4 {
                0 => 1.0 + by_chance,
                1 => by_chance * 100.0,
                // Next to 1 the logarithm is next to nothing, and all its digits have to be there.
                2 => 1.0 + by_chance * (0.5f64).powi(n / 200),
                _ => f64::from_bits(chance.number::<F64>().0 & !(1 << 63)),
            };
            if x == 0.0 || !x.is_finite() {
                continue;
            }
            let way = Env { round: ROUNDS[n as usize / 4 % 6], ..Env::new(Rules::ARM) };
            let mut env = way;
            let got = log2(F64(x.to_bits()), &mut env);
            check("log2", &|| format!("{x:e} {way:?}"), got, env.flags, write::<F64>(model::log2(read(F64(x.to_bits()))), &way));
        }
    };
    std::thread::scope(|s| {
        for seed in 0..4 {
            s.spawn(move || each(seed));
        }
    });
    enough("log2", 32_000, 20_000);
}

fn extremes<F: Known>() -> u64 {
    let mut chance = Chance(12);
    let all = few::<F>();
    let mut did = 0;
    for n in 0..PAIRS as usize {
        let (a, b): (F, F) = if n < all.len() * all.len() { (all[n / all.len()], all[n % all.len()]) } else { (chance.number(), chance.number()) };
        let (x, y) = (read(a), read(b));
        let nan = |v| matches!(v, Value::Nan { .. });
        let signalling = [x, y].contains(&Value::Nan { signalling: true });
        for (greatest, sizes) in [(false, false), (true, false), (false, true), (true, true)] {
            for how in [Extreme::Nan, Extreme::Number, Extreme::OnlyNumber, Extreme::Second] {
                let size = |v| if x.eq(&v) && a.is_negative() || y.eq(&v) && b.is_negative() { opposite(v) } else { v };
                let by = if sizes { order(size(x), size(y)).map(|o| if o == Ordering::Equal { order(x, y).unwrap() } else { o }) } else { order(x, y) };
                let want = match by {
                    None => match how {
                        Extreme::Second => Some(b),
                        Extreme::Number if !signalling && !(nan(x) && nan(y)) => Some(if nan(x) { b } else { a }),
                        Extreme::OnlyNumber if !(nan(x) && nan(y)) => Some(if nan(x) { b } else { a }),
                        _ => None,
                    },
                    Some(Ordering::Equal) if how == Extreme::Second => Some(b),
                    // Two zeros: the one with a sign is less.
                    Some(Ordering::Equal) => Some(if a.is_negative() == greatest { b } else { a }),
                    Some(o) => Some(if (o == Ordering::Greater) == greatest { a } else { b }),
                };
                let flags = if by.is_none() && (signalling || how == Extreme::Second) { flag::INVALID } else { 0 };
                let mut env = Env::new(Rules::ARM);
                let got = extreme(a, b, greatest, sizes, how, &mut env);
                if how == Extreme::Second && by.is_none() {
                    assert!(got == b && env.flags & flag::ALL == flags);
                } else {
                    check("extreme", &|| format!("{:x} {:x} {greatest} {sizes} {how:?}", a.bits(), b.bits()), got, env.flags, (want, flags));
                }
                did += 1;
            }
        }
    }
    did
}

#[test]
fn the_least_and_the_greatest() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; extremes());
    enough("the least and the greatest", did, PAIRS * 16 * 6);
}

fn scaled<F: Known>() -> u64 {
    let (all, mut chance) = (one::<F>(&mut Chance(13), 30_000), Chance(14));
    let mut did = 0;
    for &a in &all {
        for way in ways::<F>() {
            let by = [0, 1, -1, chance.next() as i32 % 300, chance.next() as i32 % 40_000, i32::MAX, i32::MIN][chance.of(7)];
            let mut env = way;
            let got = scale(a, by, &mut env);
            // Past this nothing changes.
            let (value, before) = match read(a) {
                Value::Number { negative, size, exponent, more } => (Value::Number { negative, size, exponent: exponent + i64::from(by.clamp(-60_000, 60_000)), more }, 0),
                Value::Nan { signalling } => (model::INVALID, u32::from(signalling)),
                v => (v, 0),
            };
            let (want, flags) = write::<F>(value, &way);
            check("scale", &|| format!("{:x} by {by} {way:?}", a.bits()), got, env.flags, (want, before | flags));
            did += 1;
        }
    }
    did
}

#[test]
fn times_a_power_of_two() {
    let did = each!(F16, Bf16, F32, F64, F80, F128; scaled());
    enough("scale", did, 30_000 * 12 * 8);
}

type Of80 = fn(F80, F80, F80, &mut Env) -> F80;

/// The 80 bits of the 68881: one exponent more, and infinity without digits.
#[test]
fn eighty_bits_of_the_68881() {
    let mut chance = Chance(15);
    let few = few::<F80>();
    let mut did = 0;
    for _ in 0..200_000 {
        let mut one = || {
            let mut v = if chance.of(3) == 0 { few[chance.of(few.len())] } else { chance.number::<F80>() };
            // With exponent 0 the first digit is there or not.
            if v.head & 0x7FFF == 0 || chance.of(8) == 0 {
                v = F80 { head: v.head & 0x8000, digits: v.digits ^ (chance.next() & 1) << 63 };
            }
            v
        };
        let (a, b, c) = (one(), one(), one());
        let [x, y, z] = [a, b, c].map(|v| model::read_with(v, 0));
        for round in ROUNDS {
            for tiny in [Tiny::Before, Tiny::After] {
                for digits_80 in [Digits80::All, Digits80::As64] {
                    let way = Env { round, ..Env::new(Rules { tiny, digits_80, infinity_by_zero: InfinityByZero::Default, ..Rules::M68K }) };
                    let all: [(&str, Of80, (Value, u32)); 5] = [
                        ("add", |a, b, _, e| add(a, b, e), sum(x, y, &way)),
                        ("mul", |a, b, _, e| mul(a, b, e), product(x, y)),
                        ("div", |a, b, _, e| div(a, b, e), quotient(x, y)),
                        ("sqrt", |a, _, _, e| sqrt(a, e), root(x)),
                        ("mulAdd", |a, b, c, e| mul_add(a, b, c, e), product_and_sum(x, y, z, &way)),
                    ];
                    for (name, ours, (value, before)) in all {
                        let mut env = way;
                        let got = ours(a, b, c, &mut env);
                        let (want, flags) = write::<F80>(value, &way);
                        check(name, &|| format!("{:x} {:x} {:x} {way:?}", a.bits(), b.bits(), c.bits()), got, env.flags, (want, before | flags));
                        did += 1;
                    }
                }
            }
        }
    }
    enough("80 bits of the 68881", did, 200_000 * 24 * 5);
}

/// A result of the node may be taken without calling this crate, and without asking anything of what goes in, when inexact is already raised, to the nearest one, and
/// small numbers are kept: it is good if its exponent is neither of the two first ones nor of the two last ones. The zero of a sum is good too.
#[test]
fn the_exponent_of_a_result_is_enough() {
    macro_rules! each_one {
        ($name:ident, $float:ident, $digits:literal, $last:literal) => {{
            let all = one::<$name>(&mut Chance(11), 1200);
            let mut good = [0u64; 5];
            let mut look = |what: usize, a: $name, b: $name, node: $float, ours: fn($name, $name, &mut Env) -> $name| {
                let bits = node.to_bits();
                let e = (bits >> $digits) & $last;
                if e.wrapping_sub(2) <= $last - 4 || what < 2 && bits << 1 == 0 {
                    for rules in [Rules::ARM, Rules::RISCV, Rules::POWER, Rules::MIPS] {
                        let mut env = Env { flags: flag::INEXACT, ..Env::new(rules) };
                        let want = ours(a, b, &mut env);
                        assert!(want.0 == bits && env.flags & flag::ALL == flag::INEXACT, "{what} {:x} {:x}: {bits:x} and not {:x} with {:x}", a.0, b.0, want.0, env.flags);
                    }
                    good[what] += 1;
                }
            };
            for &a in &all {
                let x = $float::from_bits(a.0);
                look(4, a, a, x.sqrt(), |a, _, env| sqrt(a, env));
                for &b in &all {
                    let y = $float::from_bits(b.0);
                    look(0, a, b, x + y, add);
                    look(1, a, b, x - y, sub);
                    look(2, a, b, x * y, mul);
                    look(3, a, b, x / y, div);
                }
            }
            println!("{}: of {} pairs {good:?} are good", $name::NAME, all.len() * all.len());
            assert!(good[..4].iter().all(|&n| n > all.len() as u64 * 100) && good[4] > 100);
        }};
    }
    each_one!(F32, f32, 23, 255);
    each_one!(F64, f64, 52, 2047);
}
