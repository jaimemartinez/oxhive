// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C4.1.96 and C7.2
//! All the operations of vectors and of numbers with a point, element by element. They are right before they are fast: those that are used often are in [`crate::vector`] and [`crate::point`], and what these two do not know comes here.
#![allow(unsafe_code)]
use crate::number::{self, INVALID, Round, SMALL, Two, Way, from_whole};
use crate::{FLUSHED, FPCR, MIDDLE, QC, V, ra, rd, rm, rn};
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::table::field;
use std::cmp::Ordering::{Equal, Greater, Less};

type Vector = [u64; 2];

/// Reads an element of `8 << size` bits.
fn get(v: &Vector, size: u32, i: usize) -> u64 {
    let per = 8usize >> size;
    let bits = 8 << size;
    let w = v[i / per] >> (i % per * bits);
    if bits == 64 { w } else { w & ((1 << bits) - 1) }
}
fn put(v: &mut Vector, size: u32, i: usize, x: u64) {
    let per = 8usize >> size;
    let bits = 8 << size;
    let (m, at) = (u64::MAX >> (64 - bits), i % per * bits);
    let w = &mut v[i / per];
    *w = *w & !(m << at) | (x & m) << at;
}
fn signed(size: u32, x: u64) -> i128 {
    let n = 64 - (8 << size);
    ((x << n) as i64 >> n) as i128
}
fn number(size: u32, x: u64, u: bool) -> i128 {
    if u { x as i128 } else { signed(size, x) }
}

struct Cpu<'a> {
    v: &'a mut [Vector],
    x: &'a mut [u64],
    way: Way,
    full: bool,
}

