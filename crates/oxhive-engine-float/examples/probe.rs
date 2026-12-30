// Own
//! Reads what a processor answers (`packaging/engine/float/probe.c`) and says where ours, with the rules of that processor, is not the same.

use oxhive_engine_float::curve::{m68k, x87};
use oxhive_engine_float::estimate::{riscv_reciprocal, riscv_reciprocal_root};
use oxhive_engine_float::*;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::BufRead;

fn rules(name: &str) -> Rules {
    match name {
        "ARM" => Rules::ARM,
        "RISCV" => Rules::RISCV,
        "POWER" => Rules::POWER,
        "S390" => Rules::S390,
        "MIPS" => Rules::MIPS,
        "MIPS6" => Rules::MIPS_2008,
        "SPARC" => Rules::SPARC,
        "ALPHA" => Rules::ALPHA,
        "HPPA" => Rules::HPPA,
        "SH4" => Rules::SH4,
        "M68K" => Rules::M68K,
        "X86" => Rules::SSE,
        "HEXAGON" => Rules::HEXAGON,
        "MICROBLAZE" => Rules::MICROBLAZE,
        "OPENRISC" => Rules::OPENRISC,
        "LOONGARCH" => Rules::LOONGARCH,
        // Small numbers are zeros.
        "POWER_VECTOR" => Rules::POWER_VECTOR,
        "MIPS_QUICK" => Rules::MIPS_QUICK,
        "MIPS6_QUICK" => Rules::MIPS_2008_QUICK,
        "ALPHA_QUICK" => Rules::ALPHA_QUICK,
        "HPPA_QUICK" => Rules::HPPA_QUICK,
        "SH4_QUICK" => Rules::SH4_QUICK,
        _ => panic!("no rules are called {name}"),
    }
}

/// What only the 68881 has.
fn of_the_68881(what: &str, a: F80, b: F80, env: &mut Env) -> Option<F80> {
    use m68k::Curve::*;
    let curve = match what {
        "facos" => ArcCosine,
        "fasin" => ArcSine,
        "fatan" => ArcTangent,
        "fatanh" => HyperbolicArcTangent,
        "fcos" => Cosine,
        "fsin" => Sine,
        "ftan" => Tangent,
        "fcosh" => HyperbolicCosine,
        "fsinh" => HyperbolicSine,
        "ftanh" => HyperbolicTangent,
        "fetox" => PowerOfE,
        "fetoxm1" => PowerOfELessOne,
        "ftentox" => PowerOf10,
        "ftwotox" => PowerOf2,
        "flogn" => LogarithmOfE,
        "flognp1" => LogarithmOfEOfMore,
        "flog10" => LogarithmOf10,
        "flog2" => LogarithmOf2,
        "fgetexp" => Exponent,
        "fgetman" => Digits,
        "fscale" => return Some(m68k::scale(a, b, env)),
        "fsglmul" | "fsgldiv" => return Some(m68k::single(a, b, what == "fsgldiv", env)),
        "fmod" | "frem" => return Some(rem(a, b, what == "frem", env).0),
        _ => return Some(m68k::known(what.strip_prefix("known")?.parse().ok()?, env)),
    };
    Some(m68k::of(curve, a, env))
}

/// What only the 387 has. An angle that is too big is not tried.
fn of_the_387(what: &str, a: F80, b: F80, env: &mut Env) -> Option<F80> {
    use x87::Known::*;
    Some(match what {
        "xsin" => x87::sine(a, env).unwrap_or(F80 { head: 0, digits: 0 }),
        "xcos" => x87::cosine(a, env).unwrap_or(F80 { head: 0, digits: 0 }),
        "xtan" => x87::tangent(a, env).unwrap_or(F80 { head: 0, digits: 0 }),
        "xsine" => x87::both(a, env).map_or(F80 { head: 0, digits: 0 }, |b| b.0),
        "xcosine" => x87::both(a, env).map_or(F80 { head: 0, digits: 0 }, |b| b.1),
        "xpow" => x87::power_less_one(a, env),
        "xscale" => x87::scale(a, b, env),
        "xatan" => x87::angle(b, a, env),
        "xlog" => x87::times_log2(b, a, env),
        "xlogp1" => x87::times_log2_of_more(b, a, env),
        "xdigits" => x87::apart(a, env).1,
        "xexponent" => x87::apart(a, env).0,
        _ => x87::known([Log2Of10, Log2OfE, Pi, Log10Of2, LnOf2][what.strip_prefix("known")?.parse::<usize>().ok()?], env.round),
    })
}

type Given<'a> = (&'a str, u128, u128, u128);

fn whole(what: &str, env: &mut Env, signed: impl Fn(u32, To, &mut Env) -> i128, unsigned: impl Fn(u32, To, &mut Env) -> u128) -> Option<u128> {
    let bits = what[1..].parse().ok()?;
    let to = To::new(Round::Zero);
    match &what[..1] {
        "i" => Some(signed(bits, to, env) as u128 & (u128::MAX >> (128 - bits))),
        "u" => Some(unsigned(bits, to, env)),
        _ => None,
    }
}

