// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C4.1 and C6.2
//! Whole numbers.
use crate::Did::{self, *};
use crate::{Arm, condition, flags_word, ra, rd, rm, rn, sf, slow};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::table::{field, field_s};

pub fn address(a: &mut Arm, c: u32) -> Did {
    let n = field_s(c, 5, 19) << 2 | field(c, 29, 2) as i64;
    let v = if c >> 31 != 0 { (a.pc & !0xfff).wrapping_add((n << 12) as u64) } else { a.pc.wrapping_add(n as u64) };
    a.set(rd(c), Val::C(v));
    Next
}

/// `a + b` or `a - b`; with flags the result may be thrown away (31), without them 31 is the stack if `sp`.
fn add(a: &mut Arm, c: u32, x: Val, y: Val, sp: bool) -> Did {
    let (size, sub, flags) = (sf(c), c >> 30 & 1 != 0, c >> 29 & 1 != 0);
    let v = a.b.bin_f(if sub { Bin::Sub } else { Bin::Add }, size, x, y, if flags { Fl::Set } else { Fl::Keep });
    if flags && !sub {
        a.turn_carry();
    }
    if sp && !flags { a.b.set(rd(c) as u8, v) } else { a.set(rd(c), v) }
    Next
}

pub fn add_number(a: &mut Arm, c: u32) -> Did {
    let n = (field(c, 10, 12) as u64) << (12 * field(c, 22, 1));
    let x = a.rs(rn(c));
    if n == 0 && sf(c) == B4 && c >> 29 & 1 == 0 {
        // A move, that cleans what is above.
        let v = a.b.ext(x, B4, false, false);
        a.b.set(rd(c) as u8, v);
        return Next;
    }
    add(a, c, x, Val::C(n), true)
}

/// Moved by a number: left, right, right with sign, around.
fn moved(a: &mut Arm, v: Val, size: Size, kind: u32, n: u32) -> Val {
    if n == 0 { v } else { a.b.bin([Bin::Shl, Bin::Shr, Bin::Sar, Bin::Ror][kind as usize], size, v, Val::C(n as u64)) }
}

pub fn add_moved(a: &mut Arm, c: u32) -> Did {
    let (kind, n) = (field(c, 22, 2), field(c, 10, 6));
    if kind == 3 || (sf(c) == B4 && n > 31) {
        return Unknown;
    }
    let (x, y) = (a.r(rn(c)), a.r(rm(c)));
    let y = moved(a, y, sf(c), kind, n);
    add(a, c, x, y, false)
}

/// One with fewer bytes, to 64 bits.
pub(crate) fn extended(a: &mut Arm, v: Val, option: u32) -> Val {
    a.b.ext(v, (option & 3) as Size, option & 4 != 0, false)
}

pub fn add_extended(a: &mut Arm, c: u32) -> Did {
    let n = field(c, 10, 3);
    if n > 4 {
        return Unknown;
    }
    let (x, y) = (a.rs(rn(c)), a.r(rm(c)));
    let y = extended(a, y, field(c, 13, 3));
    let y = moved(a, y, B8, 0, n);
    add(a, c, x, y, true)
}

/// The number that a logical operation has written in thirteen bits.
pub(crate) fn bits_of(n: u32, around: u32, ones: u32, wide: bool) -> Option<u64> {
    let len = 31u32.checked_sub((n << 6 | !ones & 0x3f).leading_zeros())?;
    if len == 0 || (!wide && n != 0) {
        return None;
    }
    let size = 1u32 << len;
    let (s, r) = (ones & (size - 1), around & (size - 1));
    if s == size - 1 {
        return None;
    }
    let one = (1u64 << (s + 1)) - 1;
    let whole = if r == 0 { one } else { (one >> r | one << (size - r)) & (u64::MAX >> (64 - size)) };
    let mut v = whole;
    let mut at = size;
    while at < 64 {
        v |= v << at;
        at *= 2;
    }
    Some(if wide { v } else { v as u32 as u64 })
}