impl Cpu<'_> {
    /// The nearest that fits, and QC if it was another.
    fn fit(&mut self, size: u32, v: i128, u: bool) -> u64 {
        let bits = 8u32 << size;
        let (least, most) = if u { (0, (1i128 << bits) - 1) } else { (-(1i128 << (bits - 1)), (1i128 << (bits - 1)) - 1) };
        let w = v.clamp(least, most);
        self.full |= w != v;
        w as u64
    }

    fn set(&mut self, d: u32, v: Vector) {
        self.v[d as usize] = v;
    }

    /// Left, or right if it is less than zero, by the low byte of `by`.
    fn moved(&mut self, size: u32, x: i128, by: i32, u: bool, fits: bool, round: bool) -> u64 {
        let bits = 8i32 << size;
        if by < 0 {
            let n = (-by).min(127) as u32;
            let x = if round { x + (1i128 << (n.min(100) - 1)) } else { x };
            return (x >> n) as u64;
        }
        if fits {
            let v = if x == 0 { 0 } else if by >= bits { if x > 0 { i128::MAX } else { i128::MIN } } else { x << by };
            return self.fit(size, v, u);
        }
        if by >= bits { 0 } else { (x << by) as u64 }
    }

    /// Of two whole numbers.
    fn whole(&mut self, op: u32, u: bool, size: u32, a: u64, b: u64, d: u64) -> Option<u64> {
        let (x, y) = (number(size, a, u), number(size, b, u));
        let is = |c: bool| if c { u64::MAX } else { 0 };
        let by = b as u8 as i8 as i32;
        Some(match op {
            0 => ((x + y) >> 1) as u64,
            1 => self.fit(size, x + y, u),
            2 => ((x + y + 1) >> 1) as u64,
            4 => ((x - y) >> 1) as u64,
            5 => self.fit(size, x - y, u),
            6 => is(x > y),
            7 => is(x >= y),
            8..=11 => self.moved(size, x, by, u, op & 1 != 0, op & 2 != 0),
            12 | 20 => x.max(y) as u64,
            13 | 21 => x.min(y) as u64,
            14 => (x - y).unsigned_abs() as u64,
            15 => d.wrapping_add((x - y).unsigned_abs() as u64),
            16 | 23 => if u && op == 16 { a.wrapping_sub(b) } else { a.wrapping_add(b) },
            17 => is(if u { a == b } else { a & b != 0 }),
            18 if u => d.wrapping_sub(a.wrapping_mul(b)),
            18 => d.wrapping_add(a.wrapping_mul(b)),
            19 if u => polynomial(a, b),
            19 => a.wrapping_mul(b),
            22 => {
                let (x, y) = (signed(size, a), signed(size, b));
                let more = if u { 1 << ((8 << size) - 1) } else { 0 };
                self.fit(size, (2 * x * y + more) >> (8 << size), false)
            }
            _ => return None,
        })
    }

    /// Of two numbers with a point; `op` has U, the bit a and the opcode.
    fn point(&mut self, op: u32, s: u32, a: u64, b: u64, d: u64) -> Option<u64> {
        let w = self.way;
        let off = |v: u64| v & !(1 << ((8 << s) - 1));
        let minus = 1 << ((8 << s) - 1);
        let is = |c: bool| if c { u64::MAX } else { 0 };
        let two = |t: Two| Some(w.two(t, s, a, b));
        match op {
            0x18 | 0x58 => two(Two::MaxNumber),
            0x38 | 0x78 => two(Two::MinNumber),
            0x19 => Some(w.fused(s, a, b, d)),
            0x39 => Some(w.fused(s, a ^ minus, b, d)),
            0x1a | 0x5a => two(Two::Add),
            0x3a => two(Two::Sub),
            0x7a => Some(off(w.two(Two::Sub, s, a, b))),
            0x1b => two(Two::MulX),
            0x5b => two(Two::Mul),
            0x1c => Some(is(w.compare(s, a, b, false) == Some(Equal))),
            0x5c => Some(is(matches!(w.compare(s, a, b, true), Some(Equal | Greater)))),
            0x7c => Some(is(w.compare(s, a, b, true) == Some(Greater))),
            0x5d => Some(is(matches!(w.compare(s, off(a), off(b), true), Some(Equal | Greater)))),
            0x7d => Some(is(w.compare(s, off(a), off(b), true) == Some(Greater))),
            0x1e | 0x5e => two(Two::Max),
            0x3e | 0x7e => two(Two::Min),
            0x1f => two(Two::Step),
            0x3f => two(Two::RootStep),
            0x5f => two(Two::Div),
            _ => None,
        }
    }

    /// Of one number with a point: opcode, with a in the bit 5 and U in the bit 6.
    fn point_one(&mut self, op: u32, s: u32, a: u64) -> Option<u64> {
        let w = self.way;
        let is = |c: bool| Some(if c { u64::MAX } else { 0 });
        let minus = 1 << ((8 << s) - 1);
        let bits = 8 << s;
        let u = op & 0x40 != 0;
        let round = |how, tells| Some(w.round(s, a, how, tells));
        let whole = |how| Some(w.whole(s, a, how, bits, !u, 0));
        match op {
            0x2c => is(w.compare(s, a, 0, true) == Some(Greater)),
            0x6c => is(matches!(w.compare(s, a, 0, true), Some(Greater | Equal))),
            0x2d => is(w.compare(s, a, 0, false) == Some(Equal)),
            0x6d => is(matches!(w.compare(s, a, 0, true), Some(Less | Equal))),
            0x2e => is(w.compare(s, a, 0, true) == Some(Less)),
            0x2f => Some(a & !minus),
            0x6f => Some(a ^ minus),
            0x18 => round(Round::Even, false),
            0x58 => round(Round::Away, false),
            0x38 => round(Round::Up, false),
            0x19 => round(Round::Down, false),
            0x59 => round(number::chosen(), true),
            0x39 => round(Round::Zero, false),
            0x79 => round(number::chosen(), false),
            0x1a | 0x5a => whole(Round::Even),
            0x3a | 0x7a => whole(Round::Up),
            0x1b | 0x5b => whole(Round::Down),
            0x3b | 0x7b => whole(Round::Zero),
            0x1c | 0x5c => whole(Round::Away),
            0x1d => Some(from_whole(s, signed(s, a) as u64, true, 0)),
            0x5d => Some(from_whole(s, a, false, 0)),
            0x3c if s == 2 => Some(if a >> 31 == 0 { u32::MAX as u64 } else { (number::reciprocal((a >> 23) as u32) as u64) << 23 }),
            0x7c if s == 2 => Some(if a >> 30 == 0 { u32::MAX as u64 } else { (number::root_reciprocal((a >> 23) as u32) as u64) << 23 }),
            0x3d => Some(w.estimate(s, a)),
            0x7d => Some(w.estimate_root(s, a)),
            0x7f => Some(w.root(s, a)),
            _ => None,
        }
    }

    fn vector(&mut self, c: u32) -> Option<()> {
        let one = c >> 28 & 1 != 0;
        let q = c >> 30 & 1 != 0;
        let u = c >> 29 & 1 != 0;
        let (n, m, d) = (rn(c), rm(c), rd(c));
        let size = field(c, 22, 2);
        let (a, b, old) = (self.v[n as usize], self.v[m as usize], self.v[d as usize]);
        // How many elements of a size there are.
        let count = |s: u32| if one { 1 } else { (8usize << q as u32) >> s };
        let mut r: Vector = [0, 0];
        if c >> 24 & 1 != 0 {
            if c >> 10 & 1 == 0 {
                return self.by_element(c, one, q, u, size);
            }
            if c >> 23 & 1 != 0 {
                return None;
            }
            return self.by_number(c, one, q, u);
        }
        if c >> 21 & 1 == 0 {
            // Tables, and what changes places.
            if one {
                return None;
            }
            return match (u, c >> 15 & 1, field(c, 10, 2)) {
                (false, 0, 0) if size == 0 => {
                    let many = field(c, 13, 2) + 1;
                    let mut t = [0u8; 64];
                    for (i, b) in t.chunks_mut(8).take(many as usize * 2).enumerate() {
                        b.copy_from_slice(&self.v[(n as usize + i / 2) % 32][i % 2].to_le_bytes());
                    }
                    for i in 0..count(0) {
                        let k = get(&b, 0, i) as usize;
                        let v = if k < many as usize * 16 { t[k] as u64 } else if c >> 12 & 1 != 0 { get(&old, 0, i) } else { 0 };
                        put(&mut r, 0, i, v);
                    }
                    self.set(d, r);
                    Some(())
                }
                (false, 0, 2) => {
                    if size == 3 && !q {
                        return None;
                    }
                    let (all, k) = (count(size), field(c, 14, 1) as usize);
                    for i in 0..all {
                        let v = match field(c, 12, 2) {
                            1 => get(if i < all / 2 { &a } else { &b }, size, i % (all / 2) * 2 + k),
                            2 => get(if i % 2 == 0 { &a } else { &b }, size, i / 2 * 2 + k),
                            3 => get(if i % 2 == 0 { &a } else { &b }, size, i / 2 + k * all / 2),
                            _ => return None,
                        };
                        put(&mut r, size, i, v);
                    }
                    self.set(d, r);
                    Some(())
                }
                _ => None,
            };
        }
        if c >> 10 & 1 != 0 {
            return self.three_same(c, one, q, u, size);
        }
        if c >> 11 & 1 == 0 {
            return self.three_other(c, one, q, u, size);
        }
        match field(c, 17, 5) {
            16 => self.one(c, one, q, u, size),
            24 => self.across(c, one, q, u, size),
            _ => None,
        }
    }

    fn three_same(&mut self, c: u32, one: bool, q: bool, u: bool, size: u32) -> Option<()> {
        let (a, b, old, d) = (self.v[rn(c) as usize], self.v[rm(c) as usize], self.v[rd(c) as usize], rd(c));
        let op = field(c, 11, 5);
        let mut r = [0, 0];
        let float = op >= 24;
        let s = if float { 2 + (size & 1) } else { size };
        if s == 3 && !q && !one || one && !float && size != 3 && !matches!(op, 1 | 5 | 9 | 11 | 22) {
            return None;
        }
        let all = if one { 1 } else { (8usize << q as u32) >> s };
        if op == 3 {
            // The logical ones are always done by the node.
            return None;
        }
        if !float && size == 3 && (matches!(op, 0 | 2 | 4 | 12..=15 | 18 | 19 | 20..=22)) || op == 19 && u && size != 0 || op == 22 && size == 0 || op == 23 && u {
            return None;
        }
        let kind = (u as u32) << 6 | (size >> 1) << 5 | op;
        // Pairs that are together, first those of one and then those of the other.
        let pairs = matches!(op, 20 | 21 | 23) || float && matches!(kind, 0x58 | 0x78 | 0x5a | 0x5e | 0x7e);
        if pairs && one {
            return None;
        }
        for i in 0..all {
            let (x, y) = if pairs {
                let v = if i < all / 2 { &a } else { &b };
                let k = i % (all / 2) * 2;
                (get(v, s, k), get(v, s, k + 1))
            } else {
                (get(&a, s, i), get(&b, s, i))
            };
            let z = get(&old, s, i);
            let v = if float { self.point(kind, s, x, y, z)? } else { self.whole(op, u, s, x, y, z)? };
            put(&mut r, s, i, v);
        }
        self.set(d, r);
        Some(())
    }

    /// Of twice the size, or that make halves.
    fn three_other(&mut self, c: u32, one: bool, q: bool, u: bool, size: u32) -> Option<()> {
        let (a, b, old) = (self.v[rn(c) as usize], self.v[rm(c) as usize], self.v[rd(c) as usize]);
        let op = field(c, 12, 4);
        let mut r = [0, 0];
        if op == 14 && size == 3 && !one && !u {
            // Two of 64 bits without carries.
            let (x, y) = (a[q as usize], b[q as usize]);
            for i in 0..64 {
                if y >> i & 1 != 0 {
                    r[0] ^= x << i;
                    r[1] ^= if i == 0 { 0 } else { x >> (64 - i) };
                }
            }
            self.set(rd(c), r);
            return Some(());
        }
        if size == 3 || one && !matches!(op, 9 | 11 | 13) || matches!(op, 9 | 11 | 13) && (u || size == 0) || op == 14 && (u || size != 0) {
            return None;
        }
        let all = if one { 1 } else { 8usize >> size };
        let up = if q && !one { all } else { 0 };
        let wide = size + 1;
        for i in 0..all {
            let y = number(size, get(&b, size, i + up), u);
            if matches!(op, 4 | 6) {
                // The upper half of the sum of two large ones.
                let (x, y) = (get(&a, wide, i), get(&b, wide, i));
                let v = if op == 4 { x.wrapping_add(y) } else { x.wrapping_sub(y) };
                let v = if u { v.wrapping_add(1 << ((8 << size) - 1)) } else { v };
                put(&mut r, size, i, v >> (8 << size));
                continue;
            }
            let x = if matches!(op, 1 | 3) { number(wide, get(&a, wide, i), u) } else { number(size, get(&a, size, i + up), u) };
            let z = number(wide, get(&old, wide, i), u);
            let v = match op {
                0 | 1 => x + y,
                2 | 3 => x - y,
                5 => z + (x - y).abs(),
                7 => (x - y).abs(),
                8 => z + x * y,
                10 => z - x * y,
                12 => x * y,
                9 | 11 | 13 => self.doubled(op, size, x, y, z),
                14 => polynomial(x as u64 & 0xff, y as u64 & 0xff) as i128,
                _ => return None,
            };
            put(&mut r, wide, i, v as u64);
        }
        if matches!(op, 4 | 6) && q {
            r = [old[0], r[0]];
        }
        self.set(rd(c), r);
        Some(())
    }

    /// `sqdmull` and those that add it or take it away. `op` in the way of the ones by element is brought to this one before.
    fn doubled(&mut self, op: u32, size: u32, x: i128, y: i128, z: i128) -> i128 {
        let p = self.fit(size + 1, 2 * x * y, false);
        let p = signed(size + 1, p);
        let v = match op {
            9 => z + p,
            11 => z - p,
            _ => return p,
        };
        self.fit(size + 1, v, false) as i128
    }

    fn by_element(&mut self, c: u32, one: bool, q: bool, u: bool, size: u32) -> Option<()> {
        let op = field(c, 12, 4);
        let (l, m, h) = (field(c, 21, 1), field(c, 20, 1), field(c, 11, 1));
        let float = matches!(op, 1 | 5) && !u || op == 9;
        let s = if float { if size < 2 { return None } else { size } } else { size };
        let (k, reg) = match s {
            1 => (h << 2 | l << 1 | m, field(c, 16, 4)),
            2 => (h << 1 | l, field(c, 16, 5)),
            3 if float && l == 0 => (h, field(c, 16, 5)),
            _ => return None,
        };
        let (a, old, by) = (self.v[rn(c) as usize], self.v[rd(c) as usize], get(&self.v[reg as usize], s, k as usize));
        let mut r = [0, 0];
        let long = !float && matches!(op, 2 | 3 | 6 | 7 | 10 | 11);
        if s == 3 && !q && !one || one && !float && !(matches!(op, 3 | 7 | 11 | 12 | 13) && !u) {
            return None;
        }
        if long {
            let all = if one { 1 } else { 8usize >> s };
            let up = if q && !one { all } else { 0 };
            for i in 0..all {
                let (x, y, z) = (number(s, get(&a, s, i + up), u), number(s, by, u), number(s + 1, get(&old, s + 1, i), u));
                let v = match (op, u) {
                    (2, _) => z + x * y,
                    (6, _) => z - x * y,
                    (10, _) => x * y,
                    (3, false) => self.doubled(9, s, x, y, z),
                    (7, false) => self.doubled(11, s, x, y, z),
                    (11, false) => self.doubled(13, s, x, y, z),
                    _ => return None,
                };
                put(&mut r, s + 1, i, v as u64);
            }
        } else {
            let all = if one { 1 } else { (8usize << q as u32) >> s };
            for i in 0..all {
                let (x, z) = (get(&a, s, i), get(&old, s, i));
                let v = match (op, u) {
                    (1, false) => self.point(0x19, s, x, by, z)?,
                    (5, false) => self.point(0x39, s, x, by, z)?,
                    (9, _) => self.point(if u { 0x1b } else { 0x5b }, s, x, by, z)?,
                    (0, true) => self.whole(18, false, s, x, by, z)?,
                    (4, true) => self.whole(18, true, s, x, by, z)?,
                    (8, false) => self.whole(19, false, s, x, by, z)?,
                    (12, false) => self.whole(22, false, s, x, by, z)?,
                    (13, false) => self.whole(22, true, s, x, by, z)?,
                    _ => return None,
                };
                put(&mut r, s, i, v);
            }
        }
        self.set(rd(c), r);
        Some(())
    }

    /// Shifts by a number.
    fn by_number(&mut self, c: u32, one: bool, q: bool, u: bool) -> Option<()> {
        let (h, op) = (field(c, 19, 4), field(c, 11, 5));
        if h == 0 {
            return None;
        }
        let size = 31 - h.leading_zeros();
        let bits = 8u32 << size;
        let n = field(c, 16, 7);
        let (left, right) = ((n - bits) as i32, (2 * bits - n) as i32);
        let (a, old) = (self.v[rn(c) as usize], self.v[rd(c) as usize]);
        let mut r = [0, 0];
        if matches!(op, 16..=19) {
            // To half the size, that is `size`.
            if size == 3 || one && !(op >= 18 || u) {
                return None;
            }
            let all = if one { 1 } else { 8usize >> size };
            for i in 0..all {
                let x = get(&a, size + 1, i);
                // Whether what it reads has sign, and what it writes.
                let (from, to, fits) = match (op, u) {
                    (16 | 17, false) => (true, true, false),
                    (16 | 17, true) => (false, true, true),
                    _ => (u, u, true),
                };
                let mut x = number(size + 1, x, from);
                if op & 1 != 0 {
                    x += 1 << (right - 1);
                }
                let v = x >> right;
                let v = if fits { self.fit(size, v, to) } else { v as u64 };
                put(&mut r, size, i, v);
            }
            if q && !one {
                r = [old[0], r[0]];
            }
            self.set(rd(c), r);
            return Some(());
        }
        if op == 20 {
            if size == 3 || one {
                return None;
            }
            let up = if q { 8usize >> size } else { 0 };
            for i in 0..8usize >> size {
                put(&mut r, size + 1, i, (number(size, get(&a, size, i + up), u) << left) as u64);
            }
            self.set(rd(c), r);
            return Some(());
        }
        if size == 3 && !q && !one || one && size != 3 && !matches!(op, 12 | 14 | 28 | 31) {
            return None;
        }
        let all = if one { 1 } else { (8usize << q as u32) >> size };
        for i in 0..all {
            let (x, z) = (get(&a, size, i), get(&old, size, i));
            let y = number(size, x, u);
            let v = match (op, u) {
                (0, _) => (y >> right) as u64,
                (2, _) => z.wrapping_add((y >> right) as u64),
                (4, _) => self.moved(size, y, -right, u, false, true),
                (6, _) => z.wrapping_add(self.moved(size, y, -right, u, false, true)),
                (8, true) => {
                    let m = ((u64::MAX >> (64 - bits)) as u128 >> right) as u64;
                    z & !m | (x as u128 >> right) as u64 & m
                }
                (10, false) => x << left,
                (10, true) => z & ((1 << left) - 1) | x << left,
                (12, true) => {
                    let x = signed(size, x);
                    self.fit(size, x << left, true)
                }
                (14, _) => self.fit(size, y << left, u),
                (28, _) if size >= 2 => from_whole(size, y as u64, !u, right as u32),
                (31, _) if size >= 2 => self.way.whole(size, x, Round::Zero, bits, !u, right as u32),
                _ => return None,
            };
            put(&mut r, size, i, v);
        }
        self.set(rd(c), r);
        Some(())
    }

    fn one(&mut self, c: u32, one: bool, q: bool, u: bool, size: u32) -> Option<()> {
        let op = field(c, 12, 5);
        let (a, old) = (self.v[rn(c) as usize], self.v[rd(c) as usize]);
        let mut r = [0, 0];
        let float = matches!(op, 12..=15 | 24..=31);
        if float {
            let s = 2 + (size & 1);
            if s == 3 && !q && !one || one && matches!(op, 15 | 24 | 25) || one && op == 28 && size > 1 {
                return None;
            }
            let kind = (u as u32) << 6 | (size >> 1) << 5 | op;
            if kind == 0x3f && one {
                r[0] = self.way.exponent(s, get(&a, s, 0));
            } else if one && op == 31 {
                return None;
            } else {
                for i in 0..if one { 1 } else { (8usize << q as u32) >> s } {
                    let v = self.point_one(kind, s, get(&a, s, i))?;
                    put(&mut r, s, i, v);
                }
            }
            self.set(rd(c), r);
            return Some(());
        }
        match (op, u) {
            // To half: `xtn`, `sqxtun`, `sqxtn`, `uqxtn`.
            (18 | 20, _) => {
                if size == 3 || one && op == 18 && !u {
                    return None;
                }
                for i in 0..if one { 1 } else { 8usize >> size } {
                    let x = get(&a, size + 1, i);
                    let v = match (op, u) {
                        (18, false) => x,
                        (18, true) => self.fit(size, signed(size + 1, x), true),
                        _ => self.fit(size, number(size + 1, x, u), u),
                    };
                    put(&mut r, size, i, v);
                }
                if q && !one {
                    r = [old[0], r[0]];
                }
            }
            (19, true) if size < 3 && !one => {
                let up = if q { 8usize >> size } else { 0 };
                for i in 0..8usize >> size {
                    put(&mut r, size + 1, i, get(&a, size, i + up) << (8 << size));
                }
            }
            // To half and to twice the size, with a point.
            (22, _) if size < 2 && (!u || size == 1) && (u || !one) => {
                let to = 1 + size;
                for i in 0..if one { 1 } else { 8usize >> to } {
                    let x = get(&a, to + 1, i);
                    let v = if u { self.way.convert_odd(x) } else { self.way.convert(to + 1, to, x) };
                    put(&mut r, to, i, v);
                }
                if q && !one {
                    r = [old[0], r[0]];
                }
            }
            (23, false) if size < 2 && !one => {
                let from = 1 + size;
                let up = if q { 8usize >> from } else { 0 };
                for i in 0..8usize >> from {
                    put(&mut r, from + 1, i, self.way.convert(from, from + 1, get(&a, from, i + up)));
                }
            }
            // Neighbours together, in one of twice the size.
            (2 | 6, _) if size < 3 && !one => {
                for i in 0..(8usize << q as u32) >> (size + 1) {
                    let v = number(size, get(&a, size, 2 * i), u) + number(size, get(&a, size, 2 * i + 1), u);
                    let v = if op == 6 { (v as u64).wrapping_add(get(&old, size + 1, i)) } else { v as u64 };
                    put(&mut r, size + 1, i, v);
                }
            }
            (0, false) | (0, true) | (1, false) if !one => {
                // Changes the order inside of groups of 64, 32 or 16 bits.
                let group = if op == 1 { 1 } else if u { 2 } else { 3 };
                if size >= group {
                    return None;
                }
                let per = 1usize << (group - size);
                for i in 0..(8usize << q as u32) >> size {
                    put(&mut r, size, i, get(&a, size, i ^ (per - 1)));
                }
            }
            (5, _) if !one => {
                for i in 0..8usize << q as u32 {
                    let x = get(&a, 0, i);
                    let v = match (u, size) {
                        (false, 0) => x.count_ones() as u64,
                        (true, 0) => !x,
                        (true, 1) => (x as u8).reverse_bits() as u64,
                        _ => return None,
                    };
                    put(&mut r, 0, i, v);
                }
            }
            _ => {
                if size == 3 && !q && !one || one && size != 3 && !matches!(op, 3 | 7) {
                    return None;
                }
                let bits = 8u32 << size;
                for i in 0..if one { 1 } else { (8usize << q as u32) >> size } {
                    let x = get(&a, size, i);
                    let y = signed(size, x);
                    let is = |c: bool| if c { u64::MAX } else { 0 };
                    let v = match (op, u) {
                        // `suqadd` and `usqadd`: one has sign and the other has not.
                        (3, false) => self.fit(size, signed(size, get(&old, size, i)) + x as i128, false),
                        (3, true) => self.fit(size, get(&old, size, i) as i128 + y, true),
                        (4, true) if size < 3 && !one => (x.leading_zeros() - (64 - bits)) as u64,
                        (4, false) if size < 3 && !one => ((((y ^ y >> 1) as u64) << (64 - bits)).leading_zeros().min(bits) - 1) as u64,
                        (7, false) => self.fit(size, y.abs(), false),
                        (7, true) => self.fit(size, -y, false),
                        (8, false) => is(y > 0),
                        (8, true) => is(y >= 0),
                        (9, false) => is(y == 0),
                        (9, true) => is(y <= 0),
                        (10, false) => is(y < 0),
                        (11, false) => y.unsigned_abs() as u64,
                        (11, true) => (-y) as u64,
                        _ => return None,
                    };
                    put(&mut r, size, i, v);
                }
            }
        }
        self.set(rd(c), r);
        Some(())
    }

    fn across(&mut self, c: u32, one: bool, q: bool, u: bool, size: u32) -> Option<()> {
        let op = field(c, 12, 5);
        let a = self.v[rn(c) as usize];
        if one {
            // Pairs of one.
            let kind = (u as u32) << 6 | (size >> 1) << 5;
            let s = 2 + (size & 1);
            let v = match op {
                27 if !u && size == 3 => a[0].wrapping_add(a[1]),
                12 | 13 | 15 if u => self.point(kind | [0x18, 0x1a, 0, 0x1e][op as usize - 12], s, get(&a, s, 0), get(&a, s, 1), 0)?,
                _ => return None,
            };
            let mut r = [0, 0];
            put(&mut r, s, 0, v);
            self.set(rd(c), r);
            return Some(());
        }
        let mut r = [0, 0];
        if matches!(op, 12 | 15) {
            if !u || !q || size & 1 != 0 {
                return None;
            }
            let kind = (size >> 1) << 5 | if op == 12 { 0x18 } else { 0x1e };
            let x = self.point(kind, 2, get(&a, 2, 0), get(&a, 2, 1), 0)?;
            let y = self.point(kind, 2, get(&a, 2, 2), get(&a, 2, 3), 0)?;
            r[0] = self.point(kind, 2, x, y, 0)?;
            self.set(rd(c), r);
            return Some(());
        }
        if size == 3 || size == 2 && !q {
            return None;
        }
        let mut list = (0..(8usize << q as u32) >> size).map(|i| number(size, get(&a, size, i), u));
        let (v, s) = match (op, u) {
            (3, _) => (list.sum::<i128>(), size + 1),
            (10, _) => (list.by_ref().max()?, size),
            (26, _) => (list.by_ref().min()?, size),
            (27, false) => (list.sum::<i128>(), size),
            _ => return None,
        };
        put(&mut r, s, 0, v as u64);
        self.set(rd(c), r);
        Some(())
    }

    /// Those of one number with a point that are not among the vectors.
    fn alone(&mut self, c: u32) -> Option<()> {
        let t = [2, 3, 0, 1][field(c, 22, 2) as usize];
        if t == 0 {
            return None;
        }
        let (a, b) = (self.v[rn(c) as usize][0] & low(t), self.v[rm(c) as usize][0] & low(t));
        let d = rd(c);
        if c >> 24 & 1 != 0 {
            if t < 2 {
                return None;
            }
            let z = self.v[ra(c) as usize][0] & low(t);
            let minus = 1 << ((8 << t) - 1);
            let (o1, o0) = (c >> 21 & 1 != 0, c >> 15 & 1 != 0);
            let v = self.way.fused(t, if o0 != o1 { a ^ minus } else { a }, b, if o1 { z ^ minus } else { z });
            self.set(d, [v, 0]);
            return Some(());
        }
        let wide = c >> 31 != 0;
        let bits = if wide { 64 } else { 32 };
        if c >> 21 & 1 == 0 || field(c, 10, 6) == 0 {
            // Whole numbers, with bits after the point or without them.
            let point = if c >> 21 & 1 == 0 { 64 - field(c, 10, 6) } else { 0 };
            if point > bits || t < 2 {
                return None;
            }
            let (how, op) = (field(c, 19, 2), field(c, 16, 3));
            let g = if rn(c) == 31 { 0 } else { self.x[rn(c) as usize] };
            let sign = op & 1 == 0;
            let round = match (how, op >> 1) {
                (0, 1) => {
                    let g = if wide { g } else if sign { g as i32 as u64 } else { g as u32 as u64 };
                    let v = from_whole(t, g, sign, point);
                    self.set(d, [v, 0]);
                    return Some(());
                }
                (3, 0) => Round::Zero,
                _ if point != 0 => return None,
                (n, 0) => [Round::Even, Round::Up, Round::Down][n as usize],
                (0, 2) => Round::Away,
                _ => return None,
            };
            let v = self.way.whole(t, a, round, bits, sign, point);
            if d != 31 {
                self.x[d as usize] = v;
            }
            return Some(());
        }
        if wide {
            return None;
        }
        let v = match field(c, 10, 2) {
            2 if t >= 2 => {
                let two = match field(c, 12, 4) {
                    0 | 8 => Two::Mul,
                    1 => Two::Div,
                    2 => Two::Add,
                    3 => Two::Sub,
                    4 => Two::Max,
                    5 => Two::Min,
                    6 => Two::MaxNumber,
                    7 => Two::MinNumber,
                    _ => return None,
                };
                let v = self.way.two(two, t, a, b);
                if field(c, 12, 4) == 8 { v ^ 1 << ((8 << t) - 1) } else { v }
            }
            // `fmov`, `fabs`, `fneg`, `fsqrt`
            0 if field(c, 12, 3) == 4 && field(c, 15, 6) < 4 && t >= 2 => {
                let minus = 1 << ((8 << t) - 1);
                match field(c, 15, 6) {
                    0 => a,
                    1 => a & !minus,
                    2 => a ^ minus,
                    _ => self.point_one(0x7f, t, a)?,
                }
            }
            0 if field(c, 12, 3) == 4 && field(c, 15, 6) >= 8 && t >= 2 => {
                // `frintn`, `p`, `m`, `z`, `a`, and `x` and `i`, that round as FPCR says.
                let kind = match field(c, 15, 6) {
                    8 => 0x18,
                    9 => 0x38,
                    10 => 0x19,
                    11 => 0x39,
                    12 => 0x58,
                    14 => 0x59,
                    15 => 0x79,
                    _ => return None,
                };
                self.point_one(kind, t, a)?
            }
            0 if field(c, 12, 3) == 4 => {
                let to = match field(c, 15, 6) {
                    4 => 2,
                    5 => 3,
                    7 => 1,
                    _ => return None,
                };
                if to == t {
                    return None;
                }
                self.way.convert(t, to, a)
            }
            _ => return None,
        };
        self.set(d, [v, 0]);
        Some(())
    }

    fn all(&mut self, c: u32) -> Option<()> {
        let v = |r: u32| self.v[r as usize];
        if let Some(r) = crate::crypto::by_hand(c, v(rd(c)), v(rn(c)), v(rm(c))) {
            self.set(rd(c), r);
            return Some(());
        }
        if c >> 28 & 7 == 1 || c >> 28 & 15 == 9 { self.alone(c) } else { self.vector(c) }
    }
}