fn ours<F: Format + Copy>((what, a, b, c): Given, of: fn(u128) -> F, bits: fn(F) -> u128, env: &mut Env) -> Option<u128> {
    let (a, b, c) = (of(a), of(b), of(c));
    Some(match what {
        "add2" => bits(add(a, b, env)),
        "sub2" => bits(sub(a, b, env)),
        "mul2" => bits(mul(a, b, env)),
        "div2" => bits(div(a, b, env)),
        "sqrt" => bits(sqrt(a, env)),
        "fma" => bits(mul_add(a, b, c, env)),
        "rec7" => bits(riscv_reciprocal(a, env)),
        "rsqrt7" => bits(riscv_reciprocal_root(a, env)),
        "eq2" => u128::from(compare(a, b, true, env) == Some(Ordering::Equal)),
        "lt2" => u128::from(compare(a, b, true, env) == Some(Ordering::Less)),
        "less2" => u128::from(compare(a, b, false, env) == Some(Ordering::Less)),
        "to32" => convert::<F, F32>(a, env).0.into(),
        "to64" => convert::<F, F64>(a, env).0.into(),
        "to128" => convert::<F, F128>(a, env).0,
        // Alpha goes to 64 bits and turns round. That it did not fit has a flag of its own, and inexact.
        "i32" | "i64" if env.rules == Rules::ALPHA || env.rules == Rules::ALPHA_QUICK => {
            let out = to_turning(a, 64, Round::Zero, env).0 as u64;
            if env.flags & flag::INVALID != 0 && a.split().1 != F::LAST {
                env.flags = flag::INEXACT;
            }
            if what == "i32" { u128::from(out as u32) } else { out.into() }
        }
        _ => return whole(what, env, |n, to, env| to_signed(a, n, to, env), |n, to, env| to_unsigned(a, n, to, env)),
    })
}

/// Where qemu does not do what the manuals or the processor say and ours does, or where nothing is defined.
fn known(rules: &str, what: &str, from: &str, (a, b): (u128, u128), want: (u128, u32), got: (u128, u32)) -> bool {
    // Of the 80 bits.
    let size = |n: u128| (n >> 64 & 0x7FFF) as u32;
    let nan = |n: u128| size(n) == 0x7FFF && (n as u64) << 1 != 0;
    let without = |n: u128| size(n) == 0 && n as u64 != 0;
    let more = want.0 == got.0 && want.1 & !flag::INEXACT == got.1;
    // With a number that goes in under the normal ones.
    let small = |n: u128| if from == "32" { n as u32 & 0x7F80_0000 == 0 && n as u32 & 0x7F_FFFF != 0 } else { n as u64 >> 52 & 0x7FF == 0 && n as u64 & (u64::MAX >> 12) != 0 };
    if rules == "SH4_QUICK" && (small(a) || !matches!(what, "i32" | "sqrt" | "to32" | "to64") && small(b)) {
        return true;
    }
    match (rules.trim_end_matches("_QUICK"), what) {
        // A NaN whose digits do not fit in 32 bits comes out as infinity.
        ("HPPA", "to32") => want.0 & 0x7FFF_FFFF == 0x7F80_0000 && F32(got.0 as u32).is_nan() && want.1 == got.1,
        // FCMP/GT raises nothing with a NaN, nor does FTRC of 32 bits ever.
        ("SH4", "lt2") => want.0 == got.0 && want.1 == 0,
        ("SH4", "i32") => want.0 == got.0 && want.1 == 0 && from == "32",
        // Between 0 and -1 there is nothing without a sign: the sign is looked at before it is rounded.
        ("HEXAGON", "u32" | "u64") => want == (0, flag::INVALID) && got == (0, flag::INEXACT),
        // The normal numbers with exponent 0 raise underflow as if they were small, and what is rounded up to the least normal one is lost.
        // Of two NaN, SSE gives the first one, and qemu does what the 387 does. The processor itself says so in `tests/processor.rs`.
        ("X86", "sub2" | "div2") if from != "80" => want.1 == got.1,
        // It works these out with 64 bits, and raises nothing.
        ("X86", "xsin" | "xcos" | "xtan" | "xsine" | "xcosine") => true,
        // Outside of where they are defined.
        ("X86", "xpow") => size(a) >= 16383,
        ("X86", "xlogp1") => size(a) >= 16381,
        // Of two NaN that signal, the 387 gives the one with the greatest digits.
        ("X86", "xscale" | "xatan" | "xlog") if nan(a) && nan(b) => want.1 == got.1,
        // Beside a number under the normal ones it is a factor of two away.
        ("X86", "xlog") if without(b) => true,
        // The constants of the 68881 are always the nearest ones for it, and raise nothing.
        ("M68K", _) if what.starts_with("known") => want.1 == 0 && want.0.abs_diff(got.0) <= 1,
        // With a NaN it goes on working, or gives infinity.
        ("M68K", _) if what.starts_with('f') && (nan(a) || nan(b)) => true,
        // It takes the numbers with exponent 0 sometimes as the 68881 does, and sometimes as the 387.
        ("M68K", _) if what.starts_with('f') && (without(a) || without(b) || without(got.0)) => true,
        // It says inexact of what is exact.
        ("M68K", _) if what.starts_with('f') && more => true,
        // It raises invalid when the quotient is very big.
        ("M68K", "frem") => want.0 == got.0 && got.1 == 0,
        // It goes round the circle with a pi of its own, that is short: what is far away is lost, and near a zero there are fewer digits, as in a logarithm near one.
        ("M68K", "fsin" | "fcos" | "ftan") if size(a) >= 16383 + 31 => want.1 == got.1,
        ("M68K", "fsin" | "fcos" | "ftan" | "flogn" | "flog2" | "flog10") => want.1 == got.1 && want.0.abs_diff(got.0) < 1 << 10,
        ("M68K", _) => {
            let size = got.0 & !(1 << 79);
            size >> 63 == 1 && want == (got.0, got.1 | flag::UNDERFLOW) || size == 3 << 63 && want.0 & !(1 << 79) == 0
        }
        _ => false,
    }
}

