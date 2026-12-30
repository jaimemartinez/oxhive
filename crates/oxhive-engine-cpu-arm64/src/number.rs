// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), A1.5 (floating point), J1.3 (what each function gives); IEEE 754
//! Numbers with a point, exactly as ARM gives them, one by one. Those of 32 and 64 bits are worked out by the node, with the rounding of the guest; what is of ARM is what each one does with what is not a number, the signs of zeros, the limits and the estimates.
//!
//! Between [`begin`] and [`end`] the node rounds as the guest does and keeps what was found odd. Nothing else with a point is worked out meanwhile.
#![allow(unsafe_code)]
use std::arch::asm;

/// The bits of MXCSR for what is odd.
pub const INVALID: u32 = 1;
/// An operand was too small, and was taken as zero. The node does not tell it, so here it is only said by hand.
pub const SMALL: u32 = 2;
pub const BY_ZERO: u32 = 4;
pub const OVER: u32 = 8;
pub const UNDER: u32 = 16;
pub const INEXACT: u32 = 32;

fn load(v: u32) {
    // SAFETY: a value without bits that are kept for the future; all exceptions are masked.
    unsafe { asm!("ldmxcsr [{}]", in(reg) &(v & 0xffff | 0x1f80), options(nostack)) };
}
fn store() -> u32 {
    let mut v = 0u32;
    // SAFETY: it writes 4 bytes.
    unsafe { asm!("stmxcsr [{}]", in(reg) &mut v, options(nostack)) };
    v
}

/// Something odd is told by hand.
pub fn odd(bits: u32) {
    load(store() | bits);
}
pub fn begin(round: u32) {
    load(round & !0x3f);
}
/// What was odd since `begin`, and everything as this program has it.
pub fn end() -> u32 {
    let v = store() & 0x3f;
    load(0x1f80);
    v
}

/// The size of a number, 1 to 3: 16, 32 and 64 bits.
pub type Size = u32;

const fn ones(n: u32) -> u64 {
    u64::MAX >> (64 - n)
}
/// Bits of the fraction.
const fn fraction(s: Size) -> u32 {
    [0, 10, 23, 52][s as usize]
}
const fn sign_bit(s: Size) -> u64 {
    1 << ((8 << s) - 1)
}
pub const fn infinity(s: Size) -> u64 {
    (sign_bit(s) - 1) & !ones(fraction(s))
}
pub const fn default(s: Size) -> u64 {
    infinity(s) | 1 << (fraction(s) - 1)
}
pub fn is_nan(s: Size, v: u64) -> bool {
    v & (sign_bit(s) - 1) > infinity(s)
}
fn is_loud(s: Size, v: u64) -> bool {
    is_nan(s, v) && v >> (fraction(s) - 1) & 1 == 0
}
fn is_zero(s: Size, v: u64) -> bool {
    v & (sign_bit(s) - 1) == 0
}

/// How the guest wants them, that the node does not have.
#[derive(Clone, Copy)]
pub struct Way {
    /// Always the same one that is not a number.
    pub only_default: bool,
    /// The other form of 16 bits, without infinities.
    pub other_half: bool,
    /// What is too small is taken as zero, and given as zero.
    pub flush: bool,
}

impl Way {
    pub fn of(control: u64) -> Way {
        Way { only_default: control >> 25 & 1 != 0, other_half: control >> 26 & 1 != 0, flush: control >> 24 & 1 != 0 }
    }

    /// An operand as it is looked at. Those of 16 bits are never taken as zero.
    pub fn take(self, s: Size, v: u64) -> u64 {
        if !self.flush || s == 1 || v & infinity(s) != 0 || is_zero(s, v) {
            return v;
        }
        odd(SMALL);
        v & sign_bit(s)
    }

    /// If what is given was too small and is now zero, only that is told, and not that it is not exact.
    fn given(self, what: impl FnOnce() -> u64) -> u64 {
        if !self.flush {
            return what();
        }
        let before = store();
        load(before & !0x3f);
        let r = what();
        let mut now = store() & 0x3f;
        if now & UNDER != 0 {
            now &= !INEXACT;
        }
        load(before | now);
        r
    }