fn low(s: u32) -> u64 {
    u64::MAX >> (64 - (8 << s))
}

fn polynomial(a: u64, b: u64) -> u64 {
    (0..8).fold(0, |v, i| if b >> i & 1 != 0 { v ^ a << i } else { v })
}

/// Whether [`run`] knows it: it is tried with registers that are of nobody.
pub fn knows(c: u32) -> bool {
    let (mut v, mut x) = ([[0; 2]; 32], [0; 32]);
    Cpu { v: &mut v, x: &mut x, way: Way::of(0), full: false }.all(c).is_some()
}

/// # Safety
/// The state is of the thread that runs, that is stopped here.
pub unsafe extern "C" fn run(s: *mut State, c: u64, _: u64, _: u64) -> u64 {
    // SAFETY: what whoever calls says.
    by_hand(unsafe { &mut *s }, c as u32);
    0
}

/// The registers have to be in the state.
pub fn by_hand(s: &mut State, c: u32) {
    number::begin(s.round);
    let way = Way::of(s.regs[FPCR as usize]);
    let mut cpu = Cpu { v: &mut s.vecs[..32], x: &mut s.regs[..32], way, full: false };
    cpu.all(c);
    let full = cpu.full;
    let odd = number::end();
    if way.flush {
        s.regs[FLUSHED as usize] |= (odd & SMALL != 0) as u64;
    }
    s.round |= odd;
    s.regs[QC as usize] |= full as u64;
}

