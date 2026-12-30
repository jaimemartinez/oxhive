// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2, and its map of operations in appendix A
//! Vectors: SSE to SSE4.2. The language has these same operations, so nearly all of them are a line of a table that says how their operands are.
use crate::{Done, Reader, Rm, XMM};
use oxhive_engine_translate::ir::*;

/// How the operands of an operation are.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Form {
    No,
    /// `a = a op b`, with all of `b`.
    Both,
    /// `a = op b`: what `a` had does not count.
    One,
    /// The two with so many bytes of `b` in memory, by the logarithm; what is above comes from `a`.
    Part(Size),
    /// The second, with so many bytes.
    OnePart(Size),
    /// With a number after it.
    BothN,
    OneN,
    PartN(Size),
}
use Form::*;

/// By the kind (nothing, 66, f3, f2) and the operation of the second map.
pub(crate) fn form(kind: u8, op: u8) -> Form {
    // Floating point: whole, whole, one of 32, one of 64.
    let float = |one: bool| match kind {
        0 | 0x66 if one => One,
        0 | 0x66 => Both,
        0xf3 => Part(B4),
        _ => Part(B8),
    };
    match (kind, op) {
        (_, 0x51) => float(true),
        (0, 0x52 | 0x53) => One,
        (0xf3, 0x52 | 0x53) => Part(B4),
        (_, 0x58 | 0x59 | 0x5c..=0x5f) => float(false),
        (0 | 0x66, 0x14 | 0x15 | 0x54..=0x57) => Both,
        (0, 0x5a) => OnePart(B8),
        (0x66, 0x5a) => One,
        (0xf3, 0x5a) => Part(B4),
        (0xf2, 0x5a) => Part(B8),
        (0 | 0x66 | 0xf3, 0x5b) => One,
        (0x66, 0x60..=0x6d | 0x74..=0x76 | 0xd1..=0xd5 | 0xd8..=0xdf | 0xe0..=0xe5 | 0xe8..=0xef | 0xf1..=0xf6 | 0xf8..=0xfe) => Both,
        (0x66 | 0xf2, 0x7c | 0x7d | 0xd0) => Both,
        (0x66 | 0xf2, 0xe6) => One,
        (0xf3, 0xe6) => OnePart(B8),
        (0xf3, 0x12 | 0x16) => One,
        (0xf2, 0x12) => OnePart(B8),
        (0x66 | 0xf3 | 0xf2, 0x70) => OneN,
        (0 | 0x66, 0xc2 | 0xc6) => BothN,
        (0xf3, 0xc2) => PartN(B4),
        (0xf2, 0xc2) => PartN(B8),
        _ => No,
    }
}

/// The same with those of 0f 38 (all with 66).
pub(crate) fn form38(op: u8) -> Form {
    match op {
        0x00..=0x0b | 0x10 | 0x14 | 0x15 | 0x28 | 0x29 | 0x2b | 0x37..=0x40 => Both,
        0x1c..=0x1e | 0x41 => One,
        0x20 | 0x23 | 0x25 | 0x30 | 0x33 | 0x35 => OnePart(B8),
        0x21 | 0x24 | 0x31 | 0x34 => OnePart(B4),
        0x22 | 0x32 => OnePart(B2),
        _ => No,
    }
}

/// And 0f 3a.
pub(crate) fn form3a(op: u8) -> Form {
    match op {
        0x08 | 0x09 => OneN,
        0x0a => PartN(B4),
        0x0b => PartN(B8),
        0x0c..=0x0f | 0x40..=0x42 => BothN,
        _ => No,
    }
}

/// `a` with the low half of `b`; the low half of `a` with that of `b` above; that of `b` above in the low half.
pub(crate) const LOW_HALF: Vop = Vop(0xf2, 1, 0x10);
pub(crate) const JOIN_LOW: Vop = Vop(0, 1, 0x16);
pub(crate) const HIGH_DOWN: Vop = Vop(0, 1, 0x12);