    fn quiet(self, s: Size, v: u64) -> u64 {
        if is_loud(s, v) {
            odd(INVALID);
        }
        if self.only_default { default(s) } else { v | 1 << (fraction(s) - 1) }
    }

    /// If one of these is not a number, what is given: the first that is loud, or the first.
    fn nans(self, s: Size, list: &[u64]) -> Option<u64> {
        let v = list.iter().find(|v| is_loud(s, **v)).or_else(|| list.iter().find(|v| is_nan(s, **v)))?;
        Some(self.quiet(s, *v))
    }

    fn done(s: Size, v: u64) -> u64 {
        if is_nan(s, v) { default(s) } else { v }
    }

    pub fn two(self, op: Two, s: Size, a: u64, b: u64) -> u64 {
        let (a, b) = (self.take(s, a), self.take(s, b));
        match op {
            Two::MaxNumber | Two::MinNumber if is_nan(s, a) != is_nan(s, b) && !is_loud(s, a) && !is_loud(s, b) => return if is_nan(s, a) { b } else { a },
            Two::RootStep | Two::Step => {
                if let Some(v) = self.nans(s, &[a ^ sign_bit(s), b]) {
                    return v;
                }
            }
            _ => {
                if let Some(v) = self.nans(s, &[a, b]) {
                    return v;
                }
            }
        }
        let most = |least: bool| {
            if is_zero(s, a) && is_zero(s, b) {
                return if least { a | b } else { a & b };
            }
            if (value(s, a) > value(s, b)) != least { a } else { b }
        };
        let strange = is_zero(s, a) && b & !sign_bit(s) == infinity(s) || is_zero(s, b) && a & !sign_bit(s) == infinity(s);
        let of = |v: f64| if s == 2 { (v as f32).to_bits() as u64 } else { v.to_bits() };
        match op {
            Two::Add | Two::Sub | Two::Mul | Two::Div => Way::done(s, self.given(|| node(op, s, a, b))),
            Two::MulX if strange => of(2.0) | (a ^ b) & sign_bit(s),
            Two::MulX => self.given(|| node(Two::Mul, s, a, b)),
            Two::Max | Two::MaxNumber => most(false),
            Two::Min | Two::MinNumber => most(true),
            Two::Step if strange => of(2.0),
            Two::RootStep if strange => of(1.5),
            Two::Step => Way::done(s, fused(s, a ^ sign_bit(s), b, of(2.0))),
            Two::RootStep => {
                // The half of the product: so that what is in the middle always fits.
                let (a, b) = if a & !sign_bit(s) < b & !sign_bit(s) { (b, a) } else { (a, b) };
                let a = a ^ sign_bit(s);
                let e = (a & infinity(s)) >> fraction(s);
                if e > 1 && a & infinity(s) != infinity(s) {
                    fused(s, a - (1 << fraction(s)), b, of(1.5))
                } else {
                    node(Two::Mul, s, Way::done(s, fused(s, a, b, of(3.0))), of(0.5))
                }
            }
        }
    }

    /// `a * b + c`
    pub fn fused(self, s: Size, a: u64, b: u64, c: u64) -> u64 {
        let (a, b, c) = (self.take(s, a), self.take(s, b), self.take(s, c));
        let strange = is_zero(s, a) && b & !sign_bit(s) == infinity(s) || is_zero(s, b) && a & !sign_bit(s) == infinity(s);
        if strange && is_nan(s, c) && !is_loud(s, c) {
            odd(INVALID);
            return default(s);
        }
        self.nans(s, &[c, a, b]).unwrap_or_else(|| Way::done(s, self.given(|| fused(s, a, b, c))))
    }

    pub fn root(self, s: Size, a: u64) -> u64 {
        let a = self.take(s, a);
        if let Some(v) = self.nans(s, &[a]) {
            return v;
        }
        let r;
        // SAFETY: registers only.
        unsafe {
            if s == 2 {
                let x: f32;
                asm!("sqrtss {0}, {0}", inlateout(xmm_reg) f32::from_bits(a as u32) => x, options(nomem, nostack));
                r = x.to_bits() as u64;
            } else {
                let x: f64;
                asm!("sqrtsd {0}, {0}", inlateout(xmm_reg) f64::from_bits(a) => x, options(nomem, nostack));
                r = x.to_bits();
            }
        }
        Way::done(s, r)
    }

