// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C4.1 and C7.2
//! One number with a point at a time. The most usual ones are done with those of the node; the rest, in [`crate::slow`].
use crate::Did::{self, *};
use crate::{Arm, condition, flags_word, ra, rd, rm, rn, sf};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::table::field;

/// Of 32 or of 64 bits. The others are slow.
fn wide(c: u32) -> Option<bool> {
    match field(c, 22, 2) {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}

pub(crate) const MOVE_LOW: Vop = Vop(0xf3, 1, 0x7e);

impl Arm<'_> {
    /// How many low bytes of a vector may be something else than zero, as far as this block knows.
    fn clean(&self, v: Val) -> u8 {
        let Val::T(mut t) = v else { return 16 };
        let mut least = 0;
        for op in self.b.ops.iter().rev().take(64) {
            if !op.gives().contains(&Some(t)) {
                continue;
            }
            return match *op {
                Op::LoadV { size, .. } => (1 << size).max(least),
                Op::ToVec { wide, .. } => (if wide { 8 } else { 4 }).max(least),
                Op::Vec { op: MOVE_LOW, .. } => 8.max(least),
                // Those of one number leave the rest of the first one.
                Op::Vec { op: Vop(k @ (0xf2 | 0xf3), 1, 0x51 | 0x58..=0x5f), a: Val::T(a), .. } => {
                    least = least.max(if k == 0xf2 { 8 } else { 4 });
                    t = a;
                    continue;
                }
                _ => 16,
            };
        }
        16
    }

    /// The same number with zeros above.
    pub fn alone(&mut self, v: Val, wide: bool) -> Val {
        let bytes = if wide { 8 } else { 4 };
        if self.clean(v) <= bytes {
            v
        } else if wide {
            self.b.vec(MOVE_LOW, v, v)
        } else {
            // insertps: the lane 0 as it is, the others zero
            self.b.vec_n(Vop(0x66, 3, 0x21), v, v, 0x0e)
        }
    }

    pub fn zeros(&mut self) -> Val {
        self.b.to_vec(ZERO, true)
    }
}

fn kind(wide: bool) -> u8 {
    if wide { 0xf2 } else { 0xf3 }
}

pub fn slow(a: &mut Arm, c: u32) -> Did {
    a.slow(c)
}

pub fn two(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c).filter(|_| !a.careful) else { return a.slow(c) };
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let x = a.alone(x, w);
    let op = field(c, 12, 4);
    let mut v = a.b.vec(Vop(kind(w), 1, [0x59, 0x5e, 0x58, 0x5c, 0, 0, 0, 0, 0x59][op as usize]), x, y);
    if op == 8 {
        v = sign(a, v, w, Sign::Turned);
    }
    a.set_v(rd(c), v);
    Next
}

pub enum Sign {
    Turned,
    Off,
}

/// The sign of one, that is alone.
fn sign(a: &mut Arm, v: Val, wide: bool, how: Sign) -> Val {
    let bit = if wide { 1 << 63 } else { 1 << 31 };
    let m = a.b.to_vec(Val::C(if let Sign::Off = how { bit - 1 } else { bit }), wide);
    a.b.vec(if let Sign::Off = how { Vop(0, 1, 0x54) } else { Vop(0, 1, 0x57) }, v, m)
}

pub fn one(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c).filter(|_| !a.careful) else { return a.slow(c) };
    let x = a.v(rn(c));
    let v = match field(c, 15, 6) {
        0 => a.alone(x, w),
        1 => sign(a, x, w, Sign::Off),
        2 => {
            let x = a.alone(x, w);
            sign(a, x, w, Sign::Turned)
        }
        3 => {
            let z = a.zeros();
            a.b.vec(Vop(kind(w), 1, 0x51), z, x)
        }
        4 if w => {
            let z = a.zeros();
            let v = a.b.vec(Vop(0xf2, 1, 0x5a), z, x);
            // The smallest ordinary number may come from one that was too small: ARM tells it and the node does not.
            let bits = a.b.from_vec(v, false);
            let bits = a.b.bin(Bin::And, B4, bits, Val::C(0x7fff_ffff));
            let other = a.b.bin(Bin::Xor, B4, bits, Val::C(0x0080_0000));
            a.b.put(Op::MustBe { a: other });
            v
        }
        5 if !w => {
            let z = a.zeros();
            a.b.vec(Vop(0xf3, 1, 0x5a), z, x)
        }
        op @ (8..=11 | 14 | 15) => {
            let z = a.zeros();
            let how = match op {
                8 => 8,
                9 => 10,
                10 => 9,
                11 => 11,
                14 => 4,
                _ => 12,
            };
            a.b.vec_n(Vop(0x66, 3, 0x0a + w as u8), z, x, how)
        }
        _ => return a.slow(c),
    };
    a.set_v(rd(c), v);
    Next
}

pub fn compare(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c) else { return a.slow(c) };
    let x = a.v(rn(c));
    let y = if c >> 3 & 1 != 0 { a.zeros() } else { a.v(rm(c)) };
    if a.careful {
        a.b.call(crate::slow::noted, [Val::C(c as u64), Val::C(1), Val::C((c >> 3 & 1) as u64)], false, false);
    }
    a.b.put(Op::FloatCmp { size: 2 + w as Size, a: x, b: y, loud: c >> 4 & 1 != 0 });
    Next
}