/// From memory to registers: those that came one after another are given apart, one to each register.
///
/// # Safety
/// As [`run`].
pub unsafe extern "C" fn apart(s: *mut State, first: u64, n: u64, how: u64) -> u64 {
    // SAFETY: what whoever calls says.
    let s = unsafe { &mut *s };
    let (size, q) = (how as u32 >> 1 & 3, how as u32 & 1);
    let (n, all) = (n as usize & 7, (8usize << q) >> size);
    let from: [Vector; 4] = std::array::from_fn(|i| s.vecs[(first as usize + i) % 32]);
    for r in 0..n.min(4) {
        let mut v = [0, 0];
        for i in 0..all {
            let k = i * n + r;
            put(&mut v, size, i, get(&from[k / all], size, k % all));
        }
        s.vecs[(first as usize + r) % 32] = v;
    }
    0
}

/// The other way, to the four in the middle.
///
/// # Safety
/// As [`run`].
pub unsafe extern "C" fn together(s: *mut State, first: u64, n: u64, how: u64) -> u64 {
    // SAFETY: what whoever calls says.
    let s = unsafe { &mut *s };
    let (size, q) = (how as u32 >> 1 & 3, how as u32 & 1);
    let (n, all) = ((n as usize).clamp(1, 4), (8usize << q) >> size);
    for r in 0..n {
        let mut v = [0, 0];
        for i in 0..all {
            let k = r * all + i;
            put(&mut v, size, i, get(&s.vecs[(first as usize + k % n) % 32], size, k / n));
        }
        s.vecs[(MIDDLE - V) as usize + r] = v;
    }
    0
}

