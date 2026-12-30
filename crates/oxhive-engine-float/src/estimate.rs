// Public: ARM Architecture Reference Manual, FPRecipEstimate, FPRSqrtEstimate, UnsignedRecipEstimate, FPRecpX, FPRecipStepFused, FPRSqrtStepFused and FPMulX
// Public: The RISC-V Instruction Set Manual, volume 1, "V", 7-bit estimates; Power ISA, fre and frsqrte; Intel SDM volume 2, RCPPS and RSQRTPS
//! The estimates that are the first step of a division or a root, and the steps that follow. Two architectures say every bit of theirs. The others only say
//! how far they may be, and then the nearest number is as good as any.

use crate::format::{F128, Format};
use crate::ops::{Fused, convert, div, fused, sqrt_to};
use crate::parts::{Kind, Parts, choose, close, close_with, invalid, open};
use crate::rules::{Env, Round, flag};
use crate::word::{Bits, Word};

/// Nine digits that begin with 1, for the first nine of a number (its first one also 1).
type Digits = fn(u64) -> u64;

/// 1 / a, with what `digits` says of 1 / 1.xxxxxxxx.
#[inline]
fn reciprocal<F: Format>(a: F, digits: Digits, env: &mut Env) -> F {
    let (a, _) = open(a, env);
    match a.kind {
        Kind::Number => {
            // Too big, too small and so on are as in any other result.
            let p = Parts::number(a.negative, -a.exponent - 1, top::<F::Word>(digits(a.digits.right(F::Word::BITS - 9).low())));
            close(p, env)
        }
        Kind::Zero => {
            env.raise(flag::DIVIDED_BY_ZERO);
            close(Parts::of(Kind::Infinity, a.negative), env)
        }
        Kind::Infinity => close(Parts::of(Kind::Zero, a.negative), env),
        _ => {
            let p = choose([a], env);
            close(p, env)
        }
    }
}

/// 1 / sqrt(a). What `digits` is given begins with 1 if the exponent is odd, and with 01 if it is even.
#[inline]
fn reciprocal_root<F: Format>(a: F, digits: Digits, env: &mut Env) -> F {
    let (a, _) = open(a, env);
    match a.kind {
        Kind::Zero => {
            env.raise(flag::DIVIDED_BY_ZERO);
            close(Parts::of(Kind::Infinity, a.negative), env)
        }
        _ if a.is_nan() => {
            let p = choose([a], env);
            close(p, env)
        }
        _ if a.negative => {
            let p = invalid(flag::ROOT_OF_NEGATIVE, env);
            close(p, env)
        }
        Kind::Number => {
            let first = a.digits.right(F::Word::BITS - 9).low() >> (1 - (a.exponent & 1));
            close(Parts::number(false, -(a.exponent >> 1) - 1, top::<F::Word>(digits(first))), env)
        }
        _ => close(Parts::of(Kind::Zero, false), env),
    }
}

fn top<W: Word>(nine: u64) -> W {
    W::of_64(nine).left(W::BITS - 9)
}

fn arm_digits(a: u64) -> u64 {
    ((1 << 19) / (a * 2 + 1)).div_ceil(2)
}

fn arm_root_digits(a: u64) -> u64 {
    let a = if a < 256 { a * 2 + 1 } else { (a | 1) * 2 };
    // The greatest b, from 512 on, with a * b * b less than 2^28.
    let mut b = ((1u64 << 28) as f64 / a as f64).sqrt() as u64 + 1;
    while a * b * b >= 1 << 28 {
        b -= 1;
    }
    b.max(512).div_ceil(2)
}

/// FRECPE.
pub fn arm_reciprocal<F: Format>(a: F, env: &mut Env) -> F {
    reciprocal(a, arm_digits, env)
}

/// FRSQRTE.
pub fn arm_reciprocal_root<F: Format>(a: F, env: &mut Env) -> F {
    reciprocal_root(a, arm_root_digits, env)
}

/// URECPE.
pub fn arm_reciprocal_whole(a: u32) -> u32 {
    if a >> 31 == 0 { u32::MAX } else { (arm_digits(u64::from(a >> 23)) as u32) << 23 }
}

/// URSQRTE.
pub fn arm_reciprocal_root_whole(a: u32) -> u32 {
    if a >> 30 == 0 { u32::MAX } else { (arm_root_digits(u64::from(a >> 23)) as u32) << 23 }
}

/// FRECPX: a number with the exponent upside down.
pub fn arm_reciprocal_exponent<F: Format>(a: F, env: &mut Env) -> F {
    let (p, _) = open(a, env);
    if p.is_nan() {
        let p = choose([p], env);
        return close(p, env);
    }
    let (negative, exponent, _) = a.split();
    F::join(negative, if exponent == 0 { F::LAST - 1 } else { F::LAST - exponent }, F::Word::ZERO)
}

