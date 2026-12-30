// Public: Intel SDM volumes 1 and 2; ARM Architecture Reference Manual
//! The processor of this node does the same operation and says its flags: ours, with its rules, has to give the same bits, also in a NaN, and the same flags.
//! `unsafe`: its instructions are written here one by one, and it is told how to round and what to do with small numbers. It is only in this test.
#![cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]

mod model;

use model::Known;
use model::cases::{Chance, few};
use oxhive_engine_float::*;

/// Three numbers and a way of working: what comes out, and the flags.
type Real = fn([u128; 3], u32) -> (u128, u32);
type Ours = fn([u128; 3], &mut Env) -> u128;

/// `n` rounds of each operation in each way. `flags`: those that this processor has.
fn judge<F: Known>(ways: &[(u32, Env)], all: &[(&str, Real, Ours)], flags: u32) {
    let numbers = few::<F>();
    std::thread::scope(|s| {
        for part in all.chunks(all.len().div_ceil(4)) {
            let numbers = &numbers;
            s.spawn(move || {
                for (name, real, ours) in part {
                    let (mut chance, mut wrong, mut did) = (Chance(21), 0, 0u64);
                    for n in 0..400_000 {
                        let mut one = |n: usize| if n < numbers.len() { numbers[n] } else { chance.number::<F>() };
                        let side = numbers.len();
                        let given = if n < side * side { [one(n / side), one(n % side), one(n * 7 % 89)] } else { [one(side), one(side), one(side)] }.map(Known::bits);
                        for (control, way) in ways {
                            let mut env = *way;
                            let (got, want) = (ours(given, &mut env), real(given, *control));
                            did += 1;
                            if (got, env.flags & flags) != want {
                                wrong += 1;
                                if wrong <= 4 {
                                    println!("{name} {} {given:x?} {:?} {:?} {:?}: ours {got:x} with {:#x}, and the processor {:x} with {:#x}", F::NAME, way.round, way.rules.small_in, way.rules.small_out, env.flags & flags, want.0, want.1);
                                }
                            }
                        }
                    }
                    println!("{name} {}: {did} cases, {wrong} wrong", F::NAME);
                    assert_eq!(wrong, 0, "{name} {}", F::NAME);
                }
            });
        }
    });
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::*;
    use oxhive_engine_float::curve::x87;
    use std::arch::asm;
    use std::cmp::Ordering;

    const FLAGS: u32 = flag::ALL | flag::SMALL_IN;

    /// The six flags that both the 387 and SSE have, in ours.
    fn said(status: u32) -> u32 {
        [flag::INVALID, flag::SMALL_IN, flag::DIVIDED_BY_ZERO, flag::OVERFLOW, flag::UNDERFLOW, flag::INEXACT].iter().enumerate().map(|(n, f)| if status >> n & 1 != 0 { *f } else { 0 }).sum()
    }

    fn ways() -> Vec<(u32, Env)> {
        let mut out = vec![];
        for (n, round) in [Round::Even, Round::Down, Round::Up, Round::Zero].into_iter().enumerate() {
            for (bits, rules) in [(0, Rules::SSE), (1 << 15 | 1 << 6, Rules::SSE_QUICK), (1 << 6, Rules { small_in: Small::Zero, ..Rules::SSE }), (1 << 15, Rules { small_out: SmallOut::Seen, ..Rules::SSE })] {
                out.push((0x1F80 | (n as u32) << 13 | bits, Env { round, ..Env::new(rules) }));
            }
        }
        out
    }

    macro_rules! sse {
        ($line:expr, $f:ident, $n:expr, $c:expr) => {{
            let (mut control, normal) = ($c, 0x1F80u32);
            let mut a = $f::from_bits($n[0] as _);
            // SAFETY: it only touches these registers, and leaves the control as Rust wants it.
            unsafe {
                asm!("ldmxcsr [{c}]", $line, "stmxcsr [{c}]", "ldmxcsr [{n}]", c = in(reg) &mut control, n = in(reg) &normal, a = inout(xmm_reg) a, b = in(xmm_reg) $f::from_bits($n[1] as _), d = in(xmm_reg) $f::from_bits($n[2] as _), options(nostack));
            }
            (a.to_bits(), control)
        }};
    }
    macro_rules! sse_to {
        ($line:expr, $f:ident, $kind:ty, $n:expr, $c:expr) => {{
            let (mut control, normal, mut out) = ($c, 0x1F80u32, 0u64);
            // SAFETY: as above.
            unsafe {
                asm!("ldmxcsr [{c}]", $line, "stmxcsr [{c}]", "ldmxcsr [{n}]", c = in(reg) &mut control, n = in(reg) &normal, a = in(xmm_reg) $f::from_bits($n[0] as _), b = inout(xmm_reg) $f::from_bits($n[1] as _) => _, o = inout(reg) out, out("rax") _, options(nostack));
            }
            (u128::from(out as $kind), said(control))
        }};
    }
    macro_rules! real {
        ($line:expr, $f:ident, $bits:ident) => {
            |n, c| {
                let (out, control) = sse!($line, $f, n, c);
                (u128::from(out as $bits), said(control))
            }
        };
    }
    macro_rules! ours {
        ($t:ident, $do:expr) => {
            |n, env| {
                let what: fn($t, $t, $t, &mut Env) -> _ = $do;
                what($t::of(n[0]), $t::of(n[1]), $t::of(n[2]), env).bits()
            }
        };
    }

    /// Of a comparison: ZF, PF and CF.
    fn compared(o: Option<Ordering>) -> u128 {
        match o {
            Some(Ordering::Greater) => 0,
            Some(Ordering::Less) => 1,
            Some(Ordering::Equal) => 0x40,
            None => 0x45,
        }
    }

    macro_rules! scalar {
        ($test:ident, $t:ident, $f:ident, $bits:ident, $s:literal, $other:ident, $other_bits:ident, $to_other:literal) => {
            #[test]
            fn $test() {
                judge::<$t>(&ways(), &[
                    ("add", real!(concat!("adds", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| add(a, b, e))),
                    ("sub", real!(concat!("subs", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| sub(a, b, e))),
                    ("mul", real!(concat!("muls", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| mul(a, b, e))),
                    ("div", real!(concat!("divs", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| div(a, b, e))),
                    ("sqrt", real!(concat!("sqrts", $s, " {a}, {a} /* {b} {d} */"), $f, $bits), ours!($t, |a, _, _, e| sqrt(a, e))),
                    ("min", real!(concat!("mins", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| extreme(a, b, false, false, Extreme::Second, e))),
                    ("max", real!(concat!("maxs", $s, " {a}, {b} /* {d} */"), $f, $bits), ours!($t, |a, b, _, e| extreme(a, b, true, false, Extreme::Second, e))),
                    ("convert", |n, c| sse_to!(concat!($to_other, " {b}, {a}\nmovq {o}, {b}"), $f, $other_bits, n, c), ours!($t, |a, _, _, e| convert::<_, $other>(a, e))),
                    ("to i32", |n, c| sse_to!(concat!("cvts", $s, "2si {o:e}, {a} /* {b} */"), $f, u32, n, c), |n, e| u128::from(to_signed($t::of(n[0]), 32, To::new(e.round), e) as u32)),
                    ("to i64", |n, c| sse_to!(concat!("cvts", $s, "2si {o}, {a} /* {b} */"), $f, u64, n, c), |n, e| u128::from(to_signed($t::of(n[0]), 64, To::new(e.round), e) as u64)),
                    ("to i32, cut", |n, c| sse_to!(concat!("cvtts", $s, "2si {o:e}, {a} /* {b} */"), $f, u32, n, c), |n, e| u128::from(to_signed($t::of(n[0]), 32, To::new(Round::Zero), e) as u32)),
                    ("compare", |n, c| sse_to!(concat!("comis", $s, " {a}, {b}\nlahf\nmovzx eax, ah\nmov {o:e}, eax\nand {o:e}, 0x45"), $f, u32, n, c), |n, e| compared(compare($t::of(n[0]), $t::of(n[1]), false, e))),
                    ("compare, quiet", |n, c| sse_to!(concat!("ucomis", $s, " {a}, {b}\nlahf\nmovzx eax, ah\nmov {o:e}, eax\nand {o:e}, 0x45"), $f, u32, n, c), |n, e| compared(compare($t::of(n[0]), $t::of(n[1]), true, e))),
                ], FLAGS);
                if std::arch::is_x86_feature_detected!("f16c") && $t::WIDTH == 32 {
                    // Its results of 16 bits are never made zero, and DE is as always. The other way it has neither of both.
                    judge::<F32>(&ways(), &[("vcvtps2ph", |n, c| sse_to!("vcvtps2ph {b}, {a}, 4\nmovd {o:e}, {b}\nmovzx {o:e}, {o:x}", f32, u16, n, c), |n, e| {
                        e.rules.small_out = SmallOut::Keep;
                        convert::<_, F16>(F32::of(n[0]), e).bits()
                    })], FLAGS);
                    judge::<F16>(&ways(), &[("vcvtph2ps", |n, c| sse_to!("vcvtph2ps {b}, {a}\nmovd {o:e}, {b}", f32, u32, n, c), |n, e| {
                        e.rules.small_in = Small::Keep;
                        let out = convert::<_, F32>(F16::of(n[0]), e).bits();
                        e.flags &= !flag::SMALL_IN;
                        out
                    })], FLAGS);
                }
                if std::arch::is_x86_feature_detected!("sse4.1") {
                    judge::<$t>(&ways(), &[
                        ("round", real!(concat!("rounds", $s, " {a}, {a}, 4 /* {b} {d} */"), $f, $bits), ours!($t, |a, _, _, e| round_to_whole(a, e.round, true, e))),
                        ("round, not exact", real!(concat!("rounds", $s, " {a}, {a}, 9 /* {b} {d} */"), $f, $bits), ours!($t, |a, _, _, e| round_to_whole(a, Round::Down, false, e))),
                    ], FLAGS);
                }
                if std::arch::is_x86_feature_detected!("fma") {
                    // The second one by the third one, plus the first one; and so on.
                    judge::<$t>(&ways(), &[
                        ("fmadd213", real!(concat!("vfmadd213s", $s, " {a}, {b}, {d}"), $f, $bits), ours!($t, |a, b, c, e| mul_add(b, a, c, e))),
                        ("fmsub213", real!(concat!("vfmsub213s", $s, " {a}, {b}, {d}"), $f, $bits), ours!($t, |a, b, c, e| mul_add_with(b, a, c, Fused { less_added: true, ..Fused::default() }, e))),
                        ("fnmadd213", real!(concat!("vfnmadd213s", $s, " {a}, {b}, {d}"), $f, $bits), ours!($t, |a, b, c, e| mul_add_with(b, a, c, Fused { less_product: true, ..Fused::default() }, e))),
                    ], FLAGS);
                }
            }
        };
    }
    scalar!(sse_of_32_bits, F32, f32, u32, "s", F64, u64, "cvtss2sd");
    scalar!(sse_of_64_bits, F64, f64, u64, "d", F32, u32, "cvtsd2ss");

    /// The 387: the numbers in memory, the control word before and the status after.
    macro_rules! x87 {
        ($line:expr, $n:expr, $c:expr) => {{
            let given = $n.map(F80::of);
            let (mut control, mut out) = ($c as u16, [0u8; 16]);
            let mut status: u16;
            // SAFETY: it reads and writes only these places, and leaves the 387 as a new one.
            unsafe {
                asm!("fninit", "fldcw word ptr [{c}]", "fld tbyte ptr [{b}]", "fld tbyte ptr [{a}]", $line, "fnstsw ax", "fninit",
                    c = in(reg) &mut control, a = in(reg) &given[0], b = in(reg) &given[1], o = in(reg) &mut out, out("ax") status,
                    out("st(0)") _, out("st(1)") _, out("st(2)") _, out("st(3)") _, out("st(4)") _, out("st(5)") _, out("st(6)") _, out("st(7)") _, options(nostack));
            }
            (u128::from_le_bytes(out), said(u32::from(status)))
        }};
    }
    macro_rules! x87_real {
        ($line:expr) => {
            |n, c| x87!($line, n, c)
        };
    }

    /// FPREM and FPREM1 leave the last three digits of the quotient in C0, C3 and C1 of the status, that is here after the number: FSTP changes C1.
    fn quotient(out: u128) -> u128 {
        let digit = |n: u32| out >> (80 + n) & 1;
        out & ((1 << 80) - 1) | digit(8) << 82 | digit(14) << 81 | digit(9) << 80
    }
    fn whole_remainder(n: [u128; 3], near: bool, env: &mut Env) -> u128 {
        let (out, times) = rem(F80::of(n[0]), F80::of(n[1]), near, env);
        out.bits() | u128::from(times & 7) << 80
    }

    /// C1 goes here as the digit after the number: it is read before an FSTP of 80 bits, which takes it away.
    fn further((out, flags): (u128, u32)) -> (u128, u32) {
        (out & ((1 << 80) - 1) | (out >> (96 + 9) & 1) << 80, flags)
    }

    #[test]
    fn whether_the_387_rounds_further_from_zero() {
        let mut ways = vec![];
        for (n, round) in [Round::Even, Round::Down, Round::Up, Round::Zero].into_iter().enumerate() {
            for (digits, digits_80) in [(0, Digits80::As32), (2, Digits80::As64), (3, Digits80::All)] {
                ways.push((0x3F | digits << 8 | (n as u32) << 10, Env { round, ..Env::new(Rules { digits_80, ..Rules::X87 }) }));
            }
        }
        macro_rules! real {
            ($line:expr) => {
                |n, c| further(x87!(concat!($line, "\nfnstsw word ptr [{o} + 12]\nfstp tbyte ptr [{o}]"), n, c))
            };
        }
        macro_rules! stored {
            ($line:expr) => {
                |n, c| further(x87!(concat!($line, "\nfnstsw word ptr [{o} + 12]"), n, c))
            };
        }
        macro_rules! with {
            ($do:expr) => {
                |n, e| {
                    let what: fn(F80, F80, &mut Env) -> u128 = $do;
                    let out = what(F80::of(n[0]), F80::of(n[1]), e);
                    out | u128::from(e.flags & flag::GREW != 0) << 80
                }
            };
        }
        judge::<F80>(&ways, &[
            ("fadd, C1", real!("faddp"), with!(|a, b, e| add(a, b, e).bits())),
            ("fsub, C1", real!("fsub st(0), st(1)"), with!(|a, b, e| sub(a, b, e).bits())),
            ("fmul, C1", real!("fmulp"), with!(|a, b, e| mul(a, b, e).bits())),
            ("fdiv, C1", real!("fdiv st(0), st(1)"), with!(|a, b, e| div(a, b, e).bits())),
            ("fsqrt, C1", real!("fsqrt"), with!(|a, _, e| sqrt(a, e).bits())),
            ("frndint, C1", real!("frndint"), with!(|a, _, e| round_to_whole(a, e.round, true, e).bits())),
            ("fst to 32, C1", stored!("fstp dword ptr [{o}]"), with!(|a, _, e| convert::<_, F32>(a, e).bits())),
            ("fst to 64, C1", stored!("fstp qword ptr [{o}]"), with!(|a, _, e| convert::<_, F64>(a, e).bits())),
            ("fist to 16, C1", stored!("fistp word ptr [{o}]"), with!(|a, _, e| u128::from(to_signed(a, 16, To::new(e.round), e) as u16))),
            ("fist to 32, C1", stored!("fistp dword ptr [{o}]"), with!(|a, _, e| u128::from(to_signed(a, 32, To::new(e.round), e) as u32))),
            ("fist to 64, C1", stored!("fistp qword ptr [{o}]"), with!(|a, _, e| u128::from(to_signed(a, 64, To::new(e.round), e) as u64))),
        ], FLAGS);
    }

    #[test]
    fn the_387() {
        let mut ways = vec![];
        for (n, round) in [Round::Even, Round::Down, Round::Up, Round::Zero].into_iter().enumerate() {
            for (digits, digits_80) in [(0, Digits80::As32), (2, Digits80::As64), (3, Digits80::All)] {
                ways.push((0x3F | digits << 8 | (n as u32) << 10, Env { round, ..Env::new(Rules { digits_80, ..Rules::X87 }) }));
            }
        }
        judge::<F80>(&ways, &[
            ("fadd", x87_real!("faddp\nfstp tbyte ptr [{o}]"), ours!(F80, |a, b, _, e| add(a, b, e))),
            ("fsub", x87_real!("fsub st(0), st(1)\nfstp tbyte ptr [{o}]"), ours!(F80, |a, b, _, e| sub(a, b, e))),
            ("fmul", x87_real!("fmulp\nfstp tbyte ptr [{o}]"), ours!(F80, |a, b, _, e| mul(a, b, e))),
            ("fdiv", x87_real!("fdiv st(0), st(1)\nfstp tbyte ptr [{o}]"), ours!(F80, |a, b, _, e| div(a, b, e))),
            ("fsqrt", x87_real!("fsqrt\nfstp tbyte ptr [{o}]"), ours!(F80, |a, _, _, e| sqrt(a, e))),
            ("frndint", x87_real!("frndint\nfstp tbyte ptr [{o}]"), ours!(F80, |a, _, _, e| round_to_whole(a, e.round, true, e))),
            ("fst to 32", x87_real!("fstp dword ptr [{o}]"), ours!(F80, |a, _, _, e| convert::<_, F32>(a, e))),
            ("fst to 64", x87_real!("fstp qword ptr [{o}]"), ours!(F80, |a, _, _, e| convert::<_, F64>(a, e))),
            ("fist to 16", x87_real!("fistp word ptr [{o}]"), |n, e| u128::from(to_signed(F80::of(n[0]), 16, To::new(e.round), e) as u16)),
            ("fist to 32", x87_real!("fistp dword ptr [{o}]"), |n, e| u128::from(to_signed(F80::of(n[0]), 32, To::new(e.round), e) as u32)),
            ("fist to 64", x87_real!("fistp qword ptr [{o}]"), |n, e| u128::from(to_signed(F80::of(n[0]), 64, To::new(e.round), e) as u64)),
            ("fprem1", |n, c| {
                let (out, flags) = x87!("22:\nfprem1\nfnstsw ax\ntest ax, 0x400\njnz 22b\nmov word ptr [{o} + 10], ax\nfstp tbyte ptr [{o}]", n, c);
                (if flags & flag::INVALID != 0 { out & ((1 << 80) - 1) } else { quotient(out) }, flags)
            }, |n, e| whole_remainder(n, true, e)),
            ("fprem", |n, c| {
                let (out, flags) = x87!("22:\nfprem\nfnstsw ax\ntest ax, 0x400\njnz 22b\nmov word ptr [{o} + 10], ax\nfstp tbyte ptr [{o}]", n, c);
                (if flags & flag::INVALID != 0 { out & ((1 << 80) - 1) } else { quotient(out) }, flags)
            }, |n, e| whole_remainder(n, false, e)),
            ("fcom", x87_real!("fcom st(1)\nfnstsw word ptr [{o}]\nand word ptr [{o}], 0x4500\nshr word ptr [{o}], 8"), |n, e| compared(compare(F80::of(n[0]), F80::of(n[1]), false, e))),
            ("fucom", x87_real!("fucom st(1)\nfnstsw word ptr [{o}]\nand word ptr [{o}], 0x4500\nshr word ptr [{o}], 8"), |n, e| compared(compare(F80::of(n[0]), F80::of(n[1]), true, e))),
        ], FLAGS);
        // Patterns that nobody writes since the 387: the first digit is put or taken away.
        for n in 0..200_000u128 {
            let mut chance = Chance(n as u64);
            let (a, b) = (chance.number::<F80>().bits() ^ 1 << 63, chance.number::<F80>().bits() ^ (n & 1) << 63);
            for (control, way) in &ways {
                let mut env = *way;
                let (out, flags) = x87!("faddp\nfstp tbyte ptr [{o}]", [a, b, 0], *control);
                let got = add(F80::of(a), F80::of(b), &mut env).bits();
                assert!((got, env.flags & FLAGS) == (out, flags), "fadd {a:x} {b:x}: ours {got:x} with {:#x}, and the processor {out:x} with {flags:#x}", env.flags & FLAGS);
            }
        }
    }

    /// Those that are not exact. The flags and all that is not an everyday number have to be the same. The digits may be one unit away, that is what Intel
    /// promises of its own, or a little more in another rounding: how many are is written down.
    #[test]
    fn the_curves_of_the_387() {
        type Curve = fn(F80, F80, &mut Env) -> Option<F80>;
        println!("{}", std::fs::read_to_string("/proc/cpuinfo").unwrap_or_default().lines().find(|l| l.starts_with("model name")).unwrap_or_default());
        // What each one takes, from where to where it is defined, and how many units away it may be.
        let all: [(&str, Real, Curve, i32, i32); 10] = [
            ("fsin", x87_real!("fsin\nfstp tbyte ptr [{o}]"), |a, _, e| x87::sine(a, e), -16500, 62),
            ("fcos", x87_real!("fcos\nfstp tbyte ptr [{o}]"), |a, _, e| x87::cosine(a, e), -16500, 62),
            ("fsincos, the sine", x87_real!("fsincos\nfstp st(0)\nfstp tbyte ptr [{o}]"), |a, _, e| x87::both(a, e).map(|b| b.0), -16500, 62),
            ("fsincos, the cosine", x87_real!("fsincos\nfstp tbyte ptr [{o}]"), |a, _, e| x87::both(a, e).map(|b| b.1), -16500, 62),
            ("fptan", x87_real!("fptan\nfstp st(0)\nfstp tbyte ptr [{o}]"), |a, _, e| x87::tangent(a, e), -16500, 62),
            ("fpatan", x87_real!("fxch\nfpatan\nfstp tbyte ptr [{o}]"), |a, b, e| Some(x87::angle(a, b, e)), -16500, 16500),
            ("f2xm1", x87_real!("f2xm1\nfstp tbyte ptr [{o}]"), |a, _, e| Some(x87::power_less_one(a, e)), -16500, -1),
            ("fyl2x", x87_real!("fyl2x\nfstp tbyte ptr [{o}]"), |a, b, e| Some(x87::times_log2(b, a, e)), -16500, 16500),
            ("fyl2xp1", x87_real!("fyl2xp1\nfstp tbyte ptr [{o}]"), |a, b, e| Some(x87::times_log2_of_more(b, a, e)), -16500, -3),
            ("fscale", x87_real!("fscale\nfstp tbyte ptr [{o}]"), |a, b, e| Some(x87::scale(a, b, e)), -16500, 16500),
        ];
        let few = few::<F80>();
        let mut bad = 0;
        for (name, real, ours, least, last) in all {
            let mut chance = Chance(31);
            let (mut wrong, mut away, mut did, mut said_more) = (0u64, [0u64; 4], 0u64, 0u64);
            for n in 0..150_000 {
                let mut one = |least: i32, last: i32| {
                    if n % 2 == 0 {
                        return few[chance.of(few.len())];
                    }
                    let (from, to) = if n % 8 == 1 { (least, last) } else { (least.max(-70), last.min(70)) };
                    let e = from + chance.of((to - from + 1) as usize) as i32 + 16383;
                    let digits = chance.next();
                    if e <= 0 { F80 { head: 0, digits: digits >> 1 >> (-e).min(60) } } else { F80 { head: e as u16 | (digits as u16 & 1) << 15, digits: digits | 1 << 63 } }
                };
                let (a, b) = (one(least, last), one(-16500, 16500));
                let size = i32::from(a.head & 0x7FFF) - 16383;
                // Where it is not defined any answer is good.
                if size > last && size < 16384 && !matches!(name, "fsin" | "fcos" | "fptan") && !(name == "f2xm1" && a.digits == 1 << 63 && size == 0) {
                    continue;
                }
                let control = 0x33F | (n as u32 / 16 % 4) << 10;
                let way = Env { round: [Round::Even, Round::Down, Round::Up, Round::Zero][n / 16 % 4], ..Env::new(Rules::X87) };
                let mut env = way;
                // Too big: it stays as it was, and FSINCOS and FPTAN put nothing after it.
                let Some(got) = ours(a, b, &mut env) else {
                    if name == "fsin" || name == "fcos" {
                        assert!(real([a.bits(), b.bits(), 0], control) == (a.bits(), 0), "{name} of too big an angle");
                    }
                    continue;
                };
                did += 1;
                let (out, flags) = real([a.bits(), b.bits(), 0], control);
                let place = |v: u128| (v >> 64 & 0x7FFF) << 63 | v & (u128::from(u64::MAX) >> 1);
                let same_kind = got.bits() >> 79 == out >> 79 && (got.is_nan() || got.head & 0x7FFF == 0x7FFF) == (out >> 64 & 0x7FFF == 0x7FFF);
                let far = place(got.bits()).abs_diff(place(out));
                // It says inexact, and what comes with it, also of what is exact. And the least normal number, when ours is the one before, is not small for it.
                let other = (env.flags & FLAGS) ^ flags;
                let edge = place(out) == 1 << 63 || (a.head & 0x7FFF, a.digits) == (1, 1 << 63);
                let near = other & !(flag::INEXACT | flag::UNDERFLOW) == 0 && env.flags & flag::INEXACT == 0 || other == flag::UNDERFLOW && edge || other == flag::OVERFLOW && far == 0;
                said_more += u64::from(other != 0 && near);
                if !same_kind || other != 0 && !near || far > 0 && got.is_nan() || far > 3 {
                    wrong += 1;
                    if wrong <= 12 {
                        println!("{name} {:x} {:x} {:?}: ours {:x} with {:#x}, and the processor {out:x} with {flags:#x}", a.bits(), b.bits(), way.round, got.bits(), env.flags & FLAGS);
                    }
                } else {
                    away[far as usize] += 1;
                }
            }
            println!("{name}: {did} cases, {wrong} wrong; {away:?} are 0, 1, 2 and 3 units away; in {said_more} the processor calls inexact what is exact, or not small the least normal number, or not too big the greatest one");
            bad += wrong;
        }
        // Both of FXTRACT are exact.
        let mut chance = Chance(33);
        for n in 0..100_000 {
            let a = if n % 2 == 0 { few[chance.of(few.len())] } else { chance.number::<F80>() };
            let mut env = Env::new(Rules::X87);
            let (exponent, digits) = x87::apart(a, &mut env);
            let first = x87!("fxtract\nfstp tbyte ptr [{o}]", [a.bits(), 0, 0], 0x33F);
            let second = x87!("fxtract\nfstp st(0)\nfstp tbyte ptr [{o}]", [a.bits(), 0, 0], 0x33F);
            assert_eq!((digits.bits(), exponent.bits(), env.flags & FLAGS), (first.0, second.0, first.1), "fxtract {:x}", a.bits());
        }
        // And the numbers that it knows.
        use x87::Known::*;
        for (n, round) in [Round::Even, Round::Down, Round::Up, Round::Zero].into_iter().enumerate() {
            let control = 0x33F | (n as u32) << 10;
            let zero = [0u128; 3];
            assert_eq!(x87::known(Log2Of10, round).bits(), x87!("fldl2t\nfstp tbyte ptr [{o}]", zero, control).0);
            assert_eq!(x87::known(Log2OfE, round).bits(), x87!("fldl2e\nfstp tbyte ptr [{o}]", zero, control).0);
            assert_eq!(x87::known(Pi, round).bits(), x87!("fldpi\nfstp tbyte ptr [{o}]", zero, control).0);
            assert_eq!(x87::known(Log10Of2, round).bits(), x87!("fldlg2\nfstp tbyte ptr [{o}]", zero, control).0);
            assert_eq!(x87::known(LnOf2, round).bits(), x87!("fldln2\nfstp tbyte ptr [{o}]", zero, control).0);
        }
        assert_eq!(bad, 0);
    }
}

#[cfg(target_arch = "aarch64")]
mod arm {
    use super::*;
    use oxhive_engine_float::estimate::*;
    use std::arch::asm;
    use std::cmp::Ordering;

    const FLAGS: u32 = flag::ALL | flag::ZEROED_IN;

    fn said(status: u64) -> u32 {
        (status & 31) as u32 | if status >> 7 & 1 != 0 { flag::ZEROED_IN } else { 0 }
    }

    fn ours_flags() -> u32 {
        // Ours has the first five in the same order.
        assert_eq!([flag::INVALID, flag::DIVIDED_BY_ZERO, flag::OVERFLOW, flag::UNDERFLOW, flag::INEXACT], [1, 2, 4, 8, 16]);
        FLAGS
    }

    fn ways() -> Vec<(u32, Env)> {
        let mut out = vec![];
        for (n, round) in [Round::Even, Round::Up, Round::Down, Round::Zero].into_iter().enumerate() {
            for (bits, rules) in [(0, Rules::ARM), (1 << 24 | 1 << 25, Rules::ARM_QUICK), (1 << 25, Rules { only_that_nan: true, ..Rules::ARM })] {
                out.push((bits | (n as u32) << 22, Env { round, ..Env::new(rules) }));
            }
        }
        out
    }

    macro_rules! real {
        ($line:expr) => {
            |n, c| {
                let (out, status): (u64, u64);
                // SAFETY: it only touches these registers, and leaves the control as Rust wants it.
                unsafe {
                    asm!("msr fpcr, {c}", "msr fpsr, xzr", "fmov d0, {a}", "fmov d1, {b}", "fmov d2, {d}", $line, "mrs {s}, fpsr", "msr fpcr, xzr", "msr fpsr, xzr", c = in(reg) u64::from(c), a = in(reg) n[0] as u64, b = in(reg) n[1] as u64, d = in(reg) n[2] as u64,
                        o = out(reg) out, s = out(reg) status, out("v0") _, out("v1") _, out("v2") _, options(nostack));
                }
                (u128::from(out), said(status))
            }
        };
    }
    macro_rules! ours {
        ($t:ident, $do:expr) => {
            |n, env| {
                let what: fn($t, $t, $t, &mut Env) -> _ = $do;
                what($t::of(n[0]), $t::of(n[1]), $t::of(n[2]), env).bits()
            }
        };
    }
    /// N, Z, C and V.
    fn compared(o: Option<Ordering>) -> u128 {
        match o {
            Some(Ordering::Greater) => 0x2000_0000,
            Some(Ordering::Less) => 0x8000_0000,
            Some(Ordering::Equal) => 0x6000_0000,
            None => 0x3000_0000,
        }
    }
    fn signed<F: Known>(n: [u128; 3], bits: u32, round: Round, scale: i32, env: &mut Env) -> u128 {
        to_signed(F::of(n[0]), bits, To { round, exact: true, scale }, env) as u128 & (u128::MAX >> (128 - bits))
    }

    macro_rules! scalar {
        ($test:ident, $t:ident, $s:literal, $o:literal) => {
            #[test]
            fn $test() {
                judge::<$t>(&ways(), &[
                    ("fadd", real!(concat!("fadd ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| add(a, b, e))),
                    ("fsub", real!(concat!("fsub ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| sub(a, b, e))),
                    ("fmul", real!(concat!("fmul ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| mul(a, b, e))),
                    ("fdiv", real!(concat!("fdiv ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| div(a, b, e))),
                    ("fsqrt", real!(concat!("fsqrt ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| sqrt(a, e))),
                    ("fmadd", real!(concat!("fmadd ", $s, "0, ", $s, "0, ", $s, "1, ", $s, "2\nfmov {o}, d0")), ours!($t, |a, b, c, e| mul_add(a, b, c, e))),
                    ("fmsub", real!(concat!("fmsub ", $s, "0, ", $s, "0, ", $s, "1, ", $s, "2\nfmov {o}, d0")), ours!($t, |a, b, c, e| mul_add(a.negated(), b, c, e))),
                    ("fmin", real!(concat!("fmin ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| extreme(a, b, false, false, Extreme::Nan, e))),
                    ("fmax", real!(concat!("fmax ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| extreme(a, b, true, false, Extreme::Nan, e))),
                    ("fminnm", real!(concat!("fminnm ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| extreme(a, b, false, false, Extreme::Number, e))),
                    ("fmaxnm", real!(concat!("fmaxnm ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| extreme(a, b, true, false, Extreme::Number, e))),
                    ("frintx", real!(concat!("frintx ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| round_to_whole(a, e.round, true, e))),
                    ("frinta", real!(concat!("frinta ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| round_to_whole(a, Round::Away, false, e))),
                    ("frecpe", real!(concat!("frecpe ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| arm_reciprocal(a, e))),
                    ("frsqrte", real!(concat!("frsqrte ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| arm_reciprocal_root(a, e))),
                    ("frecpx", real!(concat!("frecpx ", $s, "0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| arm_reciprocal_exponent(a, e))),
                    ("frecps", real!(concat!("frecps ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| arm_step(a, b, false, e))),
                    ("frsqrts", real!(concat!("frsqrts ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| arm_step(a, b, true, e))),
                    ("fmulx", real!(concat!("fmulx ", $s, "0, ", $s, "0, ", $s, "1\nfmov {o}, d0")), ours!($t, |a, b, _, e| arm_mul_extended(a, b, e))),
                    ("fcvtns", real!(concat!("fcvtns {o:w}, ", $s, "0")), |n, e| signed::<$t>(n, 32, Round::Even, 0, e)),
                    ("fcvtas", real!(concat!("fcvtas {o}, ", $s, "0")), |n, e| signed::<$t>(n, 64, Round::Away, 0, e)),
                    ("fcvtzs", real!(concat!("fcvtzs {o}, ", $s, "0, #13")), |n, e| signed::<$t>(n, 64, Round::Zero, 13, e)),
                    ("fcvtmu", real!(concat!("fcvtmu {o:w}, ", $s, "0")), |n, e| to_unsigned($t::of(n[0]), 32, To::new(Round::Down), e)),
                    ("fcvtpu", real!(concat!("fcvtpu {o}, ", $s, "0")), |n, e| to_unsigned($t::of(n[0]), 64, To::new(Round::Up), e)),
                    ("scvtf", real!(concat!("fmov {o}, d0\nscvtf ", $s, "0, {o}, #9\nfmov {o}, d0")), |n, e| of_signed::<$t>(i128::from(n[0] as i64), -9, e).bits()),
                    ("ucvtf", real!(concat!("fmov {o}, d0\nucvtf ", $s, "0, {o}\nfmov {o}, d0")), |n, e| of_unsigned::<$t>(u128::from(n[0] as u64), 0, e).bits()),
                    ("fcmp", real!(concat!("fcmp ", $s, "0, ", $s, "1\nmrs {o}, nzcv")), |n, e| compared(compare($t::of(n[0]), $t::of(n[1]), true, e))),
                    ("fcmpe", real!(concat!("fcmpe ", $s, "0, ", $s, "1\nmrs {o}, nzcv")), |n, e| compared(compare($t::of(n[0]), $t::of(n[1]), false, e))),
                    ("fcvt to 16", real!(concat!("fcvt h0, ", $s, "0\nfmov {o}, d0")), ours!($t, |a, _, _, e| {
                        // FZ is not for what is written in 16 bits.
                        let small_out = std::mem::replace(&mut e.rules.small_out, SmallOut::Keep);
                        let out = convert::<_, F16>(a, e);
                        e.rules.small_out = small_out;
                        out
                    })),
                    ("fcvt to the other", real!(concat!("fcvt ", $o, "0, ", $s, "0\nfmov {o}, d0")), |n, e| if $t::WIDTH == 32 { convert::<_, F64>(F32::of(n[0]), e).bits() } else { convert::<_, F32>(F64::of(n[0]), e).bits() }),
                ], ours_flags());
            }
        };
    }
    scalar!(arm_of_32_bits, F32, "s", "d");
    scalar!(arm_of_64_bits, F64, "d", "s");

    #[test]
    fn arm_of_16_bits_and_what_only_vectors_have() {
        let other: Vec<_> = ways().into_iter().map(|(c, e)| (c | 1 << 26, e)).collect();
        judge::<F16>(&ways(), &[("fcvt from 16", real!("fcvt s0, h0\nfmov {o}, d0"), |n, e| {
            // Nor for what is read in them.
            e.rules.small_in = Small::Keep;
            convert::<_, F32>(F16::of(n[0]), e).bits()
        })], ours_flags());
        judge::<F16>(&other, &[("fcvt from the other 16", real!("fcvt d0, h0\nfmov {o}, d0"), |n, e| {
            e.rules.small_in = Small::Keep;
            convert::<_, F64>(F16Alt(n[0] as u16), e).bits()
        })], ours_flags());
        judge::<F64>(&other, &[("fcvt to the other 16", real!("fcvt h0, d0\nfmov {o}, d0"), |n, e| {
            e.rules.small_out = SmallOut::Keep;
            u128::from(convert::<_, F16Alt>(F64::of(n[0]), e).0)
        })], ours_flags());
        judge::<F64>(&ways(), &[
            ("fcvtxn", real!("fcvtxn s0, d0\nfmov {o}, d0"), |n, e| e.with(Round::Odd, |e| convert::<_, F32>(F64::of(n[0]), e)).bits()),
            ("urecpe", real!("urecpe v0.2s, v0.2s\nfmov {o:w}, s0"), |n, _| u128::from(arm_reciprocal_whole(n[0] as u32))),
            ("ursqrte", real!("ursqrte v0.2s, v0.2s\nfmov {o:w}, s0"), |n, _| u128::from(arm_reciprocal_root_whole(n[0] as u32))),
        ], ours_flags());
        if std::arch::is_aarch64_feature_detected!("jsconv") {
            judge::<F64>(&ways(), &[("fjcvtzs", real!(".arch_extension jscvt\nfjcvtzs {o:w}, d0"), |n, e| u128::from(to_turning(F64::of(n[0]), 32, Round::Zero, e).0 as u32))], ours_flags());
        }
        if std::arch::is_aarch64_feature_detected!("bf16") {
            judge::<F32>(&ways(), &[("bfcvt", real!(".arch_extension bf16\nbfcvt h0, s0\nfmov {o}, d0"), ours!(F32, |a, _, _, e| convert::<_, Bf16>(a, e)))], ours_flags());
        }
        if std::arch::is_aarch64_feature_detected!("fp16") {
            // Its own bits, FZ16 and DN.
            let ways: Vec<_> = ways().into_iter().map(|(c, e)| (if c >> 24 & 1 != 0 { c & !(1 << 24) | 1 << 19 } else { c }, e)).collect();
            judge::<F16>(&ways, &[
                ("fadd", real!(".arch_extension fp16\nfadd h0, h0, h1\nfmov {o}, d0"), ours!(F16, |a, b, _, e| add(a, b, e))),
                ("fmul", real!(".arch_extension fp16\nfmul h0, h0, h1\nfmov {o}, d0"), ours!(F16, |a, b, _, e| mul(a, b, e))),
                ("fdiv", real!(".arch_extension fp16\nfdiv h0, h0, h1\nfmov {o}, d0"), ours!(F16, |a, b, _, e| div(a, b, e))),
                ("fsqrt", real!(".arch_extension fp16\nfsqrt h0, h0\nfmov {o}, d0"), ours!(F16, |a, _, _, e| sqrt(a, e))),
                ("fmadd", real!(".arch_extension fp16\nfmadd h0, h0, h1, h2\nfmov {o}, d0"), ours!(F16, |a, b, c, e| mul_add(a, b, c, e))),
                ("frecpe", real!(".arch_extension fp16\nfrecpe h0, h0\nfmov {o}, d0"), ours!(F16, |a, _, _, e| arm_reciprocal(a, e))),
                ("frsqrte", real!(".arch_extension fp16\nfrsqrte h0, h0\nfmov {o}, d0"), ours!(F16, |a, _, _, e| arm_reciprocal_root(a, e))),
            ], flag::ALL);
        }
    }
}