fn logical(a: &mut Arm, c: u32, x: Val, y: Val, sp: bool) -> Did {
    let op = field(c, 29, 2);
    let v = a.b.bin_f([Bin::And, Bin::Or, Bin::Xor, Bin::And][op as usize], sf(c), x, y, if op == 3 { Fl::Set } else { Fl::Keep });
    if op == 3 {
        // C is 0, that is kept turned.
        a.b.put(Op::Carry { how: 1 });
    }
    if sp && op != 3 { a.b.set(rd(c) as u8, v) } else { a.set(rd(c), v) }
    Next
}

pub fn logic_number(a: &mut Arm, c: u32) -> Did {
    let Some(n) = bits_of(field(c, 22, 1), field(c, 16, 6), field(c, 10, 6), sf(c) == B8) else { return Unknown };
    let x = a.r(rn(c));
    logical(a, c, x, Val::C(n), true)
}

pub fn logic(a: &mut Arm, c: u32) -> Did {
    let n = field(c, 10, 6);
    if sf(c) == B4 && n > 31 {
        return Unknown;
    }
    let y = a.r(rm(c));
    let mut y = moved(a, y, sf(c), field(c, 22, 2), n);
    if c >> 21 & 1 != 0 {
        y = a.b.un(Un::Not, sf(c), y);
    }
    let x = a.r(rn(c));
    // `mov`
    if field(c, 29, 2) == 1 && x == ZERO {
        let y = if sf(c) == B4 { a.b.ext(y, B4, false, false) } else { y };
        a.set(rd(c), y);
        return Next;
    }
    logical(a, c, x, y, false)
}

pub fn move_number(a: &mut Arm, c: u32) -> Did {
    let (at, n) = (field(c, 21, 2) * 16, field(c, 5, 16) as u64);
    let size = sf(c);
    if size == B4 && at > 16 {
        return Unknown;
    }
    let v = match field(c, 29, 2) {
        0 => Val::C(!(n << at) & mask(size)),
        2 => Val::C(n << at),
        3 => {
            let x = a.r(rd(c));
            let x = a.b.bin(Bin::And, size, x, Val::C(!(0xffff << at) & mask(size)));
            a.b.bin(Bin::Or, size, x, Val::C(n << at))
        }
        _ => return Unknown,
    };
    a.set(rd(c), v);
    Next
}

pub fn field_of(a: &mut Arm, c: u32) -> Did {
    let (size, op, r, s) = (sf(c), field(c, 29, 2), field(c, 16, 6), field(c, 10, 6));
    let bits = 8u32 << size;
    if op == 3 || field(c, 22, 1) != (size == B8) as u32 || r >= bits || s >= bits {
        return Unknown;
    }
    let x = a.r(rn(c));
    let n = |n: u32| Val::C(n as u64);
    let ones = |n: u32| u64::MAX >> (64 - n);
    let b = &mut *a.b;
    let v = match op {
        0 => match (r, s) {
            (0, 7) => b.ext(x, B1, true, size == B4),
            (0, 15) => b.ext(x, B2, true, size == B4),
            (0, 31) if size == B8 => b.ext(x, B4, true, false),
            _ if s == bits - 1 => b.bin(Bin::Sar, size, x, n(r)),
            _ => {
                let x = b.bin(Bin::Shl, size, x, n(bits - 1 - s));
                if s >= r { b.bin(Bin::Sar, size, x, n(bits - 1 - s + r)) } else { b.bin(Bin::Sar, size, x, n(r - s - 1)) }
            }
        },
        2 => match (r, s) {
            (0, 7) => b.ext(x, B1, false, false),
            (0, 15) => b.ext(x, B2, false, false),
            (0, 31) => b.ext(x, B4, false, false),
            _ if s == bits - 1 => b.bin(Bin::Shr, size, x, n(r)),
            _ if s + 1 == r => b.bin(Bin::Shl, size, x, n(bits - r)),
            _ if s >= r => {
                let x = b.bin(Bin::Shr, size, x, n(r));
                b.bin(Bin::And, size, x, Val::C(ones(s - r + 1)))
            }
            _ if s < 32 => {
                let x = b.bin(Bin::And, B4, x, Val::C(ones(s + 1)));
                b.bin(Bin::Shl, size, x, n(bits - r))
            }
            _ => {
                let x = b.bin(Bin::Shl, size, x, n(bits - 1 - s));
                b.bin(Bin::Shr, size, x, n(r - s - 1))
            }
        },
        _ => {
            let old = if rd(c) == 31 { ZERO } else { b.get(rd(c) as u8) };
            let (v, what) = if s >= r {
                (b.bin(Bin::Shr, size, x, n(r)), ones(s - r + 1))
            } else {
                (b.bin(Bin::Shl, size, x, n(bits - r)), ones(s + 1) << (bits - r))
            };
            let v = b.bin(Bin::And, size, v, Val::C(what));
            let old = b.bin(Bin::And, size, old, Val::C(!what & mask(size)));
            b.bin(Bin::Or, size, old, v)
        }
    };
    a.set(rd(c), v);
    Next
}

