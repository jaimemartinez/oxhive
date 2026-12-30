// Own
//! Reads what a processor answers (`packaging/engine/float/probe.c`) and says where ours, with the rules of that processor, is not the same.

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
        "LOONGARCH" => Rules::LOONGARCH,
        _ => panic!("no rules are called {name}"),
    }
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
        "i32" | "i64" if env.rules == Rules::ALPHA => {
            let out = to_turning(a, 64, Round::Zero, env).0 as u64;
            if env.flags & flag::INVALID != 0 && a.split().1 != F::LAST {
                env.flags = flag::INEXACT;
            }
            if what == "i32" { u128::from(out as u32) } else { out.into() }
        }
        _ => return whole(what, env, |n, to, env| to_signed(a, n, to, env), |n, to, env| to_unsigned(a, n, to, env)),
    })
}

/// Where qemu does not do what the manuals say, and ours does.
fn known(rules: &str, what: &str, from: &str, want: (u128, u32), got: (u128, u32)) -> bool {
    match (rules, what) {
        // A NaN whose digits do not fit in 32 bits comes out as infinity.
        ("HPPA", "to32") => want.0 & 0x7FFF_FFFF == 0x7F80_0000 && F32(got.0 as u32).is_nan() && want.1 == got.1,
        // FCMP/GT raises nothing with a NaN, nor does FTRC of 32 bits ever.
        ("SH4", "lt2") => want.0 == got.0 && want.1 == 0,
        ("SH4", "i32") => want.0 == got.0 && want.1 == 0 && from == "32",
        // The normal numbers with exponent 0 raise underflow as if they were small, and what is rounded up to the least normal one is lost.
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
        let try_it = |a, b, as_asked| {
            let mut env = Env { round, ..Env::new(rules) };
            let given = (if as_asked { *what } else { "less2" }, a, b, c);
            let got = match *from {
                "32" => ours(given, |n| F32(n as u32), |n| n.0.into(), &mut env),
                "64" => ours(given, |n| F64(n as u64), |n| n.0.into(), &mut env),
                "80" => ours(given, |n| F80 { head: (n >> 64) as u16, digits: n as u64 }, |n| u128::from(n.head) << 64 | u128::from(n.digits), &mut env),
                _ => ours(given, F128, |n| n.0, &mut env),
            };
            (got.unwrap_or_else(|| panic!("{line}")), env.flags & flag::ALL)
        };
        let want = (z, flags as u32);
        let mut got = try_it(a, b, true);
        if got != want {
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
        let (did, bits, raised, its) = all.entry(format!("{what} {from}")).or_default();
        *did += 1;
        if got != want && known(&name, what, from, want, got) {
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
        let its = if *its > 0 { format!(" ({its} more where qemu is wrong)") } else { String::new() };
        println!("{name} {what}: {did} cases, {bits} with other bits, {flags} with other flags{its}");
    }
    assert!(!all.is_empty(), "nothing came in");
    std::process::exit(i32::from(all.values().any(|(_, a, b, _)| a + b > 0)));
}
