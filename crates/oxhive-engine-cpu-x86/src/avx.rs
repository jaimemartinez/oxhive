// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volumes 1 and 2 (AVX, AVX2, FMA, F16C, BMI1, BMI2, ADX)
//! The instructions with a VEX prefix. A register of 256 bits is two of 128: the lower one is that of SSE, and the upper one another register. As nearly all of them do the same in each half, they are the operation of SSE done twice.
use crate::sse::{Form, HIGH_DOWN, JOIN_LOW, LOW_HALF, form, form3a, form38};
use crate::{Done, Reader, Rm, XMM, helpers};
use oxhive_engine_translate::ir::*;

/// The upper halves.
pub const UPPER: u8 = XMM + 16;
/// Where the functions find their operands and leave what they give: three of 256 bits, and one more.
pub(crate) const HAND: u8 = XMM + 32;

/// What the prefix says.
#[derive(Clone, Copy)]
struct Vex {
    /// 0, 0x66, 0xf3, 0xf2.
    kind: u8,
    /// The register that is not in ModRM.
    v: u8,
    long: bool,
}

/// Both halves.
type Two = [Val; 2];

const EVERY: Vop = Vop(0x66, 1, 0x70);
const AND: Vop = Vop(0x66, 1, 0xdb);
const AND_NOT: Vop = Vop(0x66, 1, 0xdf);
const OR: Vop = Vop(0x66, 1, 0xeb);
const LOWS: Vop = Vop(0x66, 1, 0x6c);
const HIGHS: Vop = Vop(0x66, 1, 0x6d);

