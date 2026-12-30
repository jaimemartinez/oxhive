// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C4.1 and C7.2
//! Vectors: those that the node has nearly the same. All the others are done in [`crate::slow`], that knows them all.
use crate::Did::{self, *};
use crate::memory::{all, get_lane, put_lane};
use crate::point::{MOVE_LOW, number_of};
use crate::{Arm, QC, rd, rm, rn};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::table::field;

const AND: Vop = Vop(0x66, 1, 0xdb);
/// `!a & b`
const AND_NOT: Vop = Vop(0x66, 1, 0xdf);
const OR: Vop = Vop(0x66, 1, 0xeb);
const XOR: Vop = Vop(0x66, 1, 0xef);
const JOIN_LOW: Vop = Vop(0x66, 1, 0x6c);
const JOIN_HIGH: Vop = Vop(0x66, 1, 0x6d);
const PACK: Vop = Vop(0x66, 1, 0x67);

/// Only the low 64 bits.
pub(crate) fn half(a: &mut Arm, v: Val) -> Val {
    a.b.vec(MOVE_LOW, v, v)
}

fn finish(a: &mut Arm, c: u32, v: Val) -> Did {
    let v = if c >> 30 & 1 != 0 { v } else { half(a, v) };
    a.set_v(rd(c), v);
    Next
}

fn ones(a: &mut Arm) -> Val {
    let z = a.zeros();
    a.b.vec(Vop(0x66, 1, 0x76), z, z)
}

fn not(a: &mut Arm, v: Val) -> Val {
    let o = ones(a);
    a.b.vec(XOR, v, o)
}

/// The same 64 bits twice.
fn constant(a: &mut Arm, v: u64) -> Val {
    if v == 0 {
        return a.zeros();
    }
    let v = a.b.to_vec(Val::C(v), true);
    a.b.vec_n(Vop(0x66, 1, 0x70), v, v, 0x44)
}

/// The operation of x86 for each size of element: 0 if there is none; from 0x100 on it is of the third map.
fn by_size(list: [u16; 4], size: u32) -> Option<Vop> {
    match list[size as usize] {
        0 => None,
        n if n < 0x100 => Some(Vop(0x66, 1, n as u8)),
        n => Some(Vop(0x66, 2, n as u8)),
    }
}

const ADD: [u16; 4] = [0xfc, 0xfd, 0xfe, 0xd4];
const SUB: [u16; 4] = [0xf8, 0xf9, 0xfa, 0xfb];
const SAME: [u16; 4] = [0x74, 0x75, 0x76, 0x129];
const GREATER: [u16; 4] = [0x64, 0x65, 0x66, 0x237];
const MOST: [[u16; 4]; 2] = [[0x13c, 0xee, 0x13d, 0], [0xde, 0x13e, 0x13f, 0]];
const LEAST: [[u16; 4]; 2] = [[0x138, 0xea, 0x139, 0], [0xda, 0x13a, 0x13b, 0]];