pub fn compare_if(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c) else { return Unknown };
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let (size, loud) = (2 + w as Size, c >> 4 & 1 != 0);
    let Some(cc) = condition(field(c, 12, 4)) else {
        a.b.put(Op::FloatCmp { size, a: x, b: y, loud });
        return Next;
    };
    let yes = a.b.cond(cc);
    if a.careful {
        a.b.call(crate::slow::noted, [Val::C(c as u64), yes, ZERO], false, false);
    }
    // If it is not to be compared nothing can be said of the numbers: then they are zeros.
    let mut or_zero = |v: Val| {
        let (n, d) = (a.b.from_vec(v, w), a.b.tmp());
        a.b.put(Op::PickIf { d, t: yes, a: n, b: ZERO });
        a.b.to_vec(Val::T(d), w)
    };
    let (x, y) = (or_zero(x), or_zero(y));
    a.b.put(Op::FloatCmp { size, a: x, b: y, loud });
    let (f, d) = (a.b.tmp(), a.b.tmp());
    a.b.put(Op::GetFlags { d: f });
    a.b.put(Op::PickIf { d, t: yes, a: Val::T(f), b: Val::C(flags_word(c & 15) as u64) });
    a.b.put(Op::SetFlags { a: Val::T(d) });
    Next
}

pub fn select(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c) else { return Unknown };
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let v = match condition(field(c, 12, 4)) {
        None => a.alone(x, w),
        Some(cc) => {
            let (x, y) = (a.b.from_vec(x, w), a.b.from_vec(y, w));
            let v = a.b.pick(cc, x, y);
            a.b.to_vec(v, w)
        }
    };
    a.set_v(rd(c), v);
    Next
}

/// The numbers that fit in eight bits, in 32 or in 64.
pub(crate) fn number_of(n: u32, wide: bool) -> u64 {
    let (s, b, rest) = ((n >> 7 & 1) as u64, (n >> 6 & 1) as u64, (n & 0x3f) as u64);
    if wide { s << 63 | (b ^ 1) << 62 | (b * 0xff) << 54 | rest << 48 } else { s << 31 | (b ^ 1) << 30 | (b * 0x1f) << 25 | rest << 19 }
}

pub fn number(a: &mut Arm, c: u32) -> Did {
    let Some(w) = wide(c) else { return Unknown };
    let v = a.b.to_vec(Val::C(number_of(field(c, 13, 8), w)), w);
    a.set_v(rd(c), v);
    Next
}

pub fn fused(a: &mut Arm, c: u32) -> Did {
    let (Some(w), true) = (wide(c), a.fma && !a.careful) else { return a.slow(c) };
    // `±(n * m) ± a`
    let (o1, o0) = (c >> 21 & 1 != 0, c >> 15 & 1 != 0);
    let (x, y, z) = (a.v(rn(c)), a.v(rm(c)), a.v(ra(c)));
    let z = a.alone(z, w);
    let d = a.b.tmp();
    a.b.put(Op::Fused { d, a: x, b: y, c: z, less_product: o1 != o0, less_sum: o1, wide: w, all: false, odd: true });
    a.set_v(rd(c), Val::T(d));
    Next
}

/// Between whole numbers and numbers with a point.
pub fn whole(a: &mut Arm, c: u32) -> Did {
    let (size, t, op) = (sf(c), field(c, 22, 2), field(c, 16, 5));
    let (x, d) = (rn(c), rd(c));
    match (op, t, size) {
        (6, 0, B4) | (6, 1, B8) => {
            let v = a.v(x);
            let v = a.b.from_vec(v, size == B8);
            a.set(d, v);
        }
        (7, 0, B4) | (7, 1, B8) => {
            let v = a.r(x);
            let v = a.b.to_vec(v, size == B8);
            a.set_v(d, v);
        }
        (14, 2, B8) => {
            let v = a.v(x);
            let v = crate::memory::get_lane(a, v, B8, 1);
            a.set(d, v);
        }
        (15, 2, B8) => {
            let (v, y) = (a.v(d), a.r(x));
            let v = crate::memory::put_lane(a, v, y, B8, 1);
            a.set_v(d, v);
        }
        (2, 0 | 1, _) | (3, 0 | 1, B4) => {
            let mut v = a.r(x);
            if op == 3 {
                v = a.b.ext(v, B4, false, false);
            }
            let (z, r) = (a.zeros(), a.b.tmp());
            a.b.put(Op::VecIn { op: Vop(kind(t == 1), 1, 0x2a), d: r, a: z, b: v, wide: size == B8 || op == 3, n: None });
            a.set_v(d, Val::T(r));
        }
        _ => return a.slow(c),
    }
    Next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_numbers() {
        assert_eq!(f64::from_bits(number_of(0x70, true)), 1.0);
        assert_eq!(f64::from_bits(number_of(0x80, true)), -2.0);
        assert_eq!(f32::from_bits(number_of(0x3f, false) as u32), 31.0);
    }
}