/// FRECPS (2 - a * b) and, with `root`, FRSQRTS ((3 - a * b) / 2). Infinity by zero counts as nothing.
pub fn arm_step<F: Format>(a: F, b: F, root: bool, env: &mut Env) -> F {
    // The sign of the first one changes before anything else is looked at, also in a NaN.
    let ((a, _), (b, _)) = (open(a.negated(), env), open(b, env));
    let one = F::Word::TOP;
    let added = Parts::number(false, 1, if root { one.or(one.right(1)) } else { one });
    let mut out = if matches!((a.kind, b.kind), (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero)) { added } else { fused(a, b, added, Fused::default(), env) };
    out.exponent -= i32::from(root);
    close(out, env)
}

/// FMULX: infinity by zero is 2.
pub fn arm_mul_extended<F: Format>(a: F, b: F, env: &mut Env) -> F {
    let before = env.flags;
    let ((x, _), (y, _)) = (open(a, env), open(b, env));
    if matches!((x.kind, y.kind), (Kind::Zero, Kind::Infinity) | (Kind::Infinity, Kind::Zero)) {
        return close(Parts::number(x.negative ^ y.negative, 1, F::Word::TOP), env);
    }
    env.flags = before;
    crate::ops::mul(a, b, env)
}

/// Of the numbers with eight digits, the one that is less far, in the worst case, from the reciprocals of all that begin like this.
fn riscv_digits(a: u64) -> u64 {
    let a = a >> 1;
    // 128 to 255: the middle of what begins like this is a + 1/2.
    (((1 << 17) + 2 * a + 1) / (2 * (2 * a + 1))) << 1
}

fn riscv_root_digits(a: u64) -> u64 {
    // Six digits after the first one, with an even exponent or an odd one.
    let (first, unit) = if a < 256 { ((a >> 1) as f64 / 64.0, 1.0 / 64.0) } else { ((a >> 2) as f64 / 32.0, 1.0 / 32.0) };
    let (first, last) = (first.sqrt(), (first + unit).sqrt());
    let under = (512.0 / (first + last)).floor();
    let up = (under + 1.0) * last - 256.0 < 256.0 - under * first;
    (under as u64 + u64::from(up)) << 1
}

/// VFREC7.
pub fn riscv_reciprocal<F: Format>(a: F, env: &mut Env) -> F {
    reciprocal(a, riscv_digits, env)
}

/// VFRSQRT7.
pub fn riscv_reciprocal_root<F: Format>(a: F, env: &mut Env) -> F {
    reciprocal_root(a, riscv_root_digits, env)
}

/// 1 / a rounded, for those that only say how far they may be. Neither inexact, nor too big nor too small are raised.
pub fn near_reciprocal<F: Format>(a: F, env: &mut Env) -> F {
    quietly(env, |env| div(one::<F>(), a, env))
}

/// 1 / sqrt(a), the same way.
pub fn near_reciprocal_root<F: Format>(a: F, env: &mut Env) -> F {
    let (p, _) = open(a, env);
    if p.kind == Kind::Zero {
        // Its sign stays, and so does that of infinity.
        return near_reciprocal(a, env);
    }
    quietly(env, |env| {
        let root: F128 = env.with(Round::Odd, |env| sqrt_to(a, env));
        if root.is_nan() {
            // Already chosen: only its size changes.
            return convert(root, env);
        }
        let out = env.with(Round::Odd, |env| div(one::<F128>(), root, env));
        convert(out, env)
    })
}

fn one<F: Format>() -> F {
    let mut env = Env::new(crate::rules::Rules::ARM);
    close_with(Parts::number(false, 0, F::Word::TOP), F::DIGITS + 1, &mut env)
}

fn quietly<T>(env: &mut Env, what: impl FnOnce(&mut Env) -> T) -> T {
    let before = env.flags;
    let out = what(env);
    env.flags = before | env.flags & !(flag::INEXACT | flag::OVERFLOW | flag::UNDERFLOW);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The loop of the manual, step by step.
    #[test]
    fn the_root_of_arm_is_that_of_its_manual() {
        for a in 128..512u64 {
            let x = if a < 256 { a * 2 + 1 } else { ((a >> 1 << 1) + 1) * 2 };
            let mut b = 512;
            while x * (b + 1) * (b + 1) < 1 << 28 {
                b += 1;
            }
            assert_eq!(arm_root_digits(a), b.div_ceil(2), "{a}");
        }
    }

    #[test]
    fn the_tables_begin_and_end_as_they_should() {
        let seven = |of: u64| of >> 1 & 127;
        assert_eq!([0, 1, 2, 3, 4, 5, 6, 7].map(|n| seven(riscv_digits((128 + n) << 1))), [127, 125, 123, 121, 119, 117, 116, 114]);
        for a in 256..512 {
            assert!((256..512).contains(&riscv_digits(a)) && (256..512).contains(&arm_digits(a)));
        }
        for a in 128..512 {
            assert!((256..512).contains(&riscv_root_digits(a)) && (256..512).contains(&arm_root_digits(a)));
        }
    }
}
