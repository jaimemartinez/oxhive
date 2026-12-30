// Own
//! Reads what `packaging/engine/float/formats.c` says of the decimal numbers of POWER (`formats POWER`) or of those of the VAX (`formats VAX`), and says where ours is not the same.

use oxhive_engine_float::decimal::{self, D32, D64, D128, Decimal, Sign, Way};
use oxhive_engine_float::vax::{self, As, Vax};
use oxhive_engine_float::{Env, Rules, flag};
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::BufRead;

/// The eight of POWER, in its order.
const WAYS: [Way; 8] = [Way::Even, Way::Zero, Way::Up, Way::Down, Way::HalfAway, Way::HalfZero, Way::Away, Way::Shorter];

/// The number after a name.
fn last(what: &str, name: &str) -> i32 {
    what[name.len()..].parse().expect("a number")
}

fn two<D: Decimal>(what: &str, way: Way, a: u128, b: u128, env: &mut Env) -> u128 {
    let (left, power_in) = (128 - D::WIDTH, (a >> 64) as i64);
    let (keep, a, b) = (((b >> 64) as u32) & 63, D::of_bits(a >> left), D::of_bits(b >> left));
    let compared = |o: Option<Ordering>| match o {
        Some(Ordering::Less) => 8 << 64,
        Some(Ordering::Greater) => 4 << 64,
        Some(Ordering::Equal) => 2 << 64,
        None => 1 << 64,
    };
    let out = match what {
        "add" => decimal::add(a, b, way, env),
        "sub" => decimal::sub(a, b, way, env),
        "mul" => decimal::mul(a, b, way, env),
        "div" => decimal::div(a, b, way, env),
        "like" => decimal::like(a, b, way, env),
        "whole" => decimal::round_to_whole(a, way, true, env),
        "near" => decimal::round_to_whole(a, way, false, env),
        "digits" => decimal::with_digits(a, keep, way, env),
        "less" => return compared(decimal::compare(a, b, false, env)),
        "compare" => return compared(decimal::compare(a, b, true, env)),
        // One that signals goes on doing it, with nothing raised, as when it grows from this size.
        "to32" if a.bits() >> (D::WIDTH - 7) & 63 == 63 => return decimal::longer::<D, D32>(a).bits() << 64,
        "to32" => return decimal::convert::<D, D32>(a, way, env).bits() << 64,
        "to64" => return decimal::convert::<D, D64>(a, way, env).bits() << 64,
        "int" => return u128::from(decimal::to_signed(a, 64, way, env) as u64) << 64,
        // This one does look at what signals.
        "longer" => return decimal::convert::<D, D128>(a, way, env).bits(),
        _ if what.starts_with("left") => decimal::moved(a, last(what, "left")),
        _ if what.starts_with("right") => decimal::moved(a, -last(what, "right")),
        "row0" => return decimal::to_four_bits(a, Sign::None) << left,
        "row2" => return decimal::to_four_bits(a, Sign::Last(12)) << left,
        "row3" => return decimal::to_four_bits(a, Sign::Last(15)) << left,
        "ofrow0" => decimal::of_four_bits(a.bits(), false, env),
        "ofrow1" => decimal::of_four_bits(a.bits(), true, env),
        "power" => return u128::from(decimal::power_of(a) as u64) << 64,
        "ofpower" => decimal::with_power_of(b, power_in),
        "tstex" => return compared(decimal::compare_power(a, b)),
        "tstsf" => return compared(decimal::compare_digits(keep, a)),
        // The sign in the first bit of the four, and whether it is of that class in the third.
        _ if what.starts_with("class") => return u128::from(u32::from(decimal::raw(a).negative) << 3 | u32::from(decimal::class(a) == last(what, "class") as u8) << 1) << 64,
        _ => panic!("nothing is called {what}"),
    };
    out.bits() << left
}

fn power(what: &str, width: &str, way: u32, a: u128, b: u128) -> (u128, u32) {
    let (way, mut env) = (WAYS[way as usize], Env::new(Rules::POWER));
    let n = i128::from((a >> 64) as i64);
    let out = match (what, width) {
        ("ofint", "64") => decimal::of_signed::<D64>(n, way, &mut env).bits() << 64,
        ("ofint", _) => decimal::of_signed::<D128>(n, way, &mut env).bits(),
        ("longer", "32") => decimal::longer::<D32, D64>(D32((a >> 64) as u32)).bits() << 64,
        (_, "64") => two::<D64>(what, way, a, b, &mut env),
        _ => two::<D128>(what, way, a, b, &mut env),
    };
    // What FPSCR says of each thing.
    let bits = [
        (flag::INVALID, 29), (flag::OVERFLOW, 28), (flag::UNDERFLOW, 27), (flag::DIVIDED_BY_ZERO, 26), (flag::INEXACT, 25), (flag::SIGNALLING, 24), (flag::INFINITY_LESS_INFINITY, 23),
        (flag::INFINITY_BETWEEN_INFINITY, 22), (flag::ZERO_BETWEEN_ZERO, 21), (flag::INFINITY_BY_ZERO, 20), (flag::COMPARED, 19), (flag::INEXACT, 17), (flag::TO_WHOLE, 8),
    ];
    (out, bits.iter().map(|(f, n)| u32::from(env.flags & f != 0) << n).sum())
}

