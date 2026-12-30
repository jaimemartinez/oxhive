// Own
//! How long one operation takes, in nanoseconds: `speed`. `packaging/engine/float/speed.sh` puts the same loop, run by qemu-user, beside it.
//! Each number goes into the next operation, so what is measured is how long one takes, and not how many go at once.

use oxhive_engine_float::curve::x87;
use oxhive_engine_float::*;
use std::cmp::Ordering;
use std::hint::black_box;
use std::time::Instant;

const TURNS: u32 = 4_000_000;

/// Numbers between 1 and 2 that go round, so that nothing is known beforehand.
fn numbers() -> [f64; 1024] {
    let mut seed = 1u64;
    std::array::from_fn(|_| {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        f64::from_bits(seed >> 12 | 0x3FF << 52)
    })
}

fn time<F: Copy>(name: &str, rules: Rules, round: Round, clean: bool, all: &[F; 1024], what: impl Fn(F, F, F, &mut Env) -> F) {
    let mut env = Env { round, ..Env::new(black_box(rules)) };
    let mut a = all[0];
    let from = Instant::now();
    for n in 0..TURNS as usize {
        if clean {
            env.flags = 0;
        }
        // Back near one at each turn, but only after waiting for the result.
        a = what(a, all[n & 1023], all[(n + 1) & 1023], &mut env);
    }
    let each = from.elapsed().as_secs_f64() * 1e9 / f64::from(TURNS);
    black_box((a, env));
    println!("{name} {each:.2}");
}

macro_rules! all {
    ($name:literal, $all:expr, $rules:expr, $round:expr, $clean:expr) => {
        let all = $all;
        // Each pair of operations comes back to where it was.
        time(concat!("add", $name), $rules, $round, $clean, &all, |a, b, c, e| sub(add(a, b, e), c, e));
        time(concat!("mul", $name), $rules, $round, $clean, &all, |a, b, _, e| div(mul(a, b, e), b, e));
        time(concat!("sqrt", $name), $rules, $round, $clean, &all, |a, b, _, e| sqrt(mul(a, b, e), e));
        time(concat!("div", $name), $rules, $round, $clean, &all, |a, b, c, e| div(b, add(a, c, e), e));
        time(concat!("less", $name), $rules, $round, $clean, &all, |a, b, c, e| if compare(a, b, false, e) == Some(Ordering::Less) { c } else { b });
        time(concat!("whole", $name), $rules, $round, $clean, &all, |a, b, _, e| {
            let n = to_signed(a, 64, To::new(Round::Zero), e);
            let n = of_signed(n, 0, e);
            sub(b, n, e)
        });
        time(concat!("fma", $name), $rules, $round, $clean, &all, |a, b, c, e| sub(mul_add(c, b, a, e), mul(c, b, e), e));
    };
}

fn main() {
    let n = numbers();
    let mut env = Env::new(Rules::ARM);
    all!("32", n.map(|n| F32((n as f32).to_bits())), Rules::ARM, Round::Even, false);
    all!("64", n.map(|n| F64(n.to_bits())), Rules::ARM, Round::Even, false);
    all!("64-clean", n.map(|n| F64(n.to_bits())), Rules::ARM, Round::Even, true);
    all!("64-up", n.map(|n| F64(n.to_bits())), Rules::ARM, Round::Up, false);
    let doubles = n.map(|n| F64(n.to_bits()));
    time("narrow64", Rules::ARM, Round::Even, false, &doubles, |a, b, c, e| {
        let n: F32 = convert(add(a, b, e), e);
        sub(convert(n, e), c, e)
    });
    let curves = n.map(|n| convert::<F64, F80>(F64(n.to_bits()), &mut env));
    let one = F80 { head: 16383, digits: 1 << 63 };
    // Each of these comes back near one by itself, or is brought there.
    time("fsin", Rules::X87, Round::Even, false, &curves, |a, b, _, e| add(x87::sine(a, e).unwrap(), b, e));
    time("fpatan", Rules::X87, Round::Even, false, &curves, |a, b, _, e| x87::angle(b, a, e));
    time("fyl2x", Rules::X87, Round::Even, false, &curves, |a, b, _, e| add(b, x87::times_log2(one, F80 { head: a.head & 0x7FFF, ..a }, e), e));
    time("f2xm1", Rules::X87, Round::Even, false, &curves, |a, b, _, e| x87::power_less_one(div(one, add(a, b, e), e), e));
    all!("80", n.map(|n| convert::<F64, F80>(F64(n.to_bits()), &mut env)), Rules::X87, Round::Even, false);
    all!("128", n.map(|n| convert::<F64, F128>(F64(n.to_bits()), &mut env)), Rules::ARM, Round::Even, false);
}