    /// To a whole number, that stays as one with a point.
    pub fn round(self, s: Size, a: u64, how: Round, tells: bool) -> u64 {
        let a = self.take(s, a);
        if let Some(v) = self.nans(s, &[a]) {
            return v;
        }
        let (negative, e, m) = apart(s, a);
        if e >= 0 || m == 0 {
            return a;
        }
        let (v, exact) = rounded(negative, m, -e as u32, how);
        if tells && !exact {
            odd(INEXACT);
        }
        // It has fewer bits than the fraction, or one more: exact. By hand, for the compiler may work out both sizes, and tell something of the wrong one.
        from_whole(s, v as u64, false, 0) | a & sign_bit(s)
    }

    pub fn convert(self, from: Size, to: Size, a: u64) -> u64 {
        let a = self.take(from, a);
        if is_nan(from, a) && !(from == 1 && self.other_half) {
            let v = self.quiet(from, a);
            if to == 1 && self.other_half {
                odd(INVALID);
                return (a >> ((8 << from) - 1)) << 15;
            }
            if self.only_default {
                return default(to);
            }
            let (f, t) = (fraction(from), fraction(to));
            let m = v & ones(f);
            let m = if t > f { m << (t - f) } else { m >> (f - t) };
            return (v >> ((8 << from) - 1)) << ((8 << to) - 1) | infinity(to) | m;
        }
        match (from, to) {
            (1, _) => {
                let (n, e, m) = if self.other_half && a >> 10 & 31 == 31 { (a >> 15 != 0, 6, a & 0x3ff | 0x400) } else { apart(1, a) };
                if !self.other_half && a & 0x7fff == 0x7c00 {
                    return infinity(to) | (a >> 15) << ((8 << to) - 1);
                }
                // Exact in both.
                let v = m as f64 * f64::from_bits(((1023 + e) as u64) << 52);
                (if to == 2 { (v as f32).to_bits() as u64 } else { v.to_bits() }) | (n as u64) << ((8 << to) - 1)
            }
            (_, 1) => self.to_half(from, a),
            (2, _) => value(2, a).to_bits(),
            _ => {
                // The node looks at whether it is too small after rounding, and ARM before.
                let small = a & !sign_bit(3) < 0x3810_0000_0000_0000 && !is_zero(3, a);
                if small && self.flush {
                    odd(UNDER);
                    return a >> 63 << 31;
                }
                let x: f32;
                // SAFETY: registers only.
                unsafe { asm!("cvtsd2ss {1}, {0}", in(xmm_reg) f64::from_bits(a), out(xmm_reg) x, options(nomem, nostack)) };
                let r = x.to_bits() as u64;
                if small && r & !sign_bit(2) == 0x0080_0000 {
                    odd(UNDER);
                }
                r
            }
        }
    }

    /// Rounds to odd: what a later conversion needs so as not to round twice.
    pub fn convert_odd(self, a: u64) -> u64 {
        if is_nan(3, a) || a & !sign_bit(3) == infinity(3) || is_zero(3, a) {
            return self.convert(3, 2, a);
        }
        let before = store();
        load(before | 0x6000);
        let r = self.convert(3, 2, a);
        let now = store();
        load(now & !0x6000 | before & 0x6000);
        r | (value(2, r).to_bits() != a) as u64
    }