pub fn extract(a: &mut Arm, c: u32) -> Did {
    let (size, n) = (sf(c), field(c, 10, 6));
    if field(c, 22, 1) != (size == B8) as u32 || (size == B4 && n > 31) {
        return Unknown;
    }
    let (hi, lo) = (a.r(rn(c)), a.r(rm(c)));
    let v = if rn(c) == rm(c) {
        a.b.bin(Bin::Ror, size, hi, Val::C(n as u64))
    } else {
        let d = a.b.tmp();
        a.b.put(Op::Pair { left: false, size, d, hi, lo, n: Val::C(n as u64), f: Fl::Keep });
        Val::T(d)
    };
    a.set(rd(c), v);
    Next
}

pub fn add_carry(a: &mut Arm, c: u32) -> Did {
    let (sub, flags) = (c >> 30 & 1 != 0, c >> 29 & 1 != 0);
    let (x, y) = (a.r(rn(c)), a.r(rm(c)));
    let f = if flags { Fl::Set } else { Fl::Keep };
    let v = if sub {
        a.b.bin_f(Bin::Sbb, sf(c), x, y, f)
    } else {
        a.turn_carry();
        let v = a.b.bin_f(Bin::Adc, sf(c), x, y, f);
        a.turn_carry();
        v
    };
    a.set(rd(c), v);
    Next
}

pub fn compare_if(a: &mut Arm, c: u32) -> Did {
    let x = a.r(rn(c));
    let y = if c >> 11 & 1 != 0 { Val::C(rm(c) as u64) } else { a.r(rm(c)) };
    let sub = c >> 30 & 1 != 0;
    match condition(field(c, 12, 4)) {
        Some(cc) => a.b.put(Op::Again { cc, add: !sub, size: sf(c), a: x, b: y, other: flags_word(c & 15) }),
        None => {
            a.b.bin_f(if sub { Bin::Sub } else { Bin::Add }, sf(c), x, y, Fl::Set);
            if !sub {
                a.turn_carry();
            }
        }
    }
    Next
}

pub fn select(a: &mut Arm, c: u32) -> Did {
    let size = sf(c);
    let (x, y) = (a.r(rn(c)), a.r(rm(c)));
    let (invert, more) = (c >> 30 & 1 != 0, c >> 10 & 1 != 0);
    let y = if y == ZERO {
        // What makes `cset` and `csetm`.
        Val::C(match (invert, more) {
            (false, false) => 0,
            (true, false) => mask(size),
            (false, true) => 1,
            (true, true) => 0,
        })
    } else {
        match (invert, more) {
            (false, false) => y,
            (false, true) => a.b.bin(Bin::Add, size, y, Val::C(1)),
            (true, false) => a.b.un(Un::Not, size, y),
            (true, true) => a.b.un(Un::Neg, size, y),
        }
    };
    let clean = |a: &mut Arm, v: Val| if size == B4 { a.b.ext(v, B4, false, false) } else { v };
    let v = match condition(field(c, 12, 4)) {
        None => clean(a, x),
        Some(cc) if x == ZERO && y == Val::C(1) => a.b.cond(cc ^ 1),
        Some(cc) => {
            let v = a.b.pick(cc, x, y);
            clean(a, v)
        }
    };
    a.set(rd(c), v);
    Next
}