pub fn same(a: &mut Arm, c: u32) -> Did {
    let (q, u, size, op) = (c >> 30 & 1 != 0, field(c, 29, 1), field(c, 22, 2), field(c, 11, 5));
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let v = match op {
        3 => match u << 2 | size {
            0 => a.b.vec(AND, x, y),
            1 => a.b.vec(AND_NOT, y, x),
            2 if rn(c) == rm(c) => x,
            2 => a.b.vec(OR, x, y),
            3 => {
                let y = not(a, y);
                a.b.vec(OR, x, y)
            }
            4 if rn(c) == rm(c) => a.zeros(),
            4 => a.b.vec(XOR, x, y),
            n => {
                // `d ^ ((d ^ other) & mask)`, in the three.
                let d = a.v(rd(c));
                let (mask, base, other) = if n == 5 { (d, y, x) } else { (y, d, x) };
                let v = a.b.vec(XOR, base, other);
                let v = a.b.vec(if n == 7 { AND_NOT } else { AND }, if n == 7 { mask } else { v }, if n == 7 { v } else { mask });
                a.b.vec(XOR, v, base)
            }
        },
        16 => a.b.vec(by_size(if u == 0 { ADD } else { SUB }, size).unwrap(), x, y),
        17 if u == 1 => a.b.vec(by_size(SAME, size).unwrap(), x, y),
        17 => {
            let v = if rn(c) == rm(c) { x } else { a.b.vec(AND, x, y) };
            let z = a.zeros();
            let v = a.b.vec(by_size(SAME, size).unwrap(), v, z);
            not(a, v)
        }
        6 if u == 0 && size < 3 => a.b.vec(by_size(GREATER, size).unwrap(), x, y),
        7 if u == 0 && size < 3 => {
            let v = a.b.vec(by_size(GREATER, size).unwrap(), y, x);
            not(a, v)
        }
        6 | 7 if u == 1 && size < 3 => {
            // `x >= y` is that the most is `x`.
            let (p, r) = if op == 7 { (x, y) } else { (y, x) };
            let v = a.b.vec(by_size(MOST[1], size).unwrap(), p, r);
            let v = a.b.vec(by_size(SAME, size).unwrap(), v, p);
            if op == 7 { v } else { not(a, v) }
        }
        12 if size < 3 => a.b.vec(by_size(MOST[u as usize], size).unwrap(), x, y),
        13 if size < 3 => a.b.vec(by_size(LEAST[u as usize], size).unwrap(), x, y),
        18 | 19 if (size == 1 || size == 2) && (op == 18 || u == 0) => {
            let v = a.b.vec(by_size([0, 0xd5, 0x140, 0], size).unwrap(), x, y);
            if op == 19 {
                v
            } else {
                let d = a.v(rd(c));
                a.b.vec(by_size(if u == 0 { ADD } else { SUB }, size).unwrap(), d, v)
            }
        }
        1 | 5 if size < 2 => {
            let v = a.b.vec(Vop(0x66, 1, [[0xec, 0xe8], [0xdc, 0xd8]][u as usize][(op == 5) as usize] + size as u8), x, y);
            // QC, if it is not what comes out without limits.
            let w = a.b.vec(by_size(if op == 1 { ADD } else { SUB }, size).unwrap(), x, y);
            let w = a.b.vec(XOR, w, v);
            let w = if q { a.b.vec(Vop(0x66, 1, 0x63), w, w) } else { w };
            let (w, had) = (a.b.from_vec(w, true), a.b.get(QC));
            let now = a.b.bin(Bin::Or, B8, had, w);
            a.b.set(QC, now);
            v
        }
        20 | 21 | 23 if size == 0 && (u == 1 || op == 23) => {
            // Pairs of bytes: those that are even and those that are not, in lanes of 16, and together again.
            if op == 23 && u == 1 {
                return a.slow(c);
            }
            let (x, y) = if q { (x, y) } else { (a.b.vec(JOIN_LOW, x, y), ZERO) };
            let mut m = ones(a);
            m = a.b.vec_s(0x71, 2, m, 8);
            let mut pairs = |v: Val| {
                let even = a.b.vec(AND, v, m);
                let odd = a.b.vec_s(0x71, 2, v, 8);
                let v = a.b.vec(Vop(0x66, 1, [0xde, 0xda, 0, 0xfc][op as usize - 20]), even, odd);
                if op == 23 { a.b.vec(AND, v, m) } else { v }
            };
            let v = pairs(x);
            let w = if q { pairs(y) } else { v };
            a.b.vec(PACK, v, w)
        }
        23 if u == 0 => {
            let (x, y) = if q { (x, y) } else { (a.b.vec(JOIN_LOW, x, y), ZERO) };
            if size == 3 {
                if !q {
                    return Unknown;
                }
                let (l, h) = (a.b.vec(JOIN_LOW, x, y), a.b.vec(JOIN_HIGH, x, y));
                a.b.vec(Vop(0x66, 1, 0xd4), l, h)
            } else {
                a.b.vec(Vop(0x66, 2, size as u8), x, if q { y } else { x })
            }
        }
        24..=31 if a.careful => return a.slow(c),
        24..=31 if q || size & 1 == 0 => {
            let k = if size & 1 != 0 { 0x66 } else { 0 };
            let (x, y) = if q { (x, y) } else { (half(a, x), half(a, y)) };
            match (op, u, size >> 1) {
                (26, 0, 0) => a.b.vec(Vop(k, 1, 0x58), x, y),
                (26, 0, 1) => a.b.vec(Vop(k, 1, 0x5c), x, y),
                (27, 1, 0) => a.b.vec(Vop(k, 1, 0x59), x, y),
                // By zero, in the lanes that are not there, it would say that something was wrong.
                (31, 1, 0) if q => a.b.vec(Vop(k, 1, 0x5e), x, y),
                (28, 0, 0) => a.b.vec_n(Vop(k, 1, 0xc2), x, y, 0),
                (28, 1, 0) => a.b.vec_n(Vop(k, 1, 0xc2), y, x, 2),
                (28, 1, 1) => a.b.vec_n(Vop(k, 1, 0xc2), y, x, 1),
                (25, 0, s) if a.fma => {
                    let (z, d) = (a.v(rd(c)), a.b.tmp());
                    let z = if q { z } else { half(a, z) };
                    a.b.put(Op::Fused { d, a: x, b: y, c: z, less_product: s == 1, less_sum: false, wide: k != 0, all: true, odd: true });
                    Val::T(d)
                }
                _ => return a.slow(c),
            }
        }
        _ => return a.slow(c),
    };
    finish(a, c, v)
}