    fn to_half(self, from: Size, a: u64) -> u64 {
        let (negative, e, m) = apart(from, a);
        let s = (negative as u64) << 15;
        if a & !sign_bit(from) == infinity(from) {
            if self.other_half {
                odd(INVALID);
                return s | 0x7fff;
            }
            return s | 0x7c00;
        }
        if m == 0 {
            return s;
        }
        // The exponent of its first bit.
        let top = e + 63 - m.leading_zeros() as i32;
        let least = top.max(-14) - 10;
        let how = [Round::Even, Round::Down, Round::Up, Round::Zero][(store() >> 13 & 3) as usize];
        let (v, exact) = if e >= least { ((m as u128) << (e - least), true) } else { rounded(negative, m, (least - e) as u32, how) };
        let mut v = v as u64;
        let mut x = least + 10;
        if v == 1 << 11 {
            v >>= 1;
            x += 1;
        }
        // In the other form what is too large is not valid, and nothing else is told of it.
        if self.other_half && x > 16 {
            odd(INVALID);
            return s | 0x7fff;
        }
        if !exact {
            odd(INEXACT | if top < -14 { UNDER } else { 0 });
        }
        if !self.other_half && x > 15 {
            odd(OVER | INEXACT);
            let most = match how {
                Round::Zero => true,
                Round::Down => !negative,
                Round::Up => negative,
                _ => false,
            };
            return s | if most { 0x7bff } else { 0x7c00 };
        }
        s | if v < 1 << 10 { v } else { ((x + 15) as u64) << 10 | v & 0x3ff }
    }

    /// To a whole number of `bits`, times 2 to `point`: the nearest that fits, 0 for what is not a number.
    pub fn whole(self, s: Size, a: u64, how: Round, bits: u32, sign: bool, point: u32) -> u64 {
        let a = self.take(s, a);
        if is_nan(s, a) {
            odd(INVALID);
            return 0;
        }
        let (negative, e, m) = apart(s, a);
        let e = e + point as i32;
        let (most, least) = if sign { (ones(bits - 1), 1 << (bits - 1)) } else { (ones(bits), 0) };
        let far = a & !sign_bit(s) == infinity(s) || (m != 0 && e + 63 - m.leading_zeros() as i32 > 64);
        let (v, exact) = if far {
            (u128::MAX, true)
        } else if e >= 0 {
            ((m as u128) << e, true)
        } else {
            rounded(negative, m, -e as u32, how)
        };
        if v > if negative { least as u128 } else { most as u128 } {
            odd(INVALID);
            return if negative { least } else { most };
        }
        if !exact {
            odd(INEXACT);
        }
        let v = v as u64;
        (if negative { v.wrapping_neg() } else { v }) & ones(bits)
    }

    pub fn estimate(self, s: Size, a: u64) -> u64 {
        let a = self.take(s, a);
        if let Some(v) = self.nans(s, &[a]) {
            return v;
        }
        let sign = a & sign_bit(s);
        if a ^ sign == infinity(s) {
            return sign;
        }
        if is_zero(s, a) {
            odd(BY_ZERO);
            return sign | infinity(s);
        }
        let (f, most) = (fraction(s), (infinity(s) >> fraction(s)) as i64);
        let mut e = (a ^ sign) as i64 >> f;
        let mut m = (a & ones(f)) << (52 - f);
        if e == 0 {
            // Too small: the other one does not fit.
            if m >> 50 == 0 {
                odd(OVER | INEXACT);
                let how = store() >> 13 & 3;
                let largest = how == 3 || how == 1 && sign == 0 || how == 2 && sign != 0;
                return sign | if largest { infinity(s) - 1 } else { infinity(s) };
            }
            if m >> 51 == 0 {
                e = -1;
                m <<= 2;
            } else {
                m <<= 1;
            }
        }
        let est = reciprocal((m >> 44 & 0xff | 0x100) as u32) as u64;
        let mut x = most - 2 - e;
        if x <= 0 && self.flush {
            odd(UNDER);
            return sign;
        }
        let mut r = (est & 0xff) << 44;
        if x == 0 {
            r = r >> 1 | 1 << 51;
        } else if x == -1 {
            r = r >> 2 | 1 << 50;
            x = 0;
        }
        sign | (x as u64) << f | r >> (52 - f)
    }

