// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volumes 1 and 2 (MMX, SSE4.2, AES, PCLMULQDQ, XSAVE); AMD 3DNow! Technology Manual, 21928; FIPS 197
//! What is seldom used: the registers of MMX, that are those of the x87 in the node too; texts, ciphers, 3DNow!, and `xsave`.
use crate::avx::{HAND, UPPER};
use crate::{Done, Reader, Rm, XMM, helpers};
use oxhive_engine_translate::ir::*;

impl Reader<'_> {
    fn mm(&mut self, r: u8) -> Val {
        self.b.call(helpers::mmx_out, [Val::C(r as u64 & 7), ZERO, ZERO], false, false)
    }

    fn set_mm(&mut self, r: u8, v: Val) {
        self.b.call(helpers::mmx_in, [Val::C(r as u64 & 7), v, ZERO], false, false);
    }

    fn mm_or(&mut self, rm: Rm, size: Size) -> Val {
        match rm {
            Rm::R(r) => self.mm(r),
            m => self.read(size, m),
        }
    }

    /// `op` of the node, as it is, with the registers of MMX.
    fn as_is(&mut self, map: u8, op: u8) -> Done {
        let (reg, rm) = self.modrm(0)?;
        let (m, r) = match rm {
            Rm::R(r) => (None, r & 7),
            Rm::M(m) => (Some(self.seg(m)), 0),
        };
        self.b.put(Op::Raw { op: [0, map, op], len: 1, wide: false, reg: reg & 7, m, rm: r, flags: Fl::Keep });
        Some(false)
    }

    /// One without prefix, or with those that move between MMX and SSE.
    pub(crate) fn mmx(&mut self, kind: u8, op: u8) -> Done {
        let v = |s: &mut Self, w| s.b.to_vec(w, true);
        match (kind, op) {
            (0, 0x60..=0x6b | 0x74..=0x76 | 0xd1..=0xd5 | 0xd8..=0xdf | 0xe0..=0xe5 | 0xe8..=0xef | 0xf1..=0xf6 | 0xf8..=0xfe) => return self.as_is(1, op),
            (0, 0x6e) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.read(if self.wide { B8 } else { B4 }, rm);
                let a = if self.wide { a } else { self.b.ext(a, B4, false, false) };
                self.set_mm(reg, a);
            }
            (0, 0x7e) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.mm(reg);
                self.write(if self.wide { B8 } else { B4 }, rm, a, false);
            }
            (0, 0x6f) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.mm_or(rm, B8);
                self.set_mm(reg, a);
            }
            (0, 0x7f | 0xe7) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.mm(reg);
                match rm {
                    Rm::R(r) => self.set_mm(r, a),
                    m => self.write(B8, m, a, true),
                }
            }
            // The rest goes by the same operation of SSE.
            (0, 0x70) => {
                let (reg, rm) = self.modrm(1)?;
                let a = self.mm_or(rm, B8);
                let n = self.byte()?;
                let a = v(self, a);
                let a = self.b.vec_n(Vop(0xf2, 1, 0x70), a, a, n);
                let a = self.b.from_vec(a, true);
                self.set_mm(reg, a);
            }
            (0, 0x71..=0x73) => {
                let (n, Rm::R(r)) = self.modrm(1)? else { return self.unknown() };
                let by = self.byte()?;
                if !matches!((op, n & 7), (0x71 | 0x72, 2 | 4 | 6) | (0x73, 2 | 6)) {
                    return self.unknown();
                }
                let a = self.mm(r);
                let a = v(self, a);
                let a = self.b.vec_s(op, n & 7, a, by);
                let a = self.b.from_vec(a, true);
                self.set_mm(r, a);
            }
            (0, 0xc4) => {
                let (reg, rm) = self.modrm(1)?;
                let at = (self.byte()? as u64 & 3) * 16;
                let w = self.read(if let Rm::M(_) = rm { B2 } else { B4 }, rm);
                let w = self.b.ext(w, B2, false, false);
                let w = self.b.bin(Bin::Shl, B8, w, Val::C(at));
                let a = self.mm(reg);
                let a = self.b.bin(Bin::And, B8, a, Val::C(!(0xffff << at)));
                let a = self.b.bin(Bin::Or, B8, a, w);
                self.set_mm(reg, a);
            }
            (0, 0xc5) => {
                let (reg, Rm::R(r)) = self.modrm(1)? else { return self.unknown() };
                let at = (self.byte()? as u64 & 3) * 16;
                let a = self.mm(r);
                let a = self.b.bin(Bin::Shr, B8, a, Val::C(at));
                let a = self.b.ext(a, B2, false, false);
                self.b.set(reg, a);
            }
            (0, 0xd7) => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let a = self.mm(r);
                let a = v(self, a);
                let d = self.b.tmp();
                self.b.put(Op::VecOut { op: Vop(0x66, 1, 0xd7), d, a, wide: false, n: None });
                let a = self.b.bin(Bin::And, B4, Val::T(d), Val::C(0xff));
                self.b.set(reg, a);
            }
            // maskmovq
            (0, 0xf7) => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let (a, mask) = (self.mm(reg), self.mm(r));
                self.by_mask(&[(a, mask)]);
            }
            (0x66, 0xf7) => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let parts = [(XMM + reg, XMM + r); 2];
                let mut all = [(ZERO, ZERO); 2];
                for (i, (a, m)) in parts.into_iter().enumerate() {
                    let (mut a, mut m) = (self.b.get(a), self.b.get(m));
                    if i == 1 {
                        a = self.b.vec(Vop(0x66, 1, 0x6d), a, a);
                        m = self.b.vec(Vop(0x66, 1, 0x6d), m, m);
                    }
                    all[i] = (self.b.from_vec(a, true), self.b.from_vec(m, true));
                }
                self.by_mask(&all);
            }
            // movdq2q and movq2dq
            (0xf2, 0xd6) => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let a = self.b.get(XMM + (r | (self.rex & 1) << 3));
                let a = self.b.from_vec(a, true);
                self.set_mm(reg, a);
            }
            (0xf3, 0xd6) => {
                let (reg, Rm::R(r)) = self.modrm(0)? else { return self.unknown() };
                let a = self.mm(r);
                let a = v(self, a);
                self.b.set(XMM + reg, a);
            }
            // Two numbers of MMX to numbers with a point, and back.
            (0 | 0x66, 0x2a) => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.mm_or(rm, B8);
                let a = v(self, a);
                let a = if kind == 0 {
                    let a = self.b.vec(Vop(0, 1, 0x5b), a, a);
                    let old = self.b.get(XMM + reg);
                    self.b.vec(Vop(0xf2, 1, 0x10), old, a)
                } else {
                    self.b.vec(Vop(0xf3, 1, 0xe6), a, a)
                };
                self.b.set(XMM + reg, a);
            }
            (0 | 0x66, 0x2c | 0x2d) => {
                let (reg, rm) = self.modrm(0)?;
                let a = match rm {
                    Rm::R(r) => self.b.get(XMM + r),
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.load_v(m, if kind == 0 { B8 } else { B16 })
                    }
                };
                let by = match (kind, op) {
                    (0, 0x2c) => Vop(0xf3, 1, 0x5b),
                    (0, _) => Vop(0x66, 1, 0x5b),
                    (_, 0x2c) => Vop(0x66, 1, 0xe6),
                    _ => Vop(0xf2, 1, 0xe6),
                };
                let a = self.b.vec(by, a, a);
                let a = self.b.from_vec(a, true);
                self.set_mm(reg, a);
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    pub(crate) fn mmx38(&mut self, op: u8) -> Done {
        if matches!(op, 0x00..=0x0b | 0x1c..=0x1e) { self.as_is(2, op) } else { self.unknown() }
    }

    /// `palignr`
    pub(crate) fn mmx3a(&mut self) -> Done {
        let (reg, rm) = self.modrm(1)?;
        let b = self.mm_or(rm, B8);
        let n = self.byte()?;
        let a = self.mm(reg);
        let (a, b) = (self.b.to_vec(a, true), self.b.to_vec(b, true));
        let v = self.b.vec(Vop(0x66, 1, 0x6c), b, a);
        let v = self.b.vec_s(0x73, 3, v, n);
        let v = self.b.from_vec(v, true);
        self.set_mm(reg, v);
        Some(false)
    }

    /// Writes at RDI the bytes whose mask has its upper bit.
    fn by_mask(&mut self, parts: &[(Val, Val)]) {
        let di = self.b.get(7);
        let at = self.seg(Mem::at(di));
        let at = self.lea(&at);
        for (k, (a, mask)) in parts.iter().enumerate() {
            for i in 0..8 {
                let top = self.b.bin(Bin::And, B8, *mask, Val::C(0x80 << (8 * i)));
                let there = self.b.add_n(at, (8 * k + i) as i64);
                let to = self.if_so(top, there, Val::C(helpers::nowhere()));
                let v = self.b.bin(Bin::Shr, B8, *a, Val::C(8 * i as u64));
                self.b.store(Mem::at(to), v, B1);
            }
        }
    }

    pub(crate) fn amd(&mut self) -> Done {
        let (reg, rm) = self.modrm(1)?;
        let b = self.mm_or(rm, B8);
        let op = self.byte()?;
        if !helpers::is_3d(op) {
            return self.unknown();
        }
        let a = self.mm(reg);
        let v = self.b.call(helpers::three_d, [Val::C(op as u64), a, b], false, false);
        self.set_mm(reg, v);
        Some(false)
    }

    /// `crc32`
    pub(crate) fn sum(&mut self, op: u8) -> Done {
        let size = if op == 0xf0 { B1 } else { self.size() };
        let (reg, rm) = self.modrm(0)?;
        let v = self.read(size, rm);
        let a = self.b.get(reg);
        let r = self.b.call(helpers::sum, [a, v, Val::C(size as u64)], false, false);
        self.b.set(reg, r);
        Some(false)
    }

    /// Those of texts, ciphers and products without carry: the operands go to a function. `v`: the first operand, if it is not that of ModRM.
    pub(crate) fn by_function(&mut self, map: u8, op: u8, v: Option<u8>) -> Done {
        let n = map == 3;
        let (reg, rm) = self.modrm(n as usize)?;
        let b = match rm {
            Rm::R(r) => self.b.get(XMM + r),
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.load_v(m, B16)
            }
        };
        let n = if n { self.byte()? } else { 0 };
        let vex = v.is_some();
        let a = self.b.get(XMM + if map == 3 && op != 0x44 { reg } else { v.unwrap_or(reg) });
        self.b.set(HAND, a);
        self.b.set(HAND + 1, b);
        if map == 2 && op == 0xcb {
            let k = self.b.get(XMM);
            self.b.set(HAND + 2, k);
        }
        if map == 3 && (0x60..0x64).contains(&op) {
            let (la, lb) = if op < 0x62 { (self.b.get(0), self.b.get(2)) } else { (ZERO, ZERO) };
            let how = n as u64 | (op as u64) << 8 | (self.wide as u64) << 16;
            let r = self.b.call(helpers::texts, [Val::C(how), la, lb], false, false);
            let f = self.b.bin(Bin::Shr, B8, r, Val::C(32));
            self.b.put(Op::SetFlags { a: f });
            if op & 1 != 0 {
                let r = self.b.ext(r, B4, false, false);
                self.b.set(1, r);
            } else {
                let r = self.b.get(HAND);
                self.b.set(XMM, r);
                if vex {
                    self.zero_vector(UPPER);
                }
            }
            return Some(false);
        }
        self.b.call(helpers::cipher, [Val::C(op as u64 | (map as u64 & 1) << 8), Val::C(n as u64), ZERO], false, false);
        let r = self.b.get(HAND);
        self.b.set(XMM + reg, r);
        if vex {
            self.zero_vector(UPPER + reg);
        }
        Some(false)
    }

    /// `xsave` and its kin with the three parts that there are, always all of them: x87, the lower halves and the upper ones.
    pub(crate) fn save_all(&mut self, m: Mem, together: bool) {
        let m = self.seg(m);
        self.b.put(Op::Raw { op: [0, 1, 0xae], len: 1, wide: true, reg: 0, m: Some(m), rm: 0, flags: Fl::Keep });
        for i in 0..16 {
            for (at, r) in [(160, XMM), (576, UPPER)] {
                let a = self.b.get(r + i);
                self.b.put(Op::StoreV { m: m.plus(at + 16 * i as i32), a, size: B16 });
            }
        }
        for (i, v) in [7, if together { 1 << 63 | 7 } else { 0 }, 0, 0, 0, 0, 0, 0].into_iter().enumerate() {
            self.b.store(m.plus(512 + 8 * i as i32), Val::C(v), B8);
        }
    }

    /// And back: of what is asked for in EAX, what the area has, or what there is at the beginning.
    pub(crate) fn restore_all(&mut self, m: Mem) {
        let m = self.seg(m);
        let asked = self.b.get(0);
        let has = self.b.load(m.plus(512), B8, false, false);
        for (bit, at, r) in [(2, 160, XMM), (4, 576, UPPER)] {
            let mut masks = [ZERO; 2];
            for (mask, of) in masks.iter_mut().zip([asked, has]) {
                let t = self.b.bin(Bin::And, B4, of, Val::C(bit));
                let t = self.if_so(t, Val::C(u64::MAX), ZERO);
                let t = self.b.to_vec(t, true);
                *mask = self.b.vec(Vop(0x66, 1, 0x6c), t, t);
            }
            for i in 0..16 {
                let v = self.b.load_v(m.plus(at + 16 * i as i32), B16);
                let v = self.b.vec(Vop(0x66, 1, 0xdb), v, masks[1]);
                let old = self.b.get(r + i);
                let v = self.mix(masks[0], old, v);
                self.b.set(r + i, v);
            }
        }
        // The first bytes are read here, so that a fault is of the instruction.
        let round = self.b.load(m.plus(24), B4, false, false);
        let at = self.lea(&m);
        self.b.call(helpers::x87_in, [at, asked, has], false, false);
        let t = self.b.bin(Bin::And, B4, asked, Val::C(6));
        let now = self.b.tmp();
        self.b.put(Op::GetRound { d: now });
        let round = self.b.bin(Bin::And, B4, round, Val::C(0xffff));
        let a = self.if_so(t, round, Val::T(now));
        self.b.put(Op::SetRound { a });
    }
}