pub fn copy(a: &mut Arm, c: u32) -> Did {
    let (q, five) = (c >> 30 & 1 != 0, field(c, 16, 5));
    let size = five.trailing_zeros();
    if size > 3 {
        return Unknown;
    }
    let (n, size) = (five >> (size + 1), size as Size);
    match field(c, 11, 4) {
        // An element, or a whole register, everywhere.
        0 | 1 if q || size < B8 => {
            let x = if c >> 11 & 1 != 0 {
                a.r(rn(c))
            } else {
                let v = a.v(rn(c));
                get_lane(a, v, size, n)
            };
            let v = all(a, x, size, q);
            a.set_v(rd(c), v);
            Next
        }
        3 if q => {
            let (v, x) = (a.v(rd(c)), a.r(rn(c)));
            let v = put_lane(a, v, x, size, n);
            a.set_v(rd(c), v);
            Next
        }
        op @ (5 | 7) => {
            let v = a.v(rn(c));
            let v = get_lane(a, v, size, n);
            let v = a.b.ext(v, size, op == 5, op == 5 && !q);
            a.set(rd(c), v);
            Next
        }
        _ => Unknown,
    }
}

pub fn insert(a: &mut Arm, c: u32) -> Did {
    let five = field(c, 16, 5);
    let size = five.trailing_zeros();
    if size > 3 {
        return Unknown;
    }
    let (v, d) = (a.v(rn(c)), a.v(rd(c)));
    let x = get_lane(a, v, size as Size, field(c, 11, 4) >> size);
    let v = put_lane(a, d, x, size as Size, five >> (size + 1));
    a.set_v(rd(c), v);
    Next
}

pub fn copy_one(a: &mut Arm, c: u32) -> Did {
    let five = field(c, 16, 5);
    let size = five.trailing_zeros();
    if size > 3 {
        return Unknown;
    }
    let v = a.v(rn(c));
    let x = get_lane(a, v, size as Size, five >> (size + 1));
    let x = a.b.ext(x, size as Size, false, false);
    let v = a.b.to_vec(x, true);
    a.set_v(rd(c), v);
    Next
}