    pub fn estimate_root(self, s: Size, a: u64) -> u64 {
        let a = self.take(s, a);
        if let Some(v) = self.nans(s, &[a]) {
            return v;
        }
        if is_zero(s, a) {
            odd(BY_ZERO);
            return a | infinity(s);
        }
        if a & sign_bit(s) != 0 {
            odd(INVALID);
            return default(s);
        }
        if a == infinity(s) {
            return 0;
        }
        let f = fraction(s);
        let mut e = (a >> f) as i64;
        let mut m = (a & ones(f)) << (52 - f);
        if e == 0 {
            while m >> 51 == 0 {
                m <<= 1;
                e -= 1;
            }
            m = m << 1 & ones(52);
        }
        let n = if e & 1 == 0 { m >> 44 & 0xff | 0x100 } else { m >> 45 & 0x7f | 0x80 };
        let x = (if s == 2 { 380 } else { 3068 } - e) / 2;
        (x as u64) << f | ((root_reciprocal(n as u32) as u64 & 0xff) << 44) >> (52 - f)
    }

    /// Less, equal, greater, or nothing of it. `loud`: any that is not a number is told.
    pub fn compare(self, s: Size, a: u64, b: u64, loud: bool) -> Option<std::cmp::Ordering> {
        let (a, b) = (self.take(s, a), self.take(s, b));
        if is_nan(s, a) || is_nan(s, b) {
            if loud || is_loud(s, a) || is_loud(s, b) {
                odd(INVALID);
            }
            return None;
        }
        value(s, a).partial_cmp(&value(s, b))
    }

    /// Only the exponent, turned.
    pub fn exponent(self, s: Size, a: u64) -> u64 {
        let a = self.take(s, a);
        if let Some(v) = self.nans(s, &[a]) {
            return v;
        }
        let e = a & infinity(s);
        a & sign_bit(s) | if e == 0 { infinity(s) - (1 << fraction(s)) } else { !e & infinity(s) }
    }
}