/// # Safety
/// It does not look at the state.
pub unsafe extern "C" fn crc(_: *mut State, sum: u64, v: u64, op: u64) -> u64 {
    let turned = if op & 4 != 0 { 0x82f6_3b78u32 } else { 0xedb8_8320 };
    let mut c = sum as u32;
    for i in 0..8 << (op & 3) {
        let bit = (c ^ (v >> i) as u32) & 1;
        c = c >> 1 ^ if bit != 0 { turned } else { 0 };
    }
    c as u64
}

/// # Safety
/// It does not look at the state.
pub unsafe extern "C" fn clock(_: *mut State, _: u64, _: u64, _: u64) -> u64 {
    static BEGAN: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    BEGAN.get_or_init(std::time::Instant::now).elapsed().as_nanos() as u64 + 1
}

/// The bits of FPSR for those of MXCSR, in its order.
const STATE: [u32; 6] = [0, 7, 1, 2, 3, 4];

pub fn state(s: &State) -> u64 {
    // That an operand was too small is told by x86 always, and by ARM only when it is taken as zero.
    STATE.iter().enumerate().filter(|(i, _)| *i != 1 && s.round >> i & 1 != 0).fold(((s.regs[QC as usize] != 0) as u64) << 27 | ((s.regs[FLUSHED as usize] != 0) as u64) << 7, |v, (_, b)| v | 1 << b)
}