impl Reader<'_> {
    pub(crate) fn vex(&mut self, first: u8) -> Done {
        if self.small || self.rep != 0 || self.rex != 0 || self.lock {
            return self.unknown();
        }
        let a = self.byte()?;
        let (map, last) = if first == 0xc5 {
            self.rex = 0x40 | (!a >> 7) << 2;
            (1, a)
        } else {
            let b = self.byte()?;
            self.rex = 0x40 | !a >> 5 | b >> 7 << 3;
            self.wide = b >> 7 != 0;
            (a & 31, b)
        };
        let x = Vex { kind: [0, 0x66, 0xf3, 0xf2][last as usize & 3], v: !last >> 3 & 15, long: last & 4 != 0 };
        self.small = x.kind == 0x66;
        self.rep = if x.kind > 0x66 { x.kind } else { 0 };
        let op = self.byte()?;
        match map {
            1 => self.vex1(x, op),
            2 if op >= 0xf0 => self.whole2(x, op),
            2 => self.vex2(x, op),
            3 => self.vex3(x, op),
            _ => self.unknown(),
        }
    }

    // ---------------------------------------------------------------- operands

    fn ymm(&mut self, r: u8) -> Two {
        [self.b.get(XMM + r), self.b.get(UPPER + r)]
    }

    /// One of 128 leaves zeros above.
    fn set_ymm(&mut self, r: u8, v: Two, long: bool) {
        self.b.set(XMM + r, v[0]);
        let high = if long { v[1] } else { self.nothing() };
        self.b.set(UPPER + r, high);
    }

    pub(crate) fn zero_vector(&mut self, r: u8) {
        let v = self.nothing();
        self.b.set(r, v);
    }

    fn nothing(&mut self) -> Val {
        self.b.to_vec(ZERO, true)
    }

    /// A register, or memory that may be anywhere.
    fn both(&mut self, rm: Rm, long: bool) -> Two {
        match rm {
            Rm::R(r) => self.ymm(r),
            Rm::M(m) => {
                let m = self.seg(m);
                let low = self.b.load_v(m, B16);
                [low, if long { self.b.load_v(m.plus(16), B16) } else { low }]
            }
        }
    }

    /// So many bytes, with zeros above if they are of memory.
    fn few(&mut self, rm: Rm, size: Size) -> Val {
        match rm {
            Rm::R(r) => self.b.get(XMM + r),
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.load_v(m, size)
            }
        }
    }

    fn put_both(&mut self, m: Mem, v: Two, long: bool, place: bool) {
        let m = self.seg(m);
        for (i, a) in v.into_iter().enumerate().take(1 + long as usize) {
            let m = m.plus(16 * i as i32);
            self.b.put(if place { Op::StoreA { m, a } } else { Op::StoreV { m, a, size: B16 } });
        }
    }

    /// The same number in the four places.
    fn every(&mut self, v: u64) -> Val {
        let v = self.b.to_vec(Val::C(v), true);
        self.b.vec_n(EVERY, v, v, 0x44)
    }

    /// `b` where the bits of `mask` are 1.
    pub(crate) fn mix(&mut self, mask: Val, a: Val, b: Val) -> Val {
        let x = self.b.vec(AND, mask, b);
        let y = self.b.vec(AND_NOT, mask, a);
        self.b.vec(OR, x, y)
    }

    /// The upper bit of each element, in all of it.
    fn signs(&mut self, v: Val, size: Size) -> Val {
        match size {
            B1 => {
                let zero = self.nothing();
                self.b.vec(Vop(0x66, 1, 0x64), zero, v)
            }
            B4 => self.b.vec_s(0x72, 4, v, 31),
            _ => {
                let v = self.b.vec_s(0x72, 4, v, 31);
                self.b.vec_n(EVERY, v, v, 0xf5)
            }
        }
    }

    /// By a function of ours, that does it element by element.
    fn by_hand(&mut self, op: u32, given: [Two; 3], n: u64, long: bool) -> Two {
        for (i, v) in given.into_iter().flatten().enumerate() {
            self.b.set(HAND + i as u8, v);
        }
        self.b.call(helpers::vector, [Val::C(op as u64), Val::C(n), Val::C(long as u64)], false, false);
        [self.b.get(HAND + 6), self.b.get(HAND + 7)]
    }

    // ---------------------------------------------------------------- by the tables of SSE

    fn vex_form(&mut self, x: Vex, op: Vop, f: Form) -> Done {
        let n = matches!(f, Form::BothN | Form::OneN | Form::PartN(_));
        let (reg, rm) = self.modrm(n as usize)?;
        let one = matches!(f, Form::One | Form::OnePart(_) | Form::OneN);
        if one && x.v != 0 {
            return self.unknown();
        }
        if let Form::Part(s) | Form::PartN(s) = f {
            let b = self.few(rm, s);
            let a = self.b.get(XMM + x.v);
            let n = if n { Some(self.byte()?) } else { None };
            let v = match n {
                Some(n) if op.1 == 1 => self.compare(op, a, b, n),
                Some(n) => self.b.vec_n(op, a, b, n),
                None => self.b.vec(op, a, b),
            };
            self.set_ymm(reg, [v, v], false);
            return Some(false);
        }
        if let Form::OnePart(s) = f {
            // Those that make wider ones: the upper half comes from what follows.
            let v = if x.long { self.few(rm, s + 1) } else { self.few(rm, s) };
            let low = self.b.vec(op, v, v);
            let mut high = low;
            if x.long {
                let up = self.b.vec_s(0x73, 3, v, 1 << s);
                high = self.b.vec(op, up, up);
            }
            self.set_ymm(reg, [low, high], x.long);
            return Some(false);
        }
        // The amount of a shift is always one of 128.
        let shift = op.1 == 1 && matches!(op.2, 0xd1..=0xd3 | 0xe1 | 0xe2 | 0xf1..=0xf3);
        let b = self.both(rm, x.long && !shift);
        let a = if one { b } else { self.ymm(x.v) };
        let n = if n { self.byte()? } else { 0 };
        let mut out = a;
        for i in 0..1 + x.long as usize {
            let w = if shift { b[0] } else { b[i] };
            out[i] = match f {
                Form::Both | Form::One => self.b.vec(op, a[i], w),
                _ if op.1 == 1 && op.2 == 0xc2 => self.compare(op, a[i], w, n),
                _ => {
                    // Some have bits of their own for each half.
                    let by = match (op.1, op.2) {
                        (1, 0xc6) if op.0 == 0x66 => 2,
                        (3, 0x0c) => 4,
                        (3, 0x0d) => 2,
                        (3, 0x42) => 3,
                        _ => 0,
                    };
                    self.b.vec_n(op, a[i], w, n >> (by * i))
                }
            };
        }
        self.set_ymm(reg, out, x.long);
        Some(false)
    }

    /// The 32 comparisons, with the 8 that SSE has. Those of the second half say the same, and only differ in whether they tell of what is not a number.
    fn compare(&mut self, op: Vop, a: Val, b: Val, n: u8) -> Val {
        let part = op.0 >= 0xf2;
        let mut r = match n & 15 {
            n @ 0..=7 => return self.b.vec_n(op, a, b, n),
            8 | 12 => {
                let (p, q, how) = if n & 15 == 8 { (0, 3, OR) } else { (4, 7, AND) };
                let (p, q) = (self.b.vec_n(op, a, b, p), self.b.vec_n(op, a, b, q));
                self.b.vec(how, p, q)
            }
            9 => self.b.vec_n(op, b, a, 6),
            10 => self.b.vec_n(op, b, a, 5),
            13 => self.b.vec_n(op, b, a, 2),
            14 => self.b.vec_n(op, b, a, 1),
            11 => self.nothing(),
            _ => self.every(u64::MAX),
        };
        if part {
            // The rest is that of the first operand.
            r = self.b.vec(Vop(op.0, 1, 0x10), a, r);
        }
        r
    }

    // ---------------------------------------------------------------- the map of 0f

    fn vex1(&mut self, x: Vex, op: u8) -> Done {
        let kind = x.kind;
        match (kind, op) {
            // To more, and to less: the two sizes do not go together.
            (0, 0x5a) | (0xf3, 0xe6) if x.long => return self.vex_form(x, Vop(kind, 1, op), Form::OnePart(B8)),
            (0x66, 0x5a) | (0x66 | 0xf2, 0xe6) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.both(rm, x.long);
                let vop = Vop(kind, 1, op);
                let mut r = self.b.vec(vop, v[0], v[0]);
                if x.long {
                    let h = self.b.vec(vop, v[1], v[1]);
                    r = self.b.vec(LOWS, r, h);
                }
                self.set_ymm(reg, [r, r], false);
                return Some(false);
            }
            // movddup
            (0xf2, 0x12) if x.long => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.both(rm, true);
                let v = v.map(|v| self.b.vec(LOWS, v, v));
                self.set_ymm(reg, v, true);
                return Some(false);
            }
            _ => {}
        }
        let f = form(kind, op);
        if f != Form::No {
            return self.vex_form(x, Vop(kind, 1, op), f);
        }
        match (kind, op) {
            (0xf3 | 0xf2, 0x10) => {
                let (reg, rm) = self.modrm(0)?;
                let mut v = self.few(rm, if kind == 0xf3 { B4 } else { B8 });
                if let Rm::R(_) = rm {
                    let a = self.b.get(XMM + x.v);
                    v = self.b.vec(Vop(kind, 1, 0x10), a, v);
                }
                self.set_ymm(reg, [v, v], false);
            }
            (0xf3 | 0xf2, 0x11) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.b.get(XMM + reg);
                match rm {
                    Rm::R(r) => {
                        let a = self.b.get(XMM + x.v);
                        let v = self.b.vec(Vop(kind, 1, 0x10), a, v);
                        self.set_ymm(r, [v, v], false);
                    }
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.put(Op::StoreV { m, a: v, size: if kind == 0xf3 { B4 } else { B8 } });
                    }
                }
            }
            (0 | 0x66, 0x10 | 0x28) | (0x66 | 0xf3, 0x6f) | (0xf2, 0xf0) => {
                let (reg, rm) = self.modrm(0)?;
                let v = match rm {
                    Rm::M(m) if op == 0x28 || kind == 0x66 && op == 0x6f => self.aligned(m, x.long),
                    _ => self.both(rm, x.long),
                };
                self.set_ymm(reg, v, x.long);
            }
            (0 | 0x66, 0x11 | 0x29 | 0x2b) | (0x66 | 0xf3, 0x7f) | (0x66, 0xe7) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.ymm(reg);
                match rm {
                    Rm::R(r) => self.set_ymm(r, v, x.long),
                    Rm::M(m) => self.put_both(m, v, x.long, op != 0x11 && kind != 0xf3),
                }
            }
            (0 | 0x66, 0x12 | 0x16) if !x.long => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.few(rm, B8);
                let a = self.b.get(XMM + x.v);
                let op = match (op, rm) {
                    (0x12, Rm::R(_)) => HIGH_DOWN,
                    (0x12, _) => LOW_HALF,
                    _ => JOIN_LOW,
                };
                let v = self.b.vec(op, a, v);
                self.set_ymm(reg, [v, v], false);
            }
            // Those that write only the lower half, and leave zeros above.
            (0xf3, 0x7e) | (0x66, 0x6e | 0xd6) | (0x66, 0xc4) | (0xf3 | 0xf2, 0x2a) if !x.long || matches!(op, 0x2a) => {
                let (reg, rm) = self.modrm((op == 0xc4) as usize)?;
                let v = match op {
                    0x7e => {
                        let v = self.few(rm, B8);
                        self.b.vec(Vop(0xf3, 1, 0x7e), v, v)
                    }
                    0xd6 => {
                        let v = self.b.get(XMM + reg);
                        match rm {
                            Rm::R(r) => {
                                let v = self.b.vec(Vop(0xf3, 1, 0x7e), v, v);
                                self.set_ymm(r, [v, v], false);
                            }
                            Rm::M(m) => {
                                let m = self.seg(m);
                                self.b.put(Op::StoreV { m, a: v, size: B8 });
                            }
                        }
                        return Some(false);
                    }
                    0x6e => {
                        let a = self.read(if self.wide { B8 } else { B4 }, rm);
                        self.b.to_vec(a, self.wide)
                    }
                    _ => {
                        let n = if op == 0xc4 { Some(self.byte()?) } else { None };
                        let size = match (op, rm) {
                            (0xc4, Rm::M(_)) => B2,
                            (0x2a, _) if self.wide => B8,
                            _ => B4,
                        };
                        let b = self.read(size, rm);
                        self.insert(Vop(kind, 1, op), x.v, b, op == 0x2a && self.wide, n)
                    }
                };
                self.set_ymm(reg, [v, v], false);
            }
            (0 | 0x66, 0x50) | (0x66, 0xd7) if x.long => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let v = self.ymm(r);
                let [l, h] = v.map(|a| {
                    let d = self.b.tmp();
                    self.b.put(Op::VecOut { op: Vop(kind, 1, op), d, a, wide: false, n: None });
                    Val::T(d)
                });
                let bits = match (kind, op) {
                    (_, 0xd7) => 16,
                    (0, _) => 4,
                    _ => 2,
                };
                let h = self.b.bin(Bin::Shl, B4, h, Val::C(bits));
                let v = self.b.bin(Bin::Or, B4, l, h);
                self.b.set(reg, v);
            }
            (0x66, 0x71..=0x73) => {
                let (n, Rm::R(r)) = self.modrm(1)? else { return self.unknown() };
                let by = self.byte()?;
                let n = n & 7;
                if !matches!((op, n), (0x71 | 0x72, 2 | 4 | 6) | (0x73, 2 | 3 | 6 | 7)) {
                    return self.unknown();
                }
                let v = self.ymm(r);
                let v = v.map(|v| self.b.vec_s(op, n, v, by));
                self.set_ymm(x.v, v, x.long);
            }
            // vzeroupper, vzeroall
            (0, 0x77) => {
                let zero = self.nothing();
                for r in 0..16 {
                    self.b.set(UPPER + r, zero);
                    if x.long {
                        self.b.set(XMM + r, zero);
                    }
                }
            }
            // What gives a whole number, flags or 8 bytes in memory is as without the prefix.
            (0 | 0x66, 0x13 | 0x17 | 0x2e | 0x2f | 0x50) | (0x66, 0x7e | 0xc5 | 0xd7) | (0xf3 | 0xf2, 0x2c | 0x2d) | (0x66, 0xf7) => return self.vectors(op),
            (0, 0xae) => return self.two(op),
            _ => return self.unknown(),
        }
        Some(false)
    }

    /// Those of ciphers in the two halves.
    fn ciphers(&mut self, x: Vex, map: u8, op: u8) -> Done {
        let n = map == 3;
        let (reg, rm) = self.modrm(n as usize)?;
        let (a, b) = (self.ymm(x.v), self.both(rm, true));
        let n = if n { self.byte()? } else { 0 };
        let v = [0, 1].map(|i: usize| {
            self.b.set(HAND, a[i]);
            self.b.set(HAND + 1, b[i]);
            self.b.call(helpers::cipher, [Val::C(op as u64 | (map as u64 & 1) << 8), Val::C(n as u64), ZERO], false, false);
            self.b.get(HAND)
        });
        self.set_ymm(reg, v, true);
        Some(false)
    }

    fn aligned(&mut self, m: Mem, long: bool) -> Two {
        let m = self.seg(m);
        let mut v = [ZERO; 2];
        for (i, v) in v.iter_mut().enumerate().take(1 + long as usize) {
            let d = self.b.tmp();
            self.b.put(Op::LoadA { d, m: m.plus(16 * i as i32) });
            *v = Val::T(d);
        }
        if long { v } else { [v[0]; 2] }
    }

    fn insert(&mut self, op: Vop, r: u8, b: Val, wide: bool, n: Option<u8>) -> Val {
        let a = self.b.get(XMM + r);
        let d = self.b.tmp();
        self.b.put(Op::VecIn { op, d, a, b, wide, n });
        Val::T(d)
    }

    // ---------------------------------------------------------------- the map of 0f 38

    fn vex2(&mut self, x: Vex, op: u8) -> Done {
        if x.kind != 0x66 {
            return self.unknown();
        }
        let f = form38(op);
        if !matches!(f, Form::No) && !matches!(op, 0x10 | 0x14 | 0x15) {
            return self.vex_form(x, Vop(0x66, 2, op), f);
        }
        match op {
            0x96..=0x9f | 0xa6..=0xaf | 0xb6..=0xbf => return self.fused(x, op),
            // vtestps, vtestpd, vptest
            0x0e | 0x0f | 0x17 => {
                let (reg, rm) = self.modrm(0)?;
                let b = self.both(rm, x.long);
                let a = self.ymm(reg);
                let only = match op {
                    0x0e => Some(self.every(0x8000_0000_8000_0000)),
                    0x0f => Some(self.every(1 << 63)),
                    _ => None,
                };
                let zero = self.nothing();
                let (mut p, mut q) = (zero, zero);
                for i in 0..1 + x.long as usize {
                    let b = only.map_or(b[i], |o| self.b.vec(AND, b[i], o));
                    let (y, n) = (self.b.vec(AND, a[i], b), self.b.vec(AND_NOT, a[i], b));
                    p = self.b.vec(OR, p, y);
                    q = self.b.vec(OR, q, n);
                }
                // One operation gives both flags: that of a number whose lower half is all ones, with these two.
                let (l, h) = (self.b.vec(LOWS, p, q), self.b.vec(HIGHS, p, q));
                let b = self.b.vec(OR, l, h);
                let a = self.b.to_vec(Val::C(u64::MAX), true);
                self.b.put(Op::VecF { op: Vop(0x66, 2, 0x17), a, b });
            }
            0x2a => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                let v = self.aligned(m, x.long);
                self.set_ymm(reg, v, x.long);
            }
            // The same in all the places.
            0x18 | 0x19 | 0x1a | 0x5a | 0x58 | 0x59 | 0x78 | 0x79 => {
                let (reg, rm) = self.modrm(0)?;
                let size = match op {
                    0x78 => B1,
                    0x79 => B2,
                    0x18 | 0x58 => B4,
                    0x19 | 0x59 => B8,
                    _ => B16,
                };
                let v = match rm {
                    Rm::M(_) if size < B4 => {
                        let v = self.read(size, rm);
                        self.b.to_vec(v, false)
                    }
                    Rm::R(_) if size == B16 => return self.unknown(),
                    _ => self.few(rm, size),
                };
                let v = match size {
                    B1 => {
                        let zero = self.nothing();
                        self.b.vec(Vop(0x66, 2, 0x00), v, zero)
                    }
                    B2 => {
                        let v = self.b.vec_n(Vop(0xf2, 1, 0x70), v, v, 0);
                        self.b.vec_n(EVERY, v, v, 0)
                    }
                    B4 => self.b.vec_n(EVERY, v, v, 0),
                    B8 => self.b.vec(LOWS, v, v),
                    _ => v,
                };
                self.set_ymm(reg, [v, v], x.long);
            }
            // By masks: only what it says is read, or written.
            0x2c..=0x2f | 0x8c | 0x8e => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                let size = if matches!(op, 0x2d | 0x2f) || op >= 0x8c && self.wide { B8 } else { B4 };
                let masks = self.ymm(x.v);
                let writes = matches!(op, 0x2e | 0x2f | 0x8e);
                let m = self.seg(m);
                let at = self.lea(&m);
                let all = (16 << x.long as u32) >> size;
                let mut out: Vec<Val> = Vec::new();
                let have = self.ymm(reg);
                let parts = if writes { self.apart(have, size, all) } else { Vec::new() };
                for (i, w) in self.apart(masks, size, all).into_iter().enumerate() {
                    let top = self.b.bin(Bin::And, B8, w, Val::C(1 << ((8 << size) - 1)));
                    let there = self.b.add_n(at, (i << size) as i64);
                    // Who is not to be touched goes to a place of nobody.
                    let to = self.if_so(top, there, Val::C(helpers::nowhere()));
                    if writes {
                        self.b.store(Mem::at(to), parts[i], size);
                    } else {
                        let v = self.b.load(Mem::at(to), size, false, false);
                        out.push(self.if_so(top, v, ZERO));
                    }
                }
                if !writes {
                    let v = self.together(&out, size);
                    self.set_ymm(reg, v, x.long);
                }
            }
            0x90..=0x93 => return self.gather(x, op),
            0xdc..=0xdf if x.long => return self.ciphers(x, 2, op),
            0xdb..=0xdf if !x.long => return self.by_function(2, op, Some(x.v)),
            // vpermilps, vpermilpd, vpermps, vpermd, the shifts by many, and vcvtph2ps
            0x0c | 0x0d | 0x16 | 0x36 | 0x45..=0x47 | 0x13 => {
                let (reg, rm) = self.modrm(0)?;
                let b = if op == 0x13 { [self.few(rm, if x.long { B16 } else { B8 }); 2] } else { self.both(rm, x.long) };
                let a = self.ymm(x.v);
                let v = self.by_hand(op as u32 | 0x200, [a, b, b], self.wide as u64, x.long);
                self.set_ymm(reg, v, x.long);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    /// `a` if a number is not zero.
    pub(crate) fn if_so(&mut self, t: Val, a: Val, b: Val) -> Val {
        let d = self.b.tmp();
        self.b.put(Op::PickIf { d, t, a, b });
        Val::T(d)
    }

    /// The elements of a vector, as whole numbers.
    fn apart(&mut self, v: Two, size: Size, all: usize) -> Vec<Val> {
        let mut out = Vec::with_capacity(all);
        for w in v.into_iter().take((all << size).div_ceil(16)) {
            let high = self.b.vec(HIGHS, w, w);
            for w in [w, high] {
                let w = self.b.from_vec(w, true);
                if size == B8 {
                    out.push(w);
                } else {
                    out.push(self.b.ext(w, B4, false, false));
                    out.push(self.b.bin(Bin::Shr, B8, w, Val::C(32)));
                }
            }
        }
        out.truncate(all);
        out
    }

    fn together(&mut self, list: &[Val], size: Size) -> Two {
        let words: Vec<Val> = if size == B8 {
            list.to_vec()
        } else {
            let mut w = Vec::new();
            for p in list.chunks(2) {
                let h = self.b.bin(Bin::Shl, B8, p.get(1).copied().unwrap_or(ZERO), Val::C(32));
                w.push(self.b.bin(Bin::Or, B8, p[0], h));
            }
            w
        };
        let mut v = [ZERO; 2];
        for (i, v) in v.iter_mut().enumerate() {
            let (l, h) = (words.get(2 * i).copied().unwrap_or(ZERO), words.get(2 * i + 1).copied().unwrap_or(ZERO));
            let (l, h) = (self.b.to_vec(l, true), self.b.to_vec(h, true));
            *v = self.b.vec(LOWS, l, h);
        }
        v
    }

    /// Elements from as many places as they are. With a fault in the middle nothing is changed, and what was read already is read again, as the manual allows.
    fn gather(&mut self, x: Vex, op: u8) -> Done {
        // The index is a vector, that ModRM would take for a whole register: its number is taken by hand.
        let sib = self.peek(1)?;
        let index = sib >> 3 & 7 | (self.rex & 2) << 2;
        let (m, sib_at) = (self.peek(0)?, self.at + 1);
        if m >> 6 == 3 || m & 7 != 4 {
            return self.unknown();
        }
        self.no_index = Some(sib_at);
        let (reg, rm) = self.modrm(0)?;
        self.no_index = None;
        let Rm::M(place) = rm else { return self.unknown() };
        if reg == index || reg == x.v || index == x.v {
            return self.unknown();
        }
        let scale = sib >> 6;
        let place = self.seg(place);
        let base = self.lea(&place);
        let size = if self.wide { B8 } else { B4 };
        let far = if op & 1 != 0 { B8 } else { B4 };
        let bytes = 16usize << x.long as u32;
        let all = bytes >> size.max(far);
        let (list, masks, old) = (self.ymm(index), self.ymm(x.v), self.ymm(reg));
        let list = self.apart(list, far, all);
        let masks = self.apart(masks, size, all);
        let old = self.apart(old, size, all);
        let mut out = Vec::new();
        for i in 0..all {
            let n = self.b.ext(list[i], far, true, false);
            let n = self.b.bin(Bin::Shl, B8, n, Val::C(scale as u64));
            let there = self.b.add(base, n);
            let top = self.b.bin(Bin::And, B8, masks[i], Val::C(1 << ((8 << size) - 1)));
            let to = self.if_so(top, there, Val::C(helpers::nowhere()));
            let v = self.b.load(Mem::at(to), size, false, false);
            out.push(self.if_so(top, v, old[i]));
        }
        let v = self.together(&out, size);
        let zero = self.nothing();
        self.set_ymm(x.v, [zero; 2], true);
        self.set_ymm(reg, v, (all << size) > 16);
        Some(false)
    }

    /// `±(a * b) ± c`: which operand is each one is in the operation.
    fn fused(&mut self, x: Vex, op: u8) -> Done {
        let (reg, rm) = self.modrm(0)?;
        let one = op & 15 > 8 && op & 1 != 0;
        if one && x.long {
            return self.unknown();
        }
        let other = if one { [self.few(rm, if self.wide { B8 } else { B4 }); 2] } else { self.both(rm, x.long) };
        let (first, second) = (self.ymm(reg), self.ymm(x.v));
        // 132, 213, 231.
        let (a, b, c) = match op >> 4 {
            9 => (first, other, second),
            10 => (second, first, other),
            _ => (second, other, first),
        };
        // By the last bits: add and subtract by turns, the opposite, and the four of always.
        let k = op & 15;
        let (product, sum) = (k >= 12, matches!(k, 10 | 11 | 14 | 15));
        let mut out = first;
        let fma = std::is_x86_feature_detected!("fma");
        if !fma {
            let v = self.by_hand(0x300 | k as u32, [a, b, c], self.wide as u64, x.long);
            out = v;
        }
        for i in 0..1 + x.long as usize {
            let one_way = |s: &mut Self, less_product, less_sum| {
                let d = s.b.tmp();
                s.b.put(Op::Fused { d, a: a[i], b: b[i], c: c[i], less_product, less_sum, wide: s.wide, all: !one, odd: false });
                Val::T(d)
            };
            if fma {
                out[i] = if k < 8 {
                    let (p, q) = (one_way(self, false, false), one_way(self, false, true));
                    // The odd places add in 6, and the even ones in 7.
                    let (even, odd) = if k == 6 { (q, p) } else { (p, q) };
                    let which = self.every(if self.wide { 0 } else { 0xffff_ffff_0000_0000 });
                    let which = if self.wide {
                        let ones = self.b.to_vec(Val::C(u64::MAX), true);
                        self.b.vec(LOWS, which, ones)
                    } else {
                        which
                    };
                    self.mix(which, even, odd)
                } else {
                    one_way(self, product, sum)
                };
            }
            if one {
                out[i] = self.b.vec(Vop(if self.wide { 0xf2 } else { 0xf3 }, 1, 0x10), first[i], out[i]);
            }
        }
        self.set_ymm(reg, out, x.long);
        Some(false)
    }

    // ---------------------------------------------------------------- the map of 0f 3a

    fn vex3(&mut self, x: Vex, op: u8) -> Done {
        if (x.kind, op) == (0xf2, 0xf0) {
            // rorx
            let (reg, rm) = self.modrm(1)?;
            let size = if self.wide { B8 } else { B4 };
            let v = self.read(size, rm);
            let n = self.byte()?;
            let v = self.b.bin(Bin::Ror, size, v, Val::C((n & (if self.wide { 63 } else { 31 })) as u64));
            self.set(size, reg, v, false);
            return Some(false);
        }
        if x.kind != 0x66 {
            return self.unknown();
        }
        let f = form3a(op);
        if f != Form::No {
            return self.vex_form(x, Vop(0x66, 3, op), f);
        }
        match op {
            // vpermq, vpermpd
            0x00 | 0x01 => {
                let (reg, rm) = self.modrm(1)?;
                let v = self.both(rm, true);
                let n = self.byte()?;
                let w = self.apart(v, B8, 4);
                let w: Vec<Val> = (0..4).map(|i| w[(n >> (2 * i) & 3) as usize]).collect();
                let v = self.together(&w, B8);
                self.set_ymm(reg, v, true);
            }
            // vpblendd, that is the one of numbers with a point
            0x02 => return self.vex_form(x, Vop(0x66, 3, 0x0c), Form::BothN),
            // vpermilps and vpermilpd by a number
            0x04 | 0x05 => {
                let (reg, rm) = self.modrm(1)?;
                let v = self.both(rm, x.long);
                let n = self.byte()?;
                let two = |n: u8| if n & 1 != 0 { 0x0e } else { 0x04 } | if n & 2 != 0 { 0xe0 } else { 0x40 };
                let by = if op == 4 { [n, n] } else { [two(n), two(n >> 2)] };
                let v = [self.b.vec_n(EVERY, v[0], v[0], by[0]), self.b.vec_n(EVERY, v[1], v[1], by[1])];
                self.set_ymm(reg, v, x.long);
            }
            0x06 | 0x46 => {
                let (reg, rm) = self.modrm(1)?;
                let b = self.both(rm, true);
                let a = self.ymm(x.v);
                let n = self.byte()?;
                let all = [a[0], a[1], b[0], b[1]];
                let zero = self.nothing();
                let half = |n: u8| if n & 8 != 0 { zero } else { all[n as usize & 3] };
                self.set_ymm(reg, [half(n), half(n >> 4)], true);
            }
            0x18 | 0x38 => {
                let (reg, rm) = self.modrm(1)?;
                let b = self.few(rm, B16);
                let mut v = self.ymm(x.v);
                v[self.byte()? as usize & 1] = b;
                self.set_ymm(reg, v, true);
            }
            0x19 | 0x39 => {
                let (reg, rm) = self.modrm(1)?;
                let v = self.ymm(reg);
                let v = v[self.byte()? as usize & 1];
                match rm {
                    Rm::R(r) => self.set_ymm(r, [v, v], false),
                    Rm::M(m) => self.put_both(m, [v, v], false, false),
                }
            }
            0x4a..=0x4c => {
                let (reg, rm) = self.modrm(1)?;
                let b = self.both(rm, x.long);
                let a = self.ymm(x.v);
                let r = self.byte()? >> 4;
                let m = self.ymm(r);
                let mut out = a;
                for i in 0..1 + x.long as usize {
                    let m = self.signs(m[i], [B4, B8, B1][op as usize - 0x4a]);
                    out[i] = self.mix(m, a[i], b[i]);
                }
                self.set_ymm(reg, out, x.long);
            }
            // vcvtps2ph
            0x1d => {
                let (reg, rm) = self.modrm(1)?;
                let a = self.ymm(reg);
                let n = self.byte()?;
                let v = self.by_hand(0x11d, [a, a, a], n as u64, x.long);
                match rm {
                    Rm::R(r) => self.set_ymm(r, v, false),
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.put(Op::StoreV { m, a: v[0], size: if x.long { B16 } else { B8 } });
                    }
                }
            }
            0x44 if x.long => return self.ciphers(x, 3, op),
            0x44 | 0x60..=0x63 | 0xdf if !x.long => return self.by_function(3, op, Some(x.v)),
            0x14..=0x17 if !x.long => return self.map3a(op),
            0x20..=0x22 if !x.long => {
                let (reg, rm) = self.modrm(1)?;
                let n = self.byte()?;
                let v = if op == 0x21 {
                    let (b, n) = if let Rm::R(_) = rm { (self.few(rm, B16), n) } else { (self.few(rm, B4), n & 0x3f) };
                    let a = self.b.get(XMM + x.v);
                    self.b.vec_n(Vop(0x66, 3, op), a, b, n)
                } else {
                    let wide = op == 0x22 && self.wide;
                    let b = match rm {
                        Rm::R(r) => self.b.get(r),
                        _ => self.read(if op == 0x20 { B1 } else if wide { B8 } else { B4 }, rm),
                    };
                    self.insert(Vop(0x66, 3, op), x.v, b, wide, Some(n))
                };
                self.set_ymm(reg, [v, v], false);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    // ---------------------------------------------------------------- whole numbers

    /// Z, if this is not 0. The others stay.
    pub(crate) fn zero_if(&mut self, t: Val) {
        let f = self.b.tmp();
        self.b.put(Op::GetFlags { d: f });
        let z = self.if_so(t, Val::C(1 << 14), ZERO);
        let f = self.b.bin(Bin::And, B4, Val::T(f), Val::C(!(1 << 14) & 0xffff));
        let f = self.b.bin(Bin::Or, B4, f, z);
        self.b.put(Op::SetFlags { a: f });
    }

    /// C from a number that is not zero, or that is; the rest as they are.
    pub(crate) fn carry_if(&mut self, t: Val, yes: bool) {
        let f = self.b.tmp();
        self.b.put(Op::GetFlags { d: f });
        let c = if yes { self.if_so(t, Val::C(1 << 8), ZERO) } else { self.if_so(t, ZERO, Val::C(1 << 8)) };
        let f = self.b.bin(Bin::And, B4, Val::T(f), Val::C(!(1 << 8) & 0xffff));
        let f = self.b.bin(Bin::Or, B4, f, c);
        self.b.put(Op::SetFlags { a: f });
    }

    fn whole2(&mut self, x: Vex, op: u8) -> Done {
        let size = if self.wide { B8 } else { B4 };
        if x.long {
            return self.unknown();
        }
        let (reg, rm) = self.modrm(0)?;
        let v = self.read(size, rm);
        let other = self.b.get(x.v);
        let test = |s: &mut Self, r: Val| {
            s.b.bin_f(Bin::And, size, r, r, Fl::Set);
        };
        match (x.kind, op) {
            (0, 0xf2) => {
                let n = self.b.un(Un::Not, size, other);
                let r = self.b.bin_f(Bin::And, size, n, v, Fl::Set);
                self.set(size, reg, r, true);
            }
            (0, 0xf3) => {
                let v = self.b.ext(v, size, false, false);
                let r = match reg & 7 {
                    1 | 2 => {
                        let l = self.b.bin(Bin::Sub, size, v, Val::C(1));
                        self.b.bin(if reg & 7 == 1 { Bin::And } else { Bin::Xor }, size, v, l)
                    }
                    3 => {
                        let n = self.b.un(Un::Neg, size, v);
                        self.b.bin(Bin::And, size, v, n)
                    }
                    _ => return self.unknown(),
                };
                test(self, r);
                self.carry_if(v, reg & 7 == 3);
                self.set(size, x.v, r, false);
            }
            // bzhi
            (0, 0xf5) => {
                let bits = 8u64 << size;
                let n = self.b.bin(Bin::And, B8, other, Val::C(0xff));
                // The bits of its number that are more than all of them.
                let more = self.b.bin(Bin::And, B8, n, Val::C(!(bits - 1) & 0xff));
                let low = self.b.bin(Bin::And, B8, n, Val::C(bits - 1));
                let m = self.b.bin(Bin::Shl, B8, Val::C(u64::MAX), low);
                let m = self.b.un(Un::Not, B8, m);
                let m = self.if_so(more, Val::C(u64::MAX), m);
                let r = self.b.bin(Bin::And, size, v, m);
                test(self, r);
                self.carry_if(more, true);
                self.set(size, reg, r, false);
            }
            (0xf3 | 0xf2, 0xf5) => {
                let (v, o) = (self.b.ext(v, size, false, false), self.b.ext(other, size, false, false));
                let r = self.b.call(if x.kind == 0xf3 { helpers::pull } else { helpers::spread }, [o, v, ZERO], false, false);
                self.set(size, reg, r, true);
            }
            // mulx
            (0xf2, 0xf6) => {
                let d = self.b.get(2);
                let (lo, hi) = (self.b.tmp(), self.b.tmp());
                self.b.put(Op::Wide { sign: false, size, lo, hi, a: d, b: v, f: Fl::Keep });
                self.set(size, x.v, Val::T(lo), false);
                self.set(size, reg, Val::T(hi), false);
            }
            // bextr
            (0, 0xf7) => {
                let v = self.b.ext(v, size, false, false);
                let r = self.b.call(helpers::part, [v, other, ZERO], false, false);
                test(self, r);
                self.set(size, reg, r, true);
            }
            (0x66 | 0xf3 | 0xf2, 0xf7) => {
                let n = self.b.bin(Bin::And, B8, other, Val::C((8 << size) - 1));
                let op = match x.kind {
                    0x66 => Bin::Shl,
                    0xf3 => Bin::Sar,
                    _ => Bin::Shr,
                };
                let r = self.b.bin(op, size, v, n);
                self.set(size, reg, r, false);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    /// `adcx` and `adox`: a sum with the carry in one of the flags, that leaves the others.
    pub(crate) fn add_with(&mut self, over: bool) -> Done {
        let size = if self.wide { B8 } else { B4 };
        let (reg, rm) = self.modrm(0)?;
        let v = self.read(size, rm);
        let a = self.b.get(reg);
        let f = self.b.tmp();
        self.b.put(Op::GetFlags { d: f });
        let f = Val::T(f);
        if over {
            // O is the bit 0, and C the 8.
            let o = self.b.bin(Bin::And, B4, f, Val::C(1));
            let c = self.b.bin(Bin::Shl, B4, o, Val::C(8));
            self.b.put(Op::SetFlags { a: c });
        }
        let r = self.b.bin_f(Bin::Adc, size, a, v, Fl::Set);
        let g = self.b.tmp();
        self.b.put(Op::GetFlags { d: g });
        let c = self.b.bin(Bin::And, B4, Val::T(g), Val::C(1 << 8));
        let (c, bit) = if over { (self.b.bin(Bin::Shr, B4, c, Val::C(8)), 1) } else { (c, 1 << 8) };
        let f = self.b.bin(Bin::And, B4, f, Val::C(!bit & 0xffff));
        let f = self.b.bin(Bin::Or, B4, f, c);
        self.b.put(Op::SetFlags { a: f });
        self.set(size, reg, r, false);
        Some(false)
    }
}

