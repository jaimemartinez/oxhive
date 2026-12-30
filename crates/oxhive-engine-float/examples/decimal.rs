// Own
//! Does what `packaging/engine/float/try_decimal.py` asks, a line for each: OPERATION WIDTH WAY A B, and answers RESULT FLAGS. All but the first two are hexadecimal.

use oxhive_engine_float::decimal::*;
use oxhive_engine_float::{Env, Rules, flag};
use std::io::{BufRead, Write};

const WAYS: [Way; 8] = [Way::Even, Way::Zero, Way::Up, Way::Down, Way::HalfAway, Way::HalfZero, Way::Away, Way::Shorter];

fn ours<D: Decimal>(what: &str, way: Way, a: u128, b: u128, env: &mut Env) -> u128 {
    let (a, b) = (D::of_bits(a), D::of_bits(b));
    match what {
        "add" => add(a, b, way, env).bits(),
        "sub" => sub(a, b, way, env).bits(),
        "mul" => mul(a, b, way, env).bits(),
        "div" => div(a, b, way, env).bits(),
        "like" => like(a, b, way, env).bits(),
        "whole" => round_to_whole(a, way, true, env).bits(),
        "to32" => convert::<D, D32>(a, way, env).bits(),
        "to64" => convert::<D, D64>(a, way, env).bits(),
        "to128" => convert::<D, D128>(a, way, env).bits(),
        "compare" => compare(a, b, true, env).map_or(3, |o| (o as i8 + 1) as u128),
        "digits" => with_digits(a, b.bits() as u32, way, env).bits(),
        "int" => to_signed(a, 64, way, env) as u64 as u128,
        "ofint" => of_signed::<D>(a.bits() as u64 as i64 as i128, way, env).bits(),
        _ => panic!("nothing is called {what}"),
    }
}

fn main() {
    let mut out = std::io::BufWriter::new(std::io::stdout().lock());
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        let words: Vec<_> = line.split(' ').collect();
        let [way, a, b] = [2, 3, 4].map(|n| u128::from_str_radix(words[n], 16).expect("a number"));
        let (way, mut env) = (WAYS[way as usize], Env::new(Rules::POWER));
        let got = match words[1] {
            "32" => ours::<D32>(words[0], way, a, b, &mut env),
            "64" => ours::<D64>(words[0], way, a, b, &mut env),
            _ => ours::<D128>(words[0], way, a, b, &mut env),
        };
        writeln!(out, "{got:x} {:x}", env.flags & flag::ALL).unwrap();
    }
}