pub fn put_state(s: &mut State, v: u64) {
    s.round = STATE.iter().enumerate().filter(|(_, b)| v >> **b & 1 != 0).fold(s.round & !0x3f, |r, (i, _)| r | 1 << i);
    s.regs[QC as usize] = v >> 27 & 1;
    s.regs[FLUSHED as usize] = v >> 7 & 1;
}

/// How it rounds, what is too small taken as zero, and what [`Way`] says.
pub fn put_control(s: &mut State, v: u64) {
    s.regs[FPCR as usize] = v & 0x07c0_0000;
    let round = [0, 2, 1, 3][(v >> 22 & 3) as usize];
    s.round = s.round & !0xe040 | round << 13 | if v >> 24 & 1 != 0 { 0x8040 } else { 0 };
}

/// # Safety
/// As [`run`].
pub unsafe extern "C" fn get_state(s: *mut State, _: u64, _: u64, _: u64) -> u64 {
    // SAFETY: what whoever calls says.
    state(unsafe { &*s })
}

/// # Safety
/// As [`run`].
pub unsafe extern "C" fn set_state(s: *mut State, v: u64, _: u64, _: u64) -> u64 {
    // SAFETY: what whoever calls says.
    put_state(unsafe { &mut *s }, v);
    0
}

/// Says whether the operands of the comparison `c` were too small, if it is done.
///
/// # Safety
/// As [`run`].
pub unsafe extern "C" fn noted(s: *mut State, c: u64, done: u64, zero: u64) -> u64 {
    // SAFETY: what whoever calls says.
    let s = unsafe { &mut *s };
    let c = c as u32;
    let (way, size) = (Way::of(s.regs[FPCR as usize]), 2 + field(c, 22, 1));
    if way.flush && done != 0 {
        let small = |r: u32| {
            let v = s.vecs[r as usize][0] & low(size);
            v & number::infinity(size) == 0 && v << (64 - (8 << size)) << 1 != 0
        };
        if small(rn(c)) || zero == 0 && small(rm(c)) {
            s.regs[FLUSHED as usize] = 1;
        }
    }
    0
}