pub fn two(a: &mut Arm, c: u32) -> Did {
    let (size, op) = (sf(c), field(c, 10, 6));
    let (x, y) = (a.r(rn(c)), a.r(rm(c)));
    let v = match op {
        2 | 3 => {
            let q = a.b.tmp();
            a.b.put(Op::Quot { sign: op == 3, size, q, a: x, by: y });
            Val::T(q)
        }
        8..=11 => a.b.bin([Bin::Shl, Bin::Shr, Bin::Sar, Bin::Ror][op as usize - 8], size, x, y),
        // The bit 31 says how many bytes only for the last one.
        16..=23 if (op & 3 == 3) == (size == B8) => a.b.call(slow::crc, [x, y, Val::C(op as u64)], false, false),
        _ => return Unknown,
    };
    a.set(rd(c), v);
    Next
}

/// Pairs of groups of bits change places.
fn swapped(b: &mut Build, size: Size, v: Val, low: u64, n: u64) -> Val {
    let m = Val::C(low & mask(size));
    let x = b.bin(Bin::Shr, size, v, Val::C(n));
    let x = b.bin(Bin::And, size, x, m);
    let y = b.bin(Bin::And, size, v, m);
    let y = b.bin(Bin::Shl, size, y, Val::C(n));
    b.bin(Bin::Or, size, x, y)
}

pub fn one(a: &mut Arm, c: u32) -> Did {
    let size = sf(c);
    let x = a.r(rn(c));
    let b = &mut *a.b;
    let v = match field(c, 10, 3) | field(c, 13, 3) << 3 {
        0 => {
            let v = b.un(Un::Bswap, size, x);
            let v = swapped(b, size, v, 0x0f0f_0f0f_0f0f_0f0f, 4);
            let v = swapped(b, size, v, 0x3333_3333_3333_3333, 2);
            swapped(b, size, v, 0x5555_5555_5555_5555, 1)
        }
        1 => swapped(b, size, x, 0x00ff_00ff_00ff_00ff, 8),
        2 if size == B4 => b.un(Un::Bswap, B4, x),
        2 => {
            let v = b.un(Un::Bswap, B8, x);
            b.bin(Bin::Ror, B8, v, Val::C(32))
        }
        3 if size == B8 => b.un(Un::Bswap, B8, x),
        4 => b.un(Un::Clz, size, x),
        5 => {
            let s = b.bin(Bin::Sar, size, x, Val::C(1));
            let v = b.bin(Bin::Xor, size, x, s);
            let v = b.un(Un::Clz, size, v);
            b.bin(Bin::Sub, size, v, Val::C(1))
        }
        _ => return Unknown,
    };
    a.set(rd(c), v);
    Next
}

pub fn three(a: &mut Arm, c: u32) -> Did {
    let (size, op, less) = (sf(c), field(c, 21, 3), c >> 15 & 1 != 0);
    let (mut x, mut y, z) = (a.r(rn(c)), a.r(rm(c)), a.r(ra(c)));
    let b = &mut *a.b;
    match op {
        0 => {}
        1 | 5 if size == B8 => {
            x = b.ext(x, B4, op == 1, false);
            y = b.ext(y, B4, op == 1, false);
        }
        2 | 6 if size == B8 && !less => {
            let (lo, hi) = (b.tmp(), b.tmp());
            b.put(Op::Wide { sign: op == 2, size: B8, lo, hi, a: x, b: y, f: Fl::Keep });
            a.set(rd(c), Val::T(hi));
            return Next;
        }
        _ => return Unknown,
    }
    let v = b.bin(Bin::Mul, size, x, y);
    let v = match (z, less) {
        (ZERO, false) => v,
        (ZERO, true) => b.un(Un::Neg, size, v),
        _ => b.bin(if less { Bin::Sub } else { Bin::Add }, size, z, v),
    };
    a.set(rd(c), v);
    Next
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_of_the_logical_ones() {
        assert_eq!(bits_of(1, 0, 0, true), Some(1));
        assert_eq!(bits_of(0, 0, 0b111100, true), Some(0x5555_5555_5555_5555));
        assert_eq!(bits_of(0, 0, 7, false), Some(0xff));
        assert_eq!(bits_of(1, 60, 59, true), Some(0xffff_ffff_ffff_fff0));
        assert_eq!(bits_of(1, 0, 63, true), None);
        assert_eq!(bits_of(0, 0, 63, true), None);
        assert_eq!(bits_of(1, 0, 0, false), None);
    }
}