fn alpha(what: &str, width: &str, way: u32, a: u128, b: u128) -> (u128, u32) {
    let (how, mut env) = (As { short: width == "32", cut: way == 1 }, Env::new(Rules::ALPHA));
    let env = &mut env;
    let (a, b) = (Vax(a as u64), Vax(b as u64));
    let half = |yes: bool| Vax(if yes { 0x4000 << 48 } else { 0 });
    let out = match what {
        "add" => vax::add(a, b, how, env),
        "sub" => vax::sub(a, b, how, env),
        "mul" => vax::mul(a, b, how, env),
        "div" => vax::div(a, b, how, env),
        "sqrt" => vax::sqrt(a, how, env),
        "to32" => vax::convert(a, how, env),
        "ofint" => vax::of_signed(a.0 as i64, how, env),
        "int" => Vax(vax::to_turning(a, how.cut, env).0 as u64),
        "equal" => half(vax::compare(a, b, env) == Some(Ordering::Equal)),
        "less" => half(vax::compare(a, b, env) == Some(Ordering::Less)),
        "lessequal" => half(vax::compare(a, b, env).is_some_and(|o| o != Ordering::Greater)),
        _ => panic!("nothing is called {what}"),
    };
    // Here only whether there is an exception.
    let stops = env.flags & (flag::INVALID | flag::DIVIDED_BY_ZERO | flag::OVERFLOW) != 0;
    (if stops { 0 } else { out.0.into() }, u32::from(stops))
}

/// Where the running one does not do what the Power ISA (5.5.8.1, 5.6.7 and those of each instruction) says, and ours does.
fn known(what: &str, width: &str, a: u128, got: (u128, u32), want: (u128, u32)) -> bool {
    let special = |n: u128| n >> 122 & 30 == 30;
    let nan = |n: u128| n >> 122 & 31 == 31;
    let same = |x: u128, y: u128| {
        let digits = if width == "64" { (decimal::raw(D64((x >> 64) as u64)), decimal::raw(D64((y >> 64) as u64))) } else { (decimal::raw(D128(x)), decimal::raw(D128(y))) };
        digits.0 == digits.1
    };
    match what {
        // The last digits of a NaN go with it to a smaller size, and there it says nothing of one that signals.
        "to32" | "to64" => nan(a),
        // The digits written in an infinity or a NaN are moved and taken out like those of any other.
        _ if what.starts_with("left") || what.starts_with("right") || what.starts_with("row") => special(a) && got.1 == want.1,
        // It takes 1010 for a digit.
        "ofrow0" | "ofrow1" => got.1 & 1 << 8 != 0 && (0..32).any(|n| a >> (4 * n) & 15 == 10),
        // What was not written in the preferred way comes out in it; and what is written in an infinity or a NaN is the digits of the number that is made, where the other one leaves zeros.
        "ofpower" => got.1 == want.1 && (same(got.0, want.0) || special(a)),
        _ => false,
    }
}

fn main() {
    let name = std::env::args().nth(1).expect("POWER or VAX");
    let mut all = BTreeMap::<String, (u64, u64, u64, u64)>::new();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let words: Vec<_> = line.split(' ').collect();
        let [what, width, way, rest @ ..] = &words[..] else { panic!("{line}") };
        let [a, b, z, flags] = [0, 1, 2, 3].map(|n| u128::from_str_radix(rest[n], 16).expect("a number"));
        let way = way.parse().expect("a number");
        let (got, want) = if name == "VAX" {
            (alpha(what, width, way, a, b), (z, u32::from(flags != 0)))
        } else {
            // Without FX, what is summed up of the rest, and the class of the result. FR, that says that it was rounded further from zero, never comes out of the running one, and ours says it.
            // The running one leaves what DRDPQ gives in the second register of the two, and zero in the first.
            let z = if *what == "to64" { z << 64 } else { z };
            (power(what, width, way, a, b), (z, flags as u32 & 0x3FFA_0100))
        };
        let (did, bits, raised, its) = all.entry(format!("{what} {width}")).or_default();
        *did += 1;
        if got != want && name == "POWER" && known(what, width, if *what == "ofpower" { b } else { a }, got, want) {
            *its += 1;
            continue;
        }
        let same = (got.0 == want.0, got.1 == want.1);
        *bits += u64::from(!same.0);
        *raised += u64::from(!same.1);
        if !same.0 && *bits <= 5 || !same.1 && *raised <= 5 {
            println!("  {name} {line}: ours {:x} {:x}", got.0, got.1);
        }
    }
    for (what, (did, bits, flags, its)) in &all {
        println!("{name} {what}: {did} cases, {bits} with other bits, {flags} with other flags ({its} more that `known` explains)");
    }
    assert!(!all.is_empty(), "nothing came in");
    std::process::exit(i32::from(all.values().any(|(_, a, b, _)| a + b > 0)));
}