const _: () = assert!(INVALID == 1);

#[cfg(test)]
mod tests {
    use super::*;

    fn one(c: u32, v: &[(usize, Vector)]) -> Vector {
        let (mut r, mut x) = ([[0; 2]; 32], [0; 32]);
        v.iter().for_each(|(i, v)| r[*i] = *v);
        assert!(Cpu { v: &mut r, x: &mut x, way: Way::of(0), full: false }.all(c).is_some(), "{c:x}");
        r[0]
    }

    #[test]
    fn a_few() {
        let a = [0x0706_0504_0302_0100, 0x0f0e_0d0c_0b0a_0908];
        // addv b0, v1.16b; uaddlv h0, v1.16b; umaxv b0, v1.16b
        assert_eq!(one(0x4e31_b820, &[(1, a)])[0], 120);
        assert_eq!(one(0x6e30_3820, &[(1, a)])[0], 120);
        assert_eq!(one(0x6e30_a820, &[(1, a)])[0], 15);
        // uzp1 v0.16b, v1.16b, v2.16b; tbl v0.16b, {v1.16b}, v2.16b; rev64 v0.16b, v1.16b; cnt v0.8b, v1.8b
        assert_eq!(one(0x4e02_1820, &[(1, a), (2, a)]), [0x0e0c_0a08_0604_0200; 2]);
        assert_eq!(one(0x4e02_0020, &[(1, a), (2, [0x10_0f, 1])]), [0x0f, 1]);
        assert_eq!(one(0x4e20_0820, &[(1, a)]), [0x0001_0203_0405_0607, 0x0809_0a0b_0c0d_0e0f]);
        assert_eq!(one(0x0e20_5820, &[(1, a)]), [0x0302_0201_0201_0100, 0]);
        // sqadd h0, h1, h2; sshl d0, d1, d2; smull v0.4s, v1.4h, v2.4h
        assert_eq!(one(0x5e62_0c20, &[(1, [0x7fff, 0]), (2, [1, 0])]), [0x7fff, 0]);
        assert_eq!(one(0x5ee2_4420, &[(1, [0x100, 0]), (2, [0xfc, 0])]), [0x10, 0]);
        assert_eq!(one(0x0e62_c020, &[(1, [0xffff, 0]), (2, [3, 0])]), [0xffff_fffd, 0]);
        assert!(!knows(0x6ee0_bc00));
    }
}