/// The estimates of nine bits, that the manual gives by how they are worked out.
pub fn reciprocal(a: u32) -> u32 {
    let a = a * 2 + 1;
    ((1 << 19) / a).div_ceil(2)
}
pub fn root_reciprocal(a: u32) -> u32 {
    let a = if a < 256 { a * 2 + 1 } else { (a >> 1 << 1 | 1) * 2 };
    let mut b = 512;
    while a * (b + 1) * (b + 1) < 1 << 28 {
        b += 1;
    }
    u32::div_ceil(b, 2)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Two {
    Add,
    Sub,
    Mul,
    MulX,
    Div,
    Max,
    Min,
    MaxNumber,
    MinNumber,
    Step,
    RootStep,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Round {
    Even,
    Up,
    Down,
    Zero,
    Away,
}

/// The one that the guest has chosen.
pub fn chosen() -> Round {
    [Round::Even, Round::Down, Round::Up, Round::Zero][(store() >> 13 & 3) as usize]
}

/// Its value, that fits in 64 bits. Not for what is not a number.
pub fn value(s: Size, v: u64) -> f64 {
    if s == 3 {
        return f64::from_bits(v);
    }
    let (n, e, m) = apart(2, v);
    if v & 0x7fff_ffff == infinity(2) {
        return if n { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    // Worked out by hand, so that nothing is told.
    if m == 0 {
        return if n { -0.0 } else { 0.0 };
    }
    let up = m.leading_zeros() - 11;
    f64::from_bits((n as u64) << 63 | ((e - up as i32 + 52 + 1023) as u64) << 52 | (m << up) & ones(52))
}

/// Sign, exponent and whole number: `m * 2^e`.
fn apart(s: Size, v: u64) -> (bool, i32, u64) {
    let f = fraction(s);
    let e = ((v & infinity(s)) >> f) as i32;
    let bias = (infinity(s) >> f >> 1) as i32 + f as i32;
    let m = v & ones(f);
    (v & sign_bit(s) != 0, e.max(1) - bias, if e == 0 { m } else { m | 1 << f })
}

/// `m / 2^n`, and whether nothing was lost.
fn rounded(negative: bool, m: u64, n: u32, how: Round) -> (u128, bool) {
    let n = n.min(100);
    let m = m as u128;
    let (v, rest, middle) = (m >> n, m & ((1u128 << n) - 1), if n == 0 { 0 } else { 1u128 << (n - 1) });
    let more = rest != 0
        && match how {
            Round::Even => rest > middle || rest == middle && v & 1 != 0,
            Round::Away => rest >= middle,
            Round::Up => !negative,
            Round::Down => negative,
            Round::Zero => false,
        };
    (v + more as u128, rest == 0)
}

fn node(op: Two, s: Size, a: u64, b: u64) -> u64 {
    macro_rules! one {
        ($t:ident, $a:expr, $b:expr, $($n:ident $i:literal),*) => { match op { $(Two::$n => {
            let r: $t;
            // SAFETY: registers only.
            unsafe { asm!(concat!($i, " {0}, {1}"), inlateout(xmm_reg) $a => r, in(xmm_reg) $b, options(nomem, nostack)) };
            r.to_bits() as u64
        })* _ => 0 } };
    }
    if s == 2 {
        one!(f32, f32::from_bits(a as u32), f32::from_bits(b as u32), Add "addss", Sub "subss", Mul "mulss", Div "divss")
    } else {
        one!(f64, f64::from_bits(a), f64::from_bits(b), Add "addsd", Sub "subsd", Mul "mulsd", Div "divsd")
    }
}

fn fused(s: Size, a: u64, b: u64, c: u64) -> u64 {
    if std::is_x86_feature_detected!("fma") {
        // SAFETY: registers only, and the node has it.
        unsafe {
            if s == 2 {
                let mut r = f32::from_bits(c as u32);
                asm!("vfmadd231ss {0}, {1}, {2}", inlateout(xmm_reg) r, in(xmm_reg) f32::from_bits(a as u32), in(xmm_reg) f32::from_bits(b as u32), options(nomem, nostack));
                r.to_bits() as u64
            } else {
                let mut r = f64::from_bits(c);
                asm!("vfmadd231sd {0}, {1}, {2}", inlateout(xmm_reg) r, in(xmm_reg) f64::from_bits(a), in(xmm_reg) f64::from_bits(b), options(nomem, nostack));
                r.to_bits()
            }
        }
    } else if s == 2 {
        f32::from_bits(a as u32).mul_add(f32::from_bits(b as u32), f32::from_bits(c as u32)).to_bits() as u64
    } else {
        f64::from_bits(a).mul_add(f64::from_bits(b), f64::from_bits(c)).to_bits()
    }
}

/// From a whole number of 64 bits, divided by 2 to `point`.
pub fn from_whole(s: Size, v: u64, sign: bool, point: u32) -> u64 {
    // One without sign that is too large is halved, and what is lost is kept in its last bit.
    let half = !sign && v >> 63 != 0;
    let v = (if half { v >> 1 | v & 1 } else { v }) as i64;
    let r: u64;
    // SAFETY: registers only.
    unsafe {
        if s == 2 {
            let x: f32;
            asm!("xorps {0}, {0}", "cvtsi2ss {0}, {1}", out(xmm_reg) x, in(reg) v, options(nomem, nostack));
            r = x.to_bits() as u64;
        } else {
            let x: f64;
            asm!("xorps {0}, {0}", "cvtsi2sd {0}, {1}", out(xmm_reg) x, in(reg) v, options(nomem, nostack));
            r = x.to_bits();
        }
    }
    // By its exponent: it is far from both ends.
    if v == 0 { 0 } else { r.wrapping_add((half as u64).wrapping_sub(point as u64) << fraction(s)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: Way = Way { only_default: false, other_half: false, flush: false };

    #[test]
    fn what_is_odd() {
        begin(0x1f80);
        assert_eq!(W.two(Two::Div, 3, 0, 0), default(3));
        assert_eq!(W.two(Two::Max, 2, 0x8000_0000, 0), 0);
        assert_eq!(W.two(Two::Min, 2, 0x8000_0000, 0), 0x8000_0000);
        assert_eq!(W.two(Two::Add, 3, 0x7ff0_0000_0000_0001, default(3)), 0x7ff8_0000_0000_0001);
        assert_eq!(end() & INVALID, INVALID);
        begin(0x1f80);
        // `(3 - a * b) / 2`, whose middle does not fit.
        assert_eq!(f64::from_bits(W.two(Two::RootStep, 3, 2f64.powi(1000).to_bits(), 2f64.powi(24).to_bits())), -2f64.powi(1023));
        assert_eq!(f64::from_bits(W.two(Two::RootStep, 3, 2f64.to_bits(), 3f64.to_bits())), -1.5);
        assert_eq!(end() & OVER, 0);
        let small = Way { flush: true, ..W };
        begin(0x9fc0);
        assert_eq!(small.two(Two::Max, 3, 5, 0), 0);
        assert_eq!(end(), SMALL);
        begin(0x9fc0);
        assert_eq!(small.two(Two::Mul, 3, 1e-200f64.to_bits(), 1e-200f64.to_bits()), 0);
        assert_eq!(end(), UNDER);
        begin(0x1f80);
        assert_eq!(W.whole(3, 2.5f64.to_bits(), Round::Even, 32, true, 0), 2);
        assert_eq!(W.whole(3, (-2.5f64).to_bits(), Round::Away, 32, true, 0), (-3i32) as u32 as u64);
        assert_eq!(end(), INEXACT);
        begin(0x1f80);
        assert_eq!(W.whole(3, 1e30f64.to_bits(), Round::Zero, 64, false, 0), u64::MAX);
        assert_eq!(W.whole(3, (-1.0f64).to_bits(), Round::Zero, 64, false, 0), 0);
        assert_eq!(W.whole(2, 1.5f32.to_bits() as u64, Round::Zero, 32, true, 4), 24);
        assert_eq!(end(), INVALID);
    }

    #[test]
    fn halves() {
        begin(0x1f80);
        for h in 0..0x1_0000u64 {
            if h & 0x7fff > 0x7c00 {
                continue;
            }
            for s in [2, 3] {
                let v = W.convert(1, s, h);
                assert_eq!(W.convert(s, 1, v), h, "{h:x}");
            }
        }
        assert_eq!(end(), 0);
        begin(0x1f80);
        assert_eq!(W.convert(3, 1, 65520f64.to_bits()), 0x7c00);
        assert_eq!(W.convert(3, 1, 65519f64.to_bits()), 0x7bff);
        assert_eq!(W.convert(3, 1, 1e-9f64.to_bits()), 0);
        end();
        // The other form has no infinities: what does not fit is not valid, and nothing else.
        let other = Way { other_half: true, ..W };
        for (v, h, odd) in [(131008.0, 0x7fff, 0), (131023.0, 0x7fff, INEXACT), (-131040.0, 0xffff, INVALID), (131040.5, 0x7fff, INVALID), (1e30, 0x7fff, INVALID), (f64::NEG_INFINITY, 0xffff, INVALID), (65536.0, 0x7c00, 0), (-0.0, 0x8000, 0)] {
            begin(0x1f80);
            assert_eq!((other.convert(3, 1, f64::to_bits(v)), end()), (h, odd), "{v}");
        }
        begin(0x1f80);
        assert_eq!(other.convert(3, 1, default(3) | sign_bit(3)), 0x8000);
        assert_eq!(end(), INVALID);
    }

    #[test]
    fn estimates() {
        begin(0x1f80);
        assert_eq!(f64::from_bits(W.estimate(3, 1.0f64.to_bits())), 0.998046875);
        assert_eq!(f64::from_bits(W.estimate_root(3, 4.0f64.to_bits())), 0.4990234375);
        assert_eq!(f32::from_bits(W.estimate_root(2, 1.0f32.to_bits() as u64) as u32), 0.998_046_9);
        assert_eq!(f64::from_bits(from_whole(3, u64::MAX, false, 0)), 18446744073709551616.0);
        assert_eq!(f32::from_bits(from_whole(2, 3, true, 1) as u32), 1.5);
        assert_eq!(f64::from_bits(W.round(3, (-0.4f64).to_bits(), Round::Even, true)).to_bits(), (-0.0f64).to_bits());
        end();
    }
}