impl Reader<'_> {
    fn kind(&self) -> u8 {
        if self.rep != 0 {
            self.rep
        } else if self.small {
            0x66
        } else {
            0
        }
    }

    /// The other operand: a vector, or so many bytes of memory. Whole ones have to be in their place, as the processor asks.
    fn vector(&mut self, rm: Rm, size: Size) -> Val {
        match rm {
            Rm::R(r) => self.b.get(XMM + r),
            Rm::M(m) => {
                let m = self.seg(m);
                if size == B16 {
                    let d = self.b.tmp();
                    self.b.put(Op::LoadA { d, m });
                    Val::T(d)
                } else {
                    self.b.load_v(m, size)
                }
            }
        }
    }

    fn by_form(&mut self, op: Vop, form: Form) -> Done {
        let n = matches!(form, BothN | OneN | PartN(_));
        let (reg, rm) = self.modrm(n as usize)?;
        let size = match form {
            Part(s) | OnePart(s) | PartN(s) => s,
            _ => B16,
        };
        let v = self.vector(rm, size);
        let a = if matches!(form, One | OnePart(_) | OneN) { v } else { self.b.get(XMM + reg) };
        let v = if n {
            let n = self.byte()?;
            self.b.vec_n(op, a, v, n)
        } else {
            self.b.vec(op, a, v)
        };
        self.b.set(XMM + reg, v);
        Some(false)
    }

    pub(crate) fn vectors(&mut self, op: u8) -> Done {
        let kind = self.kind();
        let f = form(kind, op);
        if f != No {
            return self.by_form(Vop(kind, 1, op), f);
        }
        match (kind, op) {
            // Moves.
            (_, 0x10) | (0 | 0x66, 0x28) | (0x66 | 0xf3, 0x6f) | (0xf2, 0xf0) => {
                let (reg, rm) = self.modrm(0)?;
                let (size, place) = match (kind, op) {
                    (0xf3, 0x10) => (B4, false),
                    (0xf2, 0x10) => (B8, false),
                    (_, 0x28) | (0x66, 0x6f) => (B16, true),
                    _ => (B16, false),
                };
                let v = match rm {
                    Rm::R(_) if size != B16 => {
                        let (a, v) = (self.b.get(XMM + reg), self.vector(rm, size));
                        self.b.vec(Vop(kind, 1, 0x10), a, v)
                    }
                    Rm::M(m) if size == B16 && !place => {
                        let m = self.seg(m);
                        self.b.load_v(m, B16)
                    }
                    _ => self.vector(rm, size),
                };
                self.b.set(XMM + reg, v);
            }
            (_, 0x11) | (0 | 0x66, 0x29 | 0x2b) | (0x66 | 0xf3, 0x7f) | (0x66, 0xe7) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.b.get(XMM + reg);
                let size = match (kind, op) {
                    (0xf3, 0x11) => B4,
                    (0xf2, 0x11) => B8,
                    _ => B16,
                };
                match rm {
                    Rm::R(r) if size != B16 => {
                        let a = self.b.get(XMM + r);
                        let v = self.b.vec(Vop(kind, 1, 0x10), a, v);
                        self.b.set(XMM + r, v);
                    }
                    Rm::R(r) => self.b.set(XMM + r, v),
                    Rm::M(m) => {
                        let m = self.seg(m);
                        let place = matches!((kind, op), (_, 0x29 | 0x2b | 0xe7) | (0x66, 0x7f));
                        self.b.put(if place { Op::StoreA { m, a: v } } else { Op::StoreV { m, a: v, size } });
                    }
                }
            }
            (0 | 0x66, 0x12 | 0x16) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.b.get(XMM + reg);
                let v = self.vector(rm, B8);
                let op = match (op, rm) {
                    (0x12, Rm::R(_)) => HIGH_DOWN,
                    (0x12, _) => LOW_HALF,
                    _ => JOIN_LOW,
                };
                let v = self.b.vec(op, a, v);
                self.b.set(XMM + reg, v);
            }
            (0 | 0x66, 0x13 | 0x17) => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                let mut a = self.b.get(XMM + reg);
                if op == 0x17 {
                    a = self.b.vec(HIGH_DOWN, a, a);
                }
                let m = self.seg(m);
                self.b.put(Op::StoreV { m, a, size: B8 });
            }
            (0xf3, 0x7e) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.vector(rm, B8);
                let v = if let Rm::R(_) = rm { self.b.vec(Vop(0xf3, 1, 0x7e), v, v) } else { v };
                self.b.set(XMM + reg, v);
            }
            (0x66, 0xd6) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.b.get(XMM + reg);
                match rm {
                    Rm::R(r) => {
                        let v = self.b.vec(Vop(0xf3, 1, 0x7e), v, v);
                        self.b.set(XMM + r, v);
                    }
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.put(Op::StoreV { m, a: v, size: B8 });
                    }
                }
            }
            // Between vectors and whole registers.
            (0x66, 0x6e) => {
                let (reg, rm) = self.modrm(0)?;
                let v = match rm {
                    Rm::R(r) => {
                        let a = self.b.get(r);
                        self.b.to_vec(a, self.wide)
                    }
                    Rm::M(_) => self.vector(rm, if self.wide { B8 } else { B4 }),
                };
                self.b.set(XMM + reg, v);
            }
            (0x66, 0x7e) => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.b.get(XMM + reg);
                let size = if self.wide { B8 } else { B4 };
                match rm {
                    Rm::R(r) => {
                        let v = self.b.from_vec(v, self.wide);
                        self.b.set(r, v);
                    }
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.put(Op::StoreV { m, a: v, size });
                    }
                }
            }
            (0xf3 | 0xf2, 0x2a) => {
                let (reg, rm) = self.modrm(0)?;
                let b = self.read(if self.wide { B8 } else { B4 }, rm);
                let a = self.b.get(XMM + reg);
                self.vec_in(Vop(kind, 1, op), reg, a, b, None);
            }
            (0xf3 | 0xf2, 0x2c | 0x2d) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.vector(rm, if kind == 0xf3 { B4 } else { B8 });
                self.vec_out(Vop(kind, 1, op), reg, a, None);
            }
            (0 | 0x66, 0x50) | (0x66, 0xd7) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.vector(rm, B16);
                self.wide = false;
                self.vec_out(Vop(kind, 1, op), reg, a, None);
            }
            (0x66, 0xc4) => {
                let (reg, rm) = self.modrm(1)?;
                let n = self.byte()?;
                let b = self.read(if let Rm::M(_) = rm { B2 } else { B4 }, rm);
                let a = self.b.get(XMM + reg);
                self.wide = false;
                self.vec_in(Vop(kind, 1, op), reg, a, b, Some(n));
            }
            (0x66, 0xc5) => {
                let (reg, rm) = self.modrm(1)?;
                let n = self.byte()?;
                let a = self.vector(rm, B16);
                self.wide = false;
                self.vec_out(Vop(kind, 1, op), reg, a, Some(n));
            }
            (0 | 0x66, 0x2e | 0x2f) => {
                let (reg, rm) = self.modrm(0)?;
                let b = self.vector(rm, if kind == 0 { B4 } else { B8 });
                let a = self.b.get(XMM + reg);
                self.b.put(Op::VecF { op: Vop(kind, 1, op), a, b });
            }
            (0x66, 0x71..=0x73) => {
                let (n, Rm::R(r)) = self.modrm(1)? else { return self.unknown() };
                let by = self.byte()?;
                let n = n & 7;
                if !matches!((op, n), (0x71 | 0x72, 2 | 4 | 6) | (0x73, 2 | 3 | 6 | 7)) {
                    return self.unknown();
                }
                let a = self.b.get(XMM + r);
                let v = self.b.vec_s(op, n, a, by);
                self.b.set(XMM + r, v);
            }
            // emms
            (0, 0x77) => self.b.put(Op::Raw { op: [0, 0x0f, 0x77], len: 0, wide: false, reg: 0, m: None, rm: 0, flags: Fl::Keep }),
            (_, 0x38) => {
                let op = self.byte()?;
                return self.map38(op);
            }
            (0x66, 0x3a) => {
                let op = self.byte()?;
                return self.map3a(op);
            }
            (0, 0x3a) => {
                return match self.byte()? {
                    0x0f => self.mmx3a(),
                    // sha1rnds4
                    0xcc => self.by_function(3, 0xcc, None),
                    _ => self.unknown(),
                };
            }
            _ => return self.mmx(kind, op),
        }
        Some(false)
    }

    fn vec_in(&mut self, op: Vop, reg: u8, a: Val, b: Val, n: Option<u8>) {
        let d = self.b.tmp();
        self.b.put(Op::VecIn { op, d, a, b, wide: self.wide, n });
        self.b.set(XMM + reg, Val::T(d));
    }

    fn vec_out(&mut self, op: Vop, reg: u8, a: Val, n: Option<u8>) {
        let d = self.b.tmp();
        self.b.put(Op::VecOut { op, d, a, wide: self.wide, n });
        self.b.set(reg, Val::T(d));
    }

    fn map38(&mut self, op: u8) -> Done {
        match (self.kind(), op) {
            (0x66 | 0xf3, 0xf6) => return self.add_with(self.rep != 0),
            // movbe
            (0 | 0x66, 0xf0 | 0xf1) => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                let size = self.size();
                let v = if op == 0xf0 { self.read(size, Rm::M(m)) } else { self.b.get(reg) };
                let v = if size == B2 { self.b.bin(Bin::Rol, B2, v, Val::C(8)) } else { self.b.un(Un::Bswap, size, v) };
                if op == 0xf0 { self.set(size, reg, v, false) } else { self.write(size, Rm::M(m), v, false) }
                return Some(false);
            }
            (0xf2, 0xf0 | 0xf1) => return self.sum(op),
            (0, 0xc8..=0xcd) => return self.by_function(2, op, None),
            (0, _) => return self.mmx38(op),
            (0x66, 0xdb..=0xdf) => return self.by_function(2, op, None),
            _ => {}
        }
        if self.kind() != 0x66 {
            return self.unknown();
        }
        let f = form38(op);
        if f != No {
            return self.by_form(Vop(0x66, 2, op), f);
        }
        match op {
            0x17 => {
                let (reg, rm) = self.modrm(0)?;
                let b = self.vector(rm, B16);
                let a = self.b.get(XMM + reg);
                self.b.put(Op::VecF { op: Vop(0x66, 2, op), a, b });
            }
            0x2a => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.vector(rm, B16);
                self.b.set(XMM + reg, v);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    pub(crate) fn map3a(&mut self, op: u8) -> Done {
        let f = form3a(op);
        if f != No {
            return self.by_form(Vop(0x66, 3, op), f);
        }
        if matches!(op, 0x44 | 0x60..=0x63 | 0xdf) {
            return self.by_function(3, op, None);
        }
        let (reg, rm) = self.modrm(1)?;
        let n = self.byte()?;
        let vop = Vop(0x66, 3, op);
        match op {
            // pextrb, pextrw, pextrd and pextrq, extractps
            0x14..=0x17 => {
                let a = self.b.get(XMM + reg);
                self.wide &= op == 0x16;
                let d = self.b.tmp();
                self.b.put(Op::VecOut { op: vop, d, a, wide: self.wide, n: Some(n) });
                match rm {
                    Rm::R(r) => self.b.set(r, Val::T(d)),
                    Rm::M(m) => {
                        let m = self.seg(m);
                        let size = match op {
                            0x14 => B1,
                            0x15 => B2,
                            _ if self.wide => B8,
                            _ => B4,
                        };
                        self.b.store(m, Val::T(d), size);
                    }
                }
            }
            0x20 | 0x22 => {
                let size = match (op, rm) {
                    (0x20, Rm::M(_)) => B1,
                    _ if self.wide => B8,
                    _ => B4,
                };
                // The low byte is taken from the whole register, never from the second one.
                let b = match rm {
                    Rm::R(r) => self.b.get(r),
                    _ => self.read(size, rm),
                };
                let a = self.b.get(XMM + reg);
                self.wide &= op == 0x22;
                self.vec_in(vop, reg, a, b, Some(n));
            }
            0x21 => {
                // From memory it is always the first of its four.
                let (b, n) = match rm {
                    Rm::R(_) => (self.vector(rm, B16), n),
                    _ => (self.vector(rm, B4), n & 0x3f),
                };
                let a = self.b.get(XMM + reg);
                let v = self.b.vec_n(vop, a, b, n);
                self.b.set(XMM + reg, v);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }
}