fn main() {
    let name = std::env::args().nth(1).expect("RULES");
    let rules = rules(&name);
    let mut all = BTreeMap::<String, (u64, u64, u64, u64)>::new();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let words: Vec<_> = line.split(' ').collect();
        let [what, from, round, rest @ ..] = &words[..] else { panic!("{line}") };
        let [a, b, c, z, flags] = [0, 1, 2, 3, 4].map(|n| u128::from_str_radix(rest[n], 16).expect("a number"));
        let round = match *round {
            "e" => Round::Even,
            "z" => Round::Zero,
            "d" => Round::Down,
            _ => Round::Up,
        };
        let round = if name == "POWER_VECTOR" { Round::Even } else { round };
        let try_it = |a, b, as_asked| {
            let mut env = Env { round, ..Env::new(if *from == "80" && name == "X86" { Rules::X87 } else { rules }) };
            let given = (if as_asked { *what } else { "less2" }, a, b, c);
            let head = |n: u128| F80 { head: (n >> 64) as u16, digits: n as u64 };
            let own = match (*from, &name[..]) {
                ("80", "X86") => of_the_387(what, head(a), head(b), &mut env),
                ("80", _) => of_the_68881(what, head(a), head(b), &mut env),
                _ => None,
            };
            if let Some(v) = own {
                return (u128::from(v.head) << 64 | u128::from(v.digits), env.flags & flag::ALL);
            }
            let got = match *from {
                "32" => ours(given, |n| F32(n as u32), |n| n.0.into(), &mut env),
                "64" => ours(given, |n| F64(n as u64), |n| n.0.into(), &mut env),
                "80" => ours(given, |n| F80 { head: (n >> 64) as u16, digits: n as u64 }, |n| u128::from(n.head) << 64 | u128::from(n.digits), &mut env),
                _ => ours(given, F128, |n| n.0, &mut env),
            };
            // A program of MicroBlaze may not clear its flags, so they say nothing of one case.
            let has = match &name[..] {
                "MICROBLAZE" | "POWER_VECTOR" => 0,
                _ => flag::ALL,
            };
            (got.unwrap_or_else(|| panic!("{line}")), env.flags & has)
        };
        let want = (z, flags as u32);
        let mut got = try_it(a, b, true);
        if got != want && !what.starts_with(['f', 'x']) {
            // The compiler may turn round the two of a sum or a product, and choose the comparison that accepts no NaN.
            let other = match *what {
                "add2" | "mul2" => try_it(b, a, true),
                "lt2" => try_it(a, b, false),
                "eq2" => (got.0, got.1 | try_it(a, b, false).1),
                _ => got,
            };
            if other == want {
                got = other;
            }
        }
        // Those that are not exact may be a few units away.
        let place = |v: u128| (v >> 64 & 0x7FFF) << 63 | v & (u128::from(u64::MAX) >> 1);
        let exact = matches!(*what, "xdigits" | "xexponent" | "xscale" | "fgetexp" | "fgetman" | "fscale" | "fsglmul" | "fsgldiv" | "fmod" | "frem" | "fma");
        if *from == "80" && what.starts_with(['f', 'x']) && !exact && got.0 != want.0 && got.0 >> 79 == want.0 >> 79 && got.0 >> 64 & 0x7FFF != 0x7FFF && place(got.0).abs_diff(place(want.0)) <= 3 {
            got.0 = want.0;
        }
        let (did, bits, raised, its) = all.entry(format!("{what} {from}")).or_default();
        *did += 1;
        if got != want && known(&name, what, from, (a, b), want, got) {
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
        let its = if *its > 0 { format!(" ({its} more that `known` explains)") } else { String::new() };
        println!("{name} {what}: {did} cases, {bits} with other bits, {flags} with other flags{its}");
    }
    assert!(!all.is_empty(), "nothing came in");
    std::process::exit(i32::from(all.values().any(|(_, a, b, _)| a + b > 0)));
}