pub fn permute(a: &mut Arm, c: u32) -> Did {
    let (q, size, op) = (c >> 30 & 1 != 0, field(c, 22, 2), field(c, 12, 3));
    if size == 3 && !q {
        return Unknown;
    }
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let v = match (op, size) {
        (1..=3, 3) => a.b.vec(JOIN_LOW, x, y),
        (5..=7, 3) => a.b.vec(JOIN_HIGH, x, y),
        (3, _) => a.b.vec(Vop(0x66, 1, 0x60 + size as u8), x, y),
        (7, _) if q => a.b.vec(Vop(0x66, 1, 0x68 + size as u8), x, y),
        (7, _) => {
            let v = a.b.vec(Vop(0x66, 1, 0x60 + size as u8), x, y);
            a.b.vec_s(0x73, 3, v, 8)
        }
        _ => return a.slow(c),
    };
    finish(a, c, v)
}

pub fn extract(a: &mut Arm, c: u32) -> Did {
    let (q, n) = (c >> 30 & 1 != 0, field(c, 11, 4) as u8);
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let v = if q {
        a.b.vec_n(Vop(0x66, 3, 0x0f), y, x, n)
    } else {
        if n > 7 {
            return Unknown;
        }
        let v = a.b.vec(JOIN_LOW, x, y);
        a.b.vec_s(0x73, 3, v, n)
    };
    finish(a, c, v)
}

/// Shifts by a number, and those that only have a number.
pub fn moved(a: &mut Arm, c: u32) -> Did {
    let (q, u, h, op) = (c >> 30 & 1 != 0, field(c, 29, 1), field(c, 19, 4), field(c, 11, 5));
    if h == 0 {
        return number(a, c, q, u);
    }
    let size = 31 - h.leading_zeros();
    let bits = 8 << size;
    let n = field(c, 16, 7);
    let (left, right) = (n - bits, 2 * bits - n);
    let x = a.v(rn(c));
    let of = [0, 0x71, 0x72, 0x73][size as usize];
    let v = match (op, u) {
        (10, 0) if size == 3 && !q => return Unknown,
        (10, 0) if size > 0 => a.b.vec_s(of, 6, x, left as u8),
        (10, 0) => {
            let v = a.b.vec_s(0x71, 6, x, left as u8);
            let m = constant(a, 0x0101_0101_0101_0101 * (0xff << left & 0xff));
            a.b.vec(AND, v, m)
        }
        (0, _) if size == 3 && !q => return Unknown,
        (0, 1) if size > 0 => a.b.vec_s(of, 2, x, right as u8),
        (0, 1) => {
            let v = a.b.vec_s(0x71, 2, x, right as u8);
            let m = constant(a, 0x0101_0101_0101_0101 * (0xff >> right));
            a.b.vec(AND, v, m)
        }
        (0, 0) if size == 1 || size == 2 => a.b.vec_s(of, 4, x, right as u8),
        // To twice the size.
        (20, _) if size < 3 => {
            let x = if q { a.b.vec_s(0x73, 3, x, 8) } else { x };
            let v = a.b.vec(Vop(0x66, 2, [[0x20, 0x23, 0x25], [0x30, 0x33, 0x35]][u as usize][size as usize]), x, x);
            let v = if left == 0 { v } else { a.b.vec_s(0x71 + size as u8, 6, v, left as u8) };
            a.set_v(rd(c), v);
            return Next;
        }
        // To half of it.
        (16, 0) if size == 0 => {
            let v = a.b.vec_s(0x71, 2, x, right as u8);
            return narrow(a, c, v);
        }
        _ => return a.slow(c),
    };
    finish(a, c, v)
}

/// The low byte of each two, to the lower half or to the upper one.
fn narrow(a: &mut Arm, c: u32, v: Val) -> Did {
    let m = ones(a);
    let m = a.b.vec_s(0x71, 2, m, 8);
    let v = a.b.vec(AND, v, m);
    let v = a.b.vec(PACK, v, v);
    upper(a, c, v)
}

