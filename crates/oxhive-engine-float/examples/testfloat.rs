// Own
//! Our functions as Berkeley TestFloat calls them, from C.
//! `unsafe`: what it passes are the places of its numbers. It is only in this example, and never in the engine.

use oxhive_engine_float::*;
use std::cell::Cell;
use std::cmp::Ordering;

thread_local! {
    static ENV: Cell<Env> = const { Cell::new(Env::new(Rules::SSE)) };
}

const ROUNDS: [Round; 7] = [Round::Even, Round::Zero, Round::Down, Round::Up, Round::Away, Round::OddInfinite, Round::Odd];

/// `kind`: whose rules. `round`: the numbers of SoftFloat. `after`: smallness is seen after rounding. `digits`: 80, 64 or 32.
#[unsafe(no_mangle)]
pub extern "C" fn ours_begin(kind: u32, round: u32, after: u32, digits: u32) {
    // SoftFloat gives its own NaN for infinity by zero, whatever is added.
    let rules = Rules { infinity_by_zero: InfinityByZero::Default, ..[Rules::SSE, Rules::X87, Rules::ARM, Rules { only_that_nan: true, ..Rules::ARM }, Rules::RISCV][kind as usize] };
    let digits_80 = match digits {
        64 => Digits80::As64,
        32 => Digits80::As32,
        _ => Digits80::All,
    };
    let rules = Rules { tiny: if after != 0 { Tiny::After } else { Tiny::Before }, digits_80, ..rules };
    ENV.set(Env { round: ROUNDS[round as usize], ..Env::new(rules) });
}

/// The flags, with the numbers of SoftFloat. They begin again.
#[unsafe(no_mangle)]
pub extern "C" fn ours_flags() -> u32 {
    let mut env = ENV.get();
    let was = std::mem::take(&mut env.flags);
    ENV.set(env);
    [flag::INEXACT, flag::UNDERFLOW, flag::OVERFLOW, flag::DIVIDED_BY_ZERO, flag::INVALID].iter().enumerate().map(|(n, f)| u32::from(was & f != 0) << n).sum()
}

/// # Safety
/// `a`, `b`, `c` and `z` are of the formats that `from` and `to` say, or are not used by `what`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ours(what: u32, from: u32, to: u32, a: *const u8, b: *const u8, c: *const u8, z: *mut u8, round: u32, exact: u32) -> u64 {
    let mut env = ENV.get();
    if from == 80 && env.rules.pick == Pick::First {
        // SoftFloat does it as the 387 also when the rest is as SSE.
        env.rules.pick = Pick::Greatest;
    }
    let given = To { exact: exact != 0, ..To::new(ROUNDS[round as usize]) };
    macro_rules! with {
        ($n:expr, $t:ident, $do:expr) => {
            match $n {
                16 => { type $t = F16; $do }
                17 => { type $t = Bf16; $do }
                32 => { type $t = F32; $do }
                64 => { type $t = F64; $do }
                80 => { type $t = F80; $do }
                _ => { type $t = F128; $do }
            }
        };
    }
    // SAFETY: the caller says so.
    let out = unsafe {
        with!(from, F, {
            let get = |p: *const u8| p.cast::<F>().read_unaligned();
            let put = |v: F| z.cast::<F>().write_unaligned(v);
            let env = &mut env;
            match what {
                0 => put(add(get(a), get(b), env)),
                1 => put(sub(get(a), get(b), env)),
                2 => put(mul(get(a), get(b), env)),
                3 => put(div(get(a), get(b), env)),
                4 => put(rem(get(a), get(b), true, env).0),
                5 => put(sqrt(get(a), env)),
                6 => put(mul_add(get(a), get(b), get(c), env)),
                7 => put(round_to_whole(get(a), given.round, given.exact, env)),
                8 => with!(to, T, z.cast::<T>().write_unaligned(convert(get(a), env))),
                _ => {}
            }
            match what {
                10 => u64::from(compare(get(a), get(b), true, env) == Some(Ordering::Equal)),
                11 => u64::from(compare(get(a), get(b), false, env).is_some_and(|o| o != Ordering::Greater)),
                12 => u64::from(compare(get(a), get(b), false, env) == Some(Ordering::Less)),
                13 => u64::from(compare(get(a), get(b), false, env) == Some(Ordering::Equal)),
                14 => u64::from(compare(get(a), get(b), true, env).is_some_and(|o| o != Ordering::Greater)),
                15 => u64::from(compare(get(a), get(b), true, env) == Some(Ordering::Less)),
                20 => to_unsigned(get(a), to, given, env) as u64,
                21 => to_signed(get(a), to, given, env) as u64,
                _ => 0,
            }
        })
    };
    env.rules = ENV.get().rules;
    ENV.set(env);
    out
}

/// From a whole number.
/// # Safety
/// `z` is of the format that `to` says.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn ours_from(signed: u32, from: u64, to: u32, z: *mut u8) {
    let mut env = ENV.get();
    macro_rules! put {
        ($t:ty) => {{
            let v: $t = if signed != 0 { of_signed(i128::from(from as i64), 0, &mut env) } else { of_unsigned(u128::from(from), 0, &mut env) };
            // SAFETY: the caller says so.
            unsafe { z.cast::<$t>().write_unaligned(v) }
        }};
    }
    match to {
        16 => put!(F16),
        17 => put!(Bf16),
        32 => put!(F32),
        64 => put!(F64),
        80 => put!(F80),
        _ => put!(F128),
    }
    ENV.set(env);
}
