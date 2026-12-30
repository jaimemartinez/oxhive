// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2
//! The instructions that begin with 0f, but for those of vectors.
use crate::{Done, FS, GS, PROTECTED, RSP, Reader, Rm, XMM, helpers};
use oxhive_engine_translate::ir::*;

impl Reader<'_> {
    pub(crate) fn two(&mut self, op: u8) -> Done {
        let size = self.size();
        match op {
            0x05 => {
                // What the instruction itself leaves in them.
                let next = self.next();
                self.b.set(1, Val::C(next));
                let f = self.flags_word();
                self.b.set(11, f);
                return self.leave(Why::System, next, 0);
            }
            0x0b | 0xb9 | 0xff => return self.unknown(),
            // sldt, str, verr, verw: there is no local table, and the task has the number that Linux gives it.
            0x00 => {
                let (reg, rm) = self.modrm(0)?;
                match reg & 7 {
                    n @ 0..=1 => {
                        let size = if matches!(rm, Rm::M(_)) { B2 } else { size };
                        self.write(size, rm, Val::C(if n == 0 { 0 } else { 0x40 }), true);
                    }
                    n @ 4..=5 => {
                        let v = self.read(B2, rm);
                        let good = self.b.call(helpers::about, [v, Val::C(n as u64 - 2), ZERO], false, false);
                        self.zero_if(good);
                    }
                    _ => return self.leave(Why::Other, self.pc, PROTECTED),
                }
            }
            // lar, lsl
            0x02 | 0x03 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.read(B2, rm);
                let v = self.b.call(helpers::about, [v, Val::C(op as u64 - 2), ZERO], false, false);
                let old = self.b.get(reg);
                let new = self.if_so(v, v, old);
                self.set(if size == B2 { B2 } else { B8 }, reg, new, true);
                self.zero_if(v);
            }
            0xa0 | 0xa8 => {
                let v = self.segment(if op == 0xa0 { 4 } else { 5 });
                self.push(v, self.stack_size());
            }
            0xa1 | 0xa9 => {
                if self.inside {
                    return self.leave(Why::Other, self.pc, PROTECTED);
                }
                let size = self.stack_size();
                let sp = self.b.get(RSP);
                let v = self.b.load(Mem::at(sp), size, false, false);
                let up = self.b.add_n(sp, 1 << size);
                self.b.set(RSP, up);
                return self.set_segment(if op == 0xa1 { 4 } else { 5 }, v);
            }
            0x01 => match self.byte()? {
                // xgetbv: x87 and the two halves of the vectors.
                0xd0 => {
                    self.b.set(0, Val::C(7));
                    self.b.set(2, ZERO);
                }
                0xf9 => {
                    self.clock();
                    self.b.set(1, ZERO);
                }
                _ => return self.leave(Why::Other, self.pc, PROTECTED),
            },
            // femms
            0x0e => return self.vectors(0x77),
            0x0f => return self.amd(),
            0x0d | 0x18..=0x1f => {
                self.modrm(0)?;
            }
            0x31 => self.clock(),
            0x40..=0x4f => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.read(size, rm);
                let old = self.b.get(reg);
                let v = self.b.pick(op & 15, a, old);
                self.set(size, reg, v, false);
            }
            0x80..=0x8f => {
                let far = self.number(4)?;
                return self.jump_if(op & 15, far);
            }
            0x90..=0x9f => {
                let (_, rm) = self.modrm(0)?;
                let v = self.b.cond(op & 15);
                self.write(B1, rm, v, true);
            }
            0xa2 => {
                self.b.call(helpers::cpuid, [ZERO; 3], false, false);
            }
            0xa3 | 0xab | 0xb3 | 0xbb => {
                let (reg, rm) = self.modrm(0)?;
                let n = self.b.get(reg);
                self.bit(op >> 3 & 3, size, rm, n);
            }
            0xba => {
                let (reg, rm) = self.modrm(1)?;
                let n = self.byte()?;
                if reg & 4 == 0 {
                    return self.unknown();
                }
                self.bit(reg & 3, size, rm, Val::C(n as u64 & ((8 << size) - 1)));
            }
            0xa4 | 0xa5 | 0xac | 0xad => return self.pair(op, size),
            0xaf => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.read(size, rm);
                let a = self.b.get(reg);
                let v = self.b.bin_f(Bin::Mul, size, a, v, Fl::Set);
                self.set(size, reg, v, true);
            }
            0xb0 | 0xb1 | 0xc0 | 0xc1 => {
                let size = if op & 1 == 0 { B1 } else { size };
                let (reg, rm) = self.modrm(0)?;
                let v = self.get(size, reg);
                self.exchange(op < 0xc0, size, reg, rm, v);
            }
            0xb6 | 0xb7 | 0xbe | 0xbf => {
                let (reg, rm) = self.modrm(0)?;
                let (from, sign) = (op & 1, op >= 0xb8);
                let v = match rm {
                    Rm::M(m) => {
                        let m = self.seg(m);
                        self.b.load(m, from, sign, size != B8)
                    }
                    _ => {
                        let v = self.read(from, rm);
                        self.b.ext(v, from, sign, size != B8)
                    }
                };
                self.set(size, reg, v, true);
            }
            0xb8 if self.rep == 0xf3 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.whole_read(size, rm);
                let v = self.b.un(Un::Popcnt, size.max(B4), v);
                self.set(size, reg, v, true);
                // Only Z says something.
                let d = self.b.tmp();
                self.b.put(Op::PickIf { d, t: v, a: Val::C(0x200), b: Val::C(0x4200) });
                self.b.put(Op::SetFlags { a: Val::T(d) });
            }
            // tzcnt and lzcnt, that say how many there are also of 0.
            0xbc | 0xbd if self.rep == 0xf3 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.whole_read(size, rm);
                let v = if size == B4 { self.b.ext(v, B4, false, false) } else { v };
                let s = size.max(B4);
                let n = self.b.un(if op == 0xbc { Un::Ctz } else { Un::Clz }, s, v);
                let n = if size == B2 && op == 0xbd { self.b.bin(Bin::Sub, B4, n, Val::C(16)) } else { n };
                let n = self.if_so(v, n, Val::C(8 << size));
                self.b.bin_f(Bin::And, B4, n, n, Fl::Set);
                self.carry_if(v, false);
                self.set(size, reg, n, false);
            }
            0xbc | 0xbd => {
                // The place of the first or of the last 1. Of 0 nothing is put.
                let (reg, rm) = self.modrm(0)?;
                let v = self.whole_read(size, rm);
                let s = size.max(B4);
                let mut n = self.b.un(if op == 0xbc { Un::Ctz } else { Un::Clz }, s, v);
                if op == 0xbd {
                    n = self.b.bin(Bin::Xor, B4, n, Val::C((8 << s) - 1));
                }
                self.b.bin_f(Bin::And, s, v, v, Fl::Set);
                let old = self.b.get(reg);
                let v = self.b.pick(5, n, old);
                // One of 32 bits does not clean what is above either, if nothing was put.
                self.set(if size == B4 { B8 } else { size }, reg, v, false);
            }
            0xc3 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.b.get(reg);
                self.write(size, rm, v, false);
            }
            0xc7 => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                if reg & 7 == 4 {
                    self.save_all(m, true);
                    return Some(false);
                }
                if reg & 7 != 1 {
                    return self.unknown();
                }
                let m = self.seg(m);
                self.exchange_pair(m);
            }
            0xc8..=0xcf => {
                let r = op & 7 | (self.rex & 1) << 3;
                let v = self.b.get(r);
                let size = size.max(B4);
                let v = self.b.un(Un::Bswap, size, v);
                self.set(size, r, v, true);
            }
            0xae => return self.group15(size),
            _ => return self.vectors(op),
        }
        Some(false)
    }

    /// With nothing above it, also when it is of 16 bits.
    fn whole_read(&mut self, size: Size, rm: Rm) -> Val {
        let v = self.read(size, rm);
        if size == B2 { self.b.ext(v, B2, false, false) } else { v }
    }

    fn pair(&mut self, op: u8, size: Size) -> Done {
        let by_number = op & 1 == 0;
        let (reg, rm) = self.modrm(by_number as usize)?;
        let n = if by_number { Val::C(self.byte()? as u64 & if size == B8 { 63 } else { 31 }) } else { self.b.get(1) };
        if n == ZERO {
            return Some(false);
        }
        let a = self.read(size, rm);
        let other = self.b.get(reg);
        let left = op < 0xa8;
        let (hi, lo) = if left { (a, other) } else { (other, a) };
        let f = if by_number { Fl::Set } else { Fl::Part };
        let mut d = self.b.tmp();
        if let Rm::M(_) = rm {
            // Once for the memory and once for the flags, that may only change after it.
            self.b.put(Op::Pair { left, size, d, hi, lo, n, f: Fl::Keep });
            self.write(size, rm, Val::T(d), true);
            d = self.b.tmp();
        }
        self.b.put(Op::Pair { left, size, d, hi, lo, n, f });
        if let Rm::R(_) = rm {
            self.write(size, rm, Val::T(d), true);
        }
        Some(false)
    }

    fn group15(&mut self, size: Size) -> Done {
        let (reg, rm) = self.modrm(0)?;
        match (reg & 7, rm) {
            (5..=7, Rm::R(_)) if self.rep == 0 => self.b.put(Op::Fence),
            (n @ 0..=3, Rm::R(r)) if self.rep == 0xf3 => {
                // rdfsbase, rdgsbase, wrfsbase, wrgsbase
                let g = if n & 1 == 0 { FS } else { GS };
                if n < 2 {
                    let v = self.b.get(g);
                    self.set(size, r, v, false);
                } else {
                    let v = self.b.get(r);
                    let v = if size == B8 { v } else { self.b.ext(v, B4, false, false) };
                    self.b.set(g, v);
                }
            }
            (2, Rm::M(_)) => {
                let a = self.read(B4, rm);
                self.b.put(Op::SetRound { a });
            }
            (3, Rm::M(_)) => {
                let d = self.b.tmp();
                self.b.put(Op::GetRound { d });
                self.write(B4, rm, Val::T(d), true);
            }
            (n @ 0..=1, Rm::M(m)) => {
                let m = self.seg(m);
                // The node's own does what is of the x87; its vectors are not all where the guest has them.
                self.b.put(Op::Raw { op: [0, 1, 0xae], len: 1, wide: self.wide, reg: n, m: Some(m), rm: 0, flags: Fl::Keep });
                for i in 0..16 {
                    let at = m.plus(160 + 16 * i as i32);
                    if n == 0 {
                        let v = self.b.get(XMM + i);
                        self.b.put(Op::StoreV { m: at, a: v, size: B16 });
                    } else {
                        let v = self.b.load_v(at, B16);
                        self.b.set(XMM + i, v);
                    }
                }
            }
            (7, Rm::M(_)) => {}
            (4 | 6, Rm::M(m)) => self.save_all(m, false),
            (5, Rm::M(m)) => self.restore_all(m),
            _ => return self.unknown(),
        }
        Some(false)
    }

    fn clock(&mut self) {
        let d = self.b.tmp();
        self.b.put(Op::Clock { d });
        let lo = self.b.ext(Val::T(d), B4, false, false);
        let hi = self.b.bin(Bin::Shr, B8, Val::T(d), Val::C(32));
        self.b.set(0, lo);
        self.b.set(2, hi);
    }

    fn bit(&mut self, how: u8, size: Size, rm: Rm, n: Val) {
        match rm {
            Rm::R(r) => {
                let a = self.b.get(r);
                let d = self.b.tmp();
                self.b.put(Op::Bit { how, size, d, a, n });
                if how != 0 {
                    self.set(size, r, Val::T(d), false);
                }
            }
            Rm::M(m) => {
                let mut m = self.seg(m);
                if n.known().is_none() {
                    // It goes as far as the number says.
                    let n = self.b.ext(n, size, true, false);
                    let far = self.b.bin(Bin::Sar, B8, n, Val::C(3 + size as u64));
                    let index = self.b.bin(Bin::Shl, B8, far, Val::C(size as u64));
                    let at = self.lea(&m);
                    m = Mem { index, ..Mem::at(at) };
                }
                let a = if how == 0 {
                    self.b.load(m, size, false, false)
                } else {
                    let n = self.b.bin(Bin::And, B4, n, Val::C((8 << size) - 1));
                    let one = self.b.bin(Bin::Shl, B8, Val::C(1), n);
                    let (op, a) = match how {
                        1 => (Locked::Or, one),
                        2 => (Locked::And, self.b.un(Un::Not, B8, one)),
                        _ => (Locked::Xor, one),
                    };
                    let d = self.b.tmp();
                    self.b.put(Op::Fetch { op, d, m, a, size, f: Fl::Keep });
                    Val::T(d)
                };
                let d = self.b.tmp();
                self.b.put(Op::Bit { how: 0, size, d, a, n });
            }
        }
    }

    /// `cmpxchg` and `xadd`.
    fn exchange(&mut self, compare: bool, size: Size, reg: u8, rm: Rm, v: Val) {
        match (compare, rm) {
            (true, Rm::M(m)) => {
                let m = self.seg(m);
                let rax = self.b.get(0);
                let old = if size == B4 { self.b.ext(rax, B4, false, false) } else { rax };
                let d = self.b.tmp();
                self.b.put(Op::Swap { d, m, old, new: v, size, f: Fl::Set });
                if size == B4 {
                    // What is above in RAX only changes if it was not equal.
                    let v = self.b.pick(4, rax, Val::T(d));
                    self.b.set(0, v);
                } else {
                    self.set(size, 0, Val::T(d), true);
                }
            }
            (true, Rm::R(r)) => {
                let (a, there) = (self.b.get(0), self.get(size, r));
                self.b.bin_f(Bin::Sub, size, a, there, Fl::Set);
                if size == B4 {
                    // What is above is cleaned only in the one that is written.
                    let (v, low) = (self.b.ext(v, B4, false, false), self.b.ext(there, B4, false, false));
                    let new = self.b.pick(4, v, there);
                    let acc = self.b.pick(4, a, low);
                    self.b.set(0, acc);
                    self.b.set(r, new);
                    return;
                }
                let new = self.b.pick(4, v, there);
                let acc = self.b.pick(4, a, there);
                self.set(size, 0, acc, false);
                self.set(size, r, new, false);
            }
            (false, Rm::M(m)) => {
                let m = self.seg(m);
                let d = self.b.tmp();
                self.b.put(Op::Fetch { op: Locked::Add, d, m, a: v, size, f: Fl::Set });
                self.set(size, reg, Val::T(d), false);
            }
            (false, Rm::R(r)) => {
                let there = self.get(size, r);
                let sum = self.b.bin_f(Bin::Add, size, there, v, Fl::Set);
                self.set(size, reg, there, false);
                self.set(size, r, sum, true);
            }
        }
    }

    /// `cmpxchg8b` and `cmpxchg16b`: only Z changes.
    fn exchange_pair(&mut self, m: Mem) {
        let (a, d, b, c) = (self.b.get(0), self.b.get(2), self.b.get(3), self.b.get(1));
        let differs;
        if self.wide {
            let (lo, hi) = (self.b.tmp(), self.b.tmp());
            self.b.put(Op::Swap2 { lo, hi, m, old: [a, d], new: [b, c] });
            let x = self.b.bin(Bin::Xor, B8, Val::T(lo), a);
            let y = self.b.bin(Bin::Xor, B8, Val::T(hi), d);
            differs = self.b.bin(Bin::Or, B8, x, y);
            self.b.set(0, Val::T(lo));
            self.b.set(2, Val::T(hi));
        } else {
            // Two halves of 32 bits are one of 64.
            let join = |s: &mut Build, lo: Val, hi: Val| {
                let l = s.ext(lo, B4, false, false);
                let h = s.bin(Bin::Shl, B8, hi, Val::C(32));
                s.bin(Bin::Or, B8, l, h)
            };
            let (old, new) = (join(self.b, a, d), join(self.b, b, c));
            let there = self.b.tmp();
            self.b.put(Op::Swap { d: there, m, old, new, size: B8, f: Fl::Keep });
            differs = self.b.bin(Bin::Xor, B8, Val::T(there), old);
            let lo = self.b.ext(Val::T(there), B4, false, false);
            let hi = self.b.bin(Bin::Shr, B8, Val::T(there), Val::C(32));
            for (g, old, new) in [(0, a, lo), (2, d, hi)] {
                let t = self.b.tmp();
                self.b.put(Op::PickIf { d: t, t: differs, a: new, b: old });
                self.b.set(g, Val::T(t));
            }
        }
        let f = self.flags();
        let no = self.b.bin(Bin::And, B4, f, Val::C(0xbfff));
        let yes = self.b.bin(Bin::Or, B4, no, Val::C(0x4000));
        let r = self.b.tmp();
        self.b.put(Op::PickIf { d: r, t: differs, a: no, b: yes });
        self.b.put(Op::SetFlags { a: Val::T(r) });
    }
}