fn upper(a: &mut Arm, c: u32, v: Val) -> Did {
    if c >> 30 & 1 != 0 {
        let d = a.v(rd(c));
        let v = a.b.vec(JOIN_LOW, d, v);
        a.set_v(rd(c), v);
        return Next;
    }
    finish(a, c, v)
}

fn number(a: &mut Arm, c: u32, q: bool, op: u32) -> Did {
    let (mode, n) = (field(c, 12, 4), (field(c, 16, 3) << 5 | field(c, 5, 5)) as u64);
    if c >> 11 & 1 != 0 {
        return a.slow(c);
    }
    let twice = |v: u64| v | v << 32;
    let four = |v: u64| twice(v | v << 16);
    let v = match mode {
        0..=7 => twice(n << (8 * (mode >> 1))),
        8..=11 => four(n << (8 * (mode >> 1 & 1))),
        12 => twice(n << 8 | 0xff),
        13 => twice(n << 16 | 0xffff),
        14 if op == 0 => four(n | n << 8),
        14 => (0..8).fold(0, |v, i| if n >> i & 1 != 0 { v | 0xff << (8 * i) } else { v }),
        _ if op == 0 => twice(number_of(n as u32, false)),
        _ if q => number_of(n as u32, true),
        _ => return Unknown,
    };
    let v = if mode < 12 && mode & 1 != 0 {
        // With what there was: `orr`, `bic`.
        let d = a.v(rd(c));
        let k = constant(a, v);
        if op == 0 { a.b.vec(OR, d, k) } else { a.b.vec(AND_NOT, k, d) }
    } else {
        let v = if op == 1 && mode < 14 { !v } else { v };
        if !q {
            let v = a.b.to_vec(Val::C(v), true);
            a.set_v(rd(c), v);
            return Next;
        }
        constant(a, v)
    };
    finish(a, c, v)
}

pub fn one(a: &mut Arm, c: u32) -> Did {
    let (q, u, size, op) = (c >> 30 & 1 != 0, field(c, 29, 1), field(c, 22, 2), field(c, 12, 5));
    let x = a.v(rn(c));
    if size == 3 && !q {
        return a.slow(c);
    }
    let v = match (op, u) {
        (8, 0) if size < 3 => {
            let z = a.zeros();
            a.b.vec(by_size(GREATER, size).unwrap(), x, z)
        }
        (10, 0) if size < 3 => {
            let z = a.zeros();
            a.b.vec(by_size(GREATER, size).unwrap(), z, x)
        }
        (8, 1) if size < 3 => {
            let z = a.zeros();
            let v = a.b.vec(by_size(GREATER, size).unwrap(), z, x);
            not(a, v)
        }
        (9, 0) => {
            let z = a.zeros();
            a.b.vec(by_size(SAME, size).unwrap(), x, z)
        }
        (11, 0) if size < 3 => a.b.vec(Vop(0x66, 2, 0x1c + size as u8), x, x),
        (11, 1) => {
            let z = a.zeros();
            a.b.vec(by_size(SUB, size).unwrap(), z, x)
        }
        (5, 1) if size == 0 => not(a, x),
        (18, 0) if size == 0 => return narrow(a, c, x),
        (18, 0) if size == 2 => {
            let v = a.b.vec_n(Vop(0x66, 1, 0x70), x, x, 0x88);
            return upper(a, c, v);
        }
        (15, _) if size >= 2 => {
            let bit = if size == 3 { 1 << 63 } else { 0x8000_0000_8000_0000 };
            let m = constant(a, if u == 0 { !bit } else { bit });
            a.b.vec(if u == 0 { AND } else { XOR }, x, m)
        }
        _ => return a.slow(c),
    };
    finish(a, c, v)
}
