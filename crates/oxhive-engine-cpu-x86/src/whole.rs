// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2
//! Whole numbers, jumps, strings and the rest of the instructions of one byte.
use crate::{Done, FS, GS, PROTECTED, RSP, Reader, Rm, SEGMENTS, WAY, helpers};
use oxhive_engine_translate::ir::*;

/// The numbers of the segments of code and of the stack in a program of 64 bits.
const CODE: u64 = 0x33;
const STACK: u64 = 0x2b;
const GROUP: [Bin; 7] = [Bin::Add, Bin::Or, Bin::Adc, Bin::Sbb, Bin::And, Bin::Sub, Bin::Xor];
const SHIFTS: [Bin; 8] = [Bin::Rol, Bin::Ror, Bin::Rcl, Bin::Rcr, Bin::Shl, Bin::Shr, Bin::Shl, Bin::Sar];

impl Reader<'_> {
    /// `rm = rm op v`; the eighth one only compares.
    fn group(&mut self, op: u8, size: Size, rm: Rm, v: Val) {
        if op == 7 {
            let a = self.read(size, rm);
            self.b.bin_f(Bin::Sub, size, a, v, Fl::Set);
            return;
        }
        let op = GROUP[op as usize];
        match rm {
            Rm::R(r) => {
                let a = self.get(size, r);
                let v = self.b.bin_f(op, size, a, v, Fl::Set);
                self.set(size, r, v, true);
            }
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.put(Op::Change { op, m, a: v, size, f: Fl::Set, lock: self.lock });
            }
        }
    }

    fn shift(&mut self, n: u8, size: Size, rm: Rm, by: Val) {
        let op = SHIFTS[n as usize];
        let f = match by {
            Val::C(c) => {
                if c & if size == B8 { 63 } else { 31 } == 0 {
                    // Nothing happens, but to the high half of one of 32 bits.
                    if let (Rm::R(r), B4) = (rm, size) {
                        let v = self.b.get(r);
                        self.set(B4, r, v, false);
                    }
                    return;
                }
                if matches!(op, Bin::Shl | Bin::Shr | Bin::Sar) { Fl::Set } else { Fl::Part }
            }
            _ => Fl::Part,
        };
        match rm {
            Rm::R(r) => {
                let a = self.get(size, r);
                // The node cleans what is above also when it shifts by 0.
                let v = self.b.bin_f(op, size, a, by, f);
                self.set(size, r, v, true);
            }
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.put(Op::Change { op, m, a: by, size, f, lock: false });
            }
        }
    }

    pub(crate) fn push(&mut self, v: Val, size: Size) {
        let sp = self.b.get(RSP);
        let n = 1 << size;
        self.b.store(Mem::at(sp).plus(-n), v, size);
        let sp = self.b.add_n(sp, -n as i64);
        self.b.set(RSP, sp);
    }

    fn pop(&mut self, size: Size) -> Val {
        let sp = self.b.get(RSP);
        let v = self.b.load(Mem::at(sp), size, false, false);
        let sp = self.b.add_n(sp, 1 << size);
        self.b.set(RSP, sp);
        v
    }

    fn call(&mut self, to: Val) -> Done {
        let back = self.next();
        self.push(Val::C(back), B8);
        self.b.far = true;
        self.b.finish(match to {
            Val::C(c) => End::Go(To::Out(c)),
            v => End::Jump(v),
        });
        Some(true)
    }

    pub(crate) fn jump_if(&mut self, cc: u8, far: i64) -> Done {
        let next = self.next();
        self.b.finish(End::If { cc, yes: To::Out(next.wrapping_add(far as u64)), no: To::Out(next) });
        Some(true)
    }

    pub(crate) fn one(&mut self, op: u8) -> Done {
        let size = if op & 1 == 0 { B1 } else { self.size() };
        // The number of register that goes in the operation itself.
        let r = op & 7 | (self.rex & 1) << 3;
        match op {
            0x00..=0x3f if op & 7 < 6 => {
                let n = op >> 3;
                match op & 7 {
                    0 | 1 => {
                        let (reg, rm) = self.modrm(0)?;
                        let v = self.get(size, reg);
                        self.group(n, size, rm, v);
                    }
                    2 | 3 => {
                        let (reg, rm) = self.modrm(0)?;
                        let v = self.read(size, rm);
                        self.group(n, size, Rm::R(reg), v);
                    }
                    _ => {
                        let v = self.number(1 << size.min(B4))?;
                        self.group(n, size, Rm::R(0), Val::C(v as u64));
                    }
                }
            }
            0x50..=0x57 => {
                let v = self.b.get(r);
                self.push(v, self.stack_size());
            }
            0x58..=0x5f => {
                let size = self.stack_size();
                let v = self.pop(size);
                self.set(size, r, v, true);
            }
            0x63 => {
                let (reg, rm) = self.modrm(0)?;
                let v = match rm {
                    Rm::M(m) if self.wide => {
                        let m = self.seg(m);
                        self.b.load(m, B4, true, false)
                    }
                    _ => {
                        let v = self.read(B4, rm);
                        if self.wide { self.b.ext(v, B4, true, false) } else { v }
                    }
                };
                self.set(self.size(), reg, v, false);
            }
            0x68 | 0x6a => {
                let v = self.number(if op == 0x6a { 1 } else { 1 << self.size().min(B4) })?;
                self.push(Val::C(v as u64), self.stack_size());
            }
            0x69 | 0x6b => {
                let size = self.size();
                let n = if op == 0x6b { 1 } else { 1 << size.min(B4) };
                let (reg, rm) = self.modrm(n)?;
                let a = self.read(size, rm);
                let c = self.number(n)?;
                let v = self.b.bin_f(Bin::Mul, size, a, Val::C(c as u64), Fl::Set);
                self.set(size, reg, v, true);
            }
            0x70..=0x7f => {
                let far = self.number(1)?;
                return self.jump_if(op & 15, far);
            }
            0x80 | 0x81 | 0x83 => {
                let n = if op == 0x81 { 1 << size.min(B4) } else { 1 };
                let (reg, rm) = self.modrm(n)?;
                let v = self.number(n)?;
                self.group(reg & 7, size, rm, Val::C(v as u64));
            }
            0x84 | 0x85 => {
                let (reg, rm) = self.modrm(0)?;
                let a = self.read(size, rm);
                let v = self.get(size, reg);
                self.b.bin_f(Bin::And, size, a, v, Fl::Set);
            }
            0x86 | 0x87 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.get(size, reg);
                match rm {
                    Rm::R(r) => {
                        let other = self.get(size, r);
                        self.set(size, r, v, false);
                        self.set(size, reg, other, false);
                    }
                    Rm::M(m) => {
                        let m = self.seg(m);
                        let d = self.b.tmp();
                        self.b.put(Op::Fetch { op: Locked::Xchg, d, m, a: v, size, f: Fl::Keep });
                        self.set(size, reg, Val::T(d), false);
                    }
                }
            }
            0x88 | 0x89 => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.get(size, reg);
                self.write(size, rm, v, false);
            }
            0x8a | 0x8b => {
                let (reg, rm) = self.modrm(0)?;
                let v = self.read(size, rm);
                self.set(size, reg, v, matches!(rm, Rm::M(_)));
            }
            0x8d => {
                let (reg, Rm::M(m)) = self.modrm(0)? else { return self.unknown() };
                let v = self.lea(&m);
                self.set(self.size(), reg, v, false);
            }
            // The number of a segment. A program sees always the same code and stack.
            0x8c => {
                let (reg, rm) = self.modrm(0)?;
                let v = match reg & 7 {
                    1 => Val::C(CODE),
                    2 => Val::C(STACK),
                    6 | 7 => return self.unknown(),
                    r => self.segment(r),
                };
                let size = if matches!(rm, Rm::M(_)) { B2 } else { self.size() };
                self.write(size, rm, v, true);
            }
            0x8e => {
                let (reg, rm) = self.modrm(0)?;
                if matches!(reg & 7, 1 | 6 | 7) {
                    return self.unknown();
                }
                let v = self.read(B2, rm);
                return self.set_segment(reg & 7, v);
            }
            0x8f => {
                // An address that counts from the stack sees it as it is after.
                let size = self.stack_size();
                let from_stack = self.peek(0)? & 7 == 4 && self.peek(1)? & 7 == 4 && self.rex & 1 == 0;
                let sp = self.b.get(RSP);
                let v = self.b.load(Mem::at(sp), size, false, false);
                let (_, rm) = self.modrm(0)?;
                let up = self.b.add_n(sp, 1 << size);
                match rm {
                    Rm::M(m) => {
                        self.write(size, Rm::M(if from_stack { m.plus(1 << size) } else { m }), v, true);
                        self.b.set(RSP, up);
                    }
                    Rm::R(_) => {
                        self.b.set(RSP, up);
                        self.write(size, rm, v, true);
                    }
                }
            }
            0x90 if self.rex & 1 == 0 => {}
            0x90..=0x97 => {
                let size = self.size();
                let (a, c) = (self.b.get(0), self.b.get(r));
                self.set(size, r, a, false);
                self.set(size, 0, c, false);
            }
            0x98 => {
                let size = self.size();
                let a = self.b.get(0);
                let v = self.b.ext(a, size - 1, true, size != B8);
                self.set(size, 0, v, true);
            }
            0x99 => {
                let size = self.size();
                let a = self.b.get(0);
                let a = if size == B2 { self.b.ext(a, B2, true, true) } else { a };
                let v = self.b.bin(Bin::Sar, size.max(B4), a, Val::C(if size == B8 { 63 } else { 31 }));
                self.set(size, 2, v, true);
            }
            0x9b => self.b.put(Op::Raw { op: [0, 0, 0x9b], len: 0, wide: false, reg: 0, m: None, rm: 0, flags: Fl::Keep }),
            0x9c => {
                let v = self.flags_word();
                self.push(v, self.stack_size());
            }
            0x9d => {
                let size = self.stack_size();
                let v = self.pop(size);
                self.set_flags_word(v);
            }
            0x9e => {
                let f = self.flags();
                let o = self.b.bin(Bin::And, B4, f, Val::C(1));
                let a = self.b.get(0);
                let a = self.b.bin(Bin::And, B4, a, Val::C(0xd500));
                let a = self.b.bin(Bin::Or, B4, a, o);
                self.b.put(Op::SetFlags { a });
            }
            0x9f => {
                let f = self.flags();
                let b = self.b.bin(Bin::Shr, B4, f, Val::C(8));
                let a = self.b.get(0);
                let d = self.b.tmp();
                self.b.put(Op::Put { d, a, b, size: B1, high: true });
                self.b.set(0, Val::T(d));
            }
            0xa0..=0xa3 => {
                let at = if self.short { self.number(4)? as u32 as u64 } else { self.number(8)? as u64 };
                let rm = Rm::M(Mem::at(Val::C(at)));
                if op < 0xa2 {
                    let v = self.read(size, rm);
                    self.set(size, 0, v, true);
                } else {
                    let v = self.b.get(0);
                    self.write(size, rm, v, false);
                }
            }
            0xa4..=0xa7 | 0xaa..=0xaf => return self.string(op, size),
            0xa8 | 0xa9 => {
                let v = self.number(1 << size.min(B4))?;
                let a = self.b.get(0);
                self.b.bin_f(Bin::And, size, a, Val::C(v as u64), Fl::Set);
            }
            0xb0..=0xb7 => {
                let v = self.byte()?;
                self.set(B1, r, Val::C(v as u64), true);
            }
            0xb8..=0xbf => {
                let size = self.size();
                let v = self.number(1 << size)? as u64 & mask(size);
                self.set(size, r, Val::C(v), true);
            }
            0xc0 | 0xc1 => {
                let (n, rm) = self.modrm(1)?;
                let by = self.byte()?;
                self.shift(n & 7, size, rm, Val::C(by as u64));
            }
            0xd0 | 0xd1 => {
                let (n, rm) = self.modrm(0)?;
                self.shift(n & 7, size, rm, Val::C(1));
            }
            0xd2 | 0xd3 => {
                let (n, rm) = self.modrm(0)?;
                let by = self.b.get(1);
                self.shift(n & 7, size, rm, by);
            }
            0xc2 | 0xc3 => {
                let more = if op == 0xc2 { self.number(2)? as u16 as i64 } else { 0 };
                let sp = self.b.get(RSP);
                let to = self.b.load(Mem::at(sp), B8, false, false);
                let sp = self.b.add_n(sp, 8 + more);
                self.b.set(RSP, sp);
                self.b.finish(End::Jump(to));
                return Some(true);
            }
            0xc6 | 0xc7 => {
                let n = 1 << size.min(B4);
                let (reg, rm) = self.modrm(n)?;
                if reg & 7 != 0 {
                    return self.unknown();
                }
                let v = self.number(n)? as u64 & mask(size);
                self.write(size, rm, Val::C(v), true);
            }
            // enter
            0xc8 => {
                let room = self.number(2)? as u16 as i64;
                let level = self.byte()? & 31;
                let size = self.stack_size();
                let bp = self.b.get(5);
                self.push(bp, size);
                let frame = self.b.get(RSP);
                for i in 1..level as i32 {
                    let v = self.b.load(Mem::at(bp).plus(-(i << size)), size, false, false);
                    self.push(v, size);
                }
                if level != 0 {
                    self.push(frame, size);
                }
                self.set(size, 5, frame, true);
                let sp = self.b.get(RSP);
                let sp = self.b.add_n(sp, -room);
                self.b.set(RSP, sp);
            }
            0xc9 => {
                let bp = self.b.get(5);
                let v = self.b.load(Mem::at(bp), B8, false, false);
                let sp = self.b.add_n(bp, 8);
                self.b.set(RSP, sp);
                self.b.set(5, v);
            }
            // lret and iret, to code of 64 bits: that of 32 is not done.
            0xca | 0xcb | 0xcf => {
                let size = self.size();
                let more = if op == 0xca { self.number(2)? as u16 as i64 } else { 0 };
                let sp = self.b.get(RSP);
                let word = |b: &mut Build, n: i32| b.load(Mem::at(sp).plus(n << size), size, false, false);
                let to = word(self.b, 0);
                word(self.b, 1);
                if op == 0xcf {
                    let (f, sp) = (word(self.b, 2), word(self.b, 3));
                    word(self.b, 4);
                    self.b.set(RSP, sp);
                    self.set_flags_word(f);
                } else {
                    let sp = self.b.add_n(sp, (2 << size) + more);
                    self.b.set(RSP, sp);
                }
                self.b.finish(End::Jump(to));
                return Some(true);
            }
            // int 3 is a stop as the one of one byte; the others a program may not.
            0xcd => {
                let n = self.byte()?;
                return if n == 3 { self.leave(Why::Stop, self.next(), 0) } else { self.leave(Why::Other, self.pc, PROTECTED) };
            }
            // xlat
            0xd7 => {
                let (a, b) = (self.b.get(0), self.b.get(3));
                let a = self.b.ext(a, B1, false, false);
                let mut m = Mem { index: a, scale: 0, ..Mem::at(b) };
                if self.short {
                    let at = self.lea(&m);
                    m = Mem::at(self.b.ext(at, B4, false, false));
                }
                let m = self.seg(m);
                let v = self.b.load(m, B1, false, false);
                let rex = std::mem::replace(&mut self.rex, 0x40);
                self.set(B1, 0, v, true);
                self.rex = rex;
            }
            0xcc => return self.leave(Why::Stop, self.next(), 0),
            0xe3 => {
                let far = self.number(1)?;
                let a = self.b.get(1);
                let next = self.next();
                let size = if self.short { B4 } else { B8 };
                self.b.finish(End::IfBits { size, a, bits: mask(size), zero: true, yes: To::Out(next.wrapping_add(far as u64)), no: To::Out(next) });
                return Some(true);
            }
            0xe0..=0xe2 => {
                // loopne, loope, loop.
                let far = self.number(1)?;
                let c = self.b.get(1);
                let c = self.b.add_n(c, -1);
                self.b.set(1, c);
                let a = match op {
                    0xe0 => self.b.pick(5, c, ZERO),
                    0xe1 => self.b.pick(4, c, ZERO),
                    _ => c,
                };
                let next = self.next();
                self.b.finish(End::IfBits { size: B8, a, bits: u64::MAX, zero: false, yes: To::Out(next.wrapping_add(far as u64)), no: To::Out(next) });
                return Some(true);
            }
            0xe8 => {
                let far = self.number(4)?;
                return self.call(Val::C(self.next().wrapping_add(far as u64)));
            }
            0xe9 | 0xeb => {
                let far = self.number(if op == 0xe9 { 4 } else { 1 })?;
                self.b.finish(End::Go(To::Out(self.next().wrapping_add(far as u64))));
                return Some(true);
            }
            // Those of the system: a program may not.
            0xf4 | 0xfa | 0xfb | 0x6c..=0x6f | 0xe4..=0xe7 | 0xec..=0xef => return self.leave(Why::Other, self.pc, PROTECTED),
            0xf5 => self.b.put(Op::Carry { how: 2 }),
            0xf8 => self.b.put(Op::Carry { how: 0 }),
            0xf9 => self.b.put(Op::Carry { how: 1 }),
            0xf6 | 0xf7 => return self.unary(size),
            0xfc | 0xfd => self.b.set(WAY, Val::C(if op == 0xfc { 1 } else { u64::MAX })),
            0xfe | 0xff => {
                let (reg, rm) = self.modrm(0)?;
                match reg & 7 {
                    n @ 0..=1 => {
                        let op = if n == 0 { Bin::Inc } else { Bin::Dec };
                        match rm {
                            Rm::R(r) => {
                                let a = self.get(size, r);
                                let v = self.b.bin_f(op, size, a, ZERO, Fl::Part);
                                self.set(size, r, v, true);
                            }
                            Rm::M(m) => {
                                let m = self.seg(m);
                                self.b.put(Op::Change { op, m, a: ZERO, size, f: Fl::Part, lock: self.lock });
                            }
                        }
                    }
                    2 if op == 0xff => {
                        let to = self.read(B8, rm);
                        return self.call(to);
                    }
                    4 if op == 0xff => {
                        let to = self.read(B8, rm);
                        self.b.finish(End::Jump(to));
                        return Some(true);
                    }
                    6 if op == 0xff => {
                        let size = self.stack_size();
                        let v = self.read(size, rm);
                        self.push(v, size);
                    }
                    _ => return self.unknown(),
                }
            }
            _ => return self.unknown(),
        }
        Some(false)
    }

    /// `test not neg mul imul div idiv`.
    fn unary(&mut self, size: Size) -> Done {
        let n = if self.peek(0)? >> 3 & 7 < 2 { 1 << size.min(B4) } else { 0 };
        let (reg, rm) = self.modrm(n)?;
        match reg & 7 {
            0 | 1 => {
                let a = self.read(size, rm);
                let v = self.number(n)?;
                self.b.bin_f(Bin::And, size, a, Val::C(v as u64), Fl::Set);
            }
            2 => match rm {
                Rm::M(m) if self.lock => {
                    let m = self.seg(m);
                    self.b.put(Op::Change { op: Bin::Xor, m, a: Val::C(u64::MAX), size, f: Fl::Keep, lock: true });
                }
                _ => {
                    let a = self.read(size, rm);
                    let v = self.b.un(Un::Not, size, a);
                    self.write(size, rm, v, true);
                }
            },
            3 => {
                let a = self.read(size, rm);
                if let Rm::M(_) = rm {
                    let v = self.b.un(Un::Neg, size, a);
                    self.write(size, rm, v, true);
                }
                let v = self.b.bin_f(Bin::Sub, size, ZERO, a, Fl::Set);
                if let Rm::R(_) = rm {
                    self.write(size, rm, v, true);
                }
            }
            4 | 5 => {
                let b = self.read(size, rm);
                let a = self.b.get(0);
                let (lo, hi) = (self.b.tmp(), self.b.tmp());
                self.b.put(Op::Wide { sign: reg & 1 == 1, size, lo, hi, a, b, f: Fl::Set });
                // With bytes, all of it goes to AX.
                self.set(size.max(B2), 0, Val::T(lo), true);
                if size != B1 {
                    self.set(size, 2, Val::T(hi), true);
                }
            }
            _ => {
                let by = self.read(size, rm);
                let lo = self.b.get(0);
                let hi = if size == B1 { ZERO } else { self.b.get(2) };
                let (q, r) = (self.b.tmp(), self.b.tmp());
                self.b.put(Op::Div { sign: reg & 1 == 1, size, q, r, hi, lo, by });
                self.set(size.max(B2), 0, Val::T(q), true);
                if size != B1 {
                    self.set(size, 2, Val::T(r), true);
                }
            }
        }
        Some(false)
    }

    /// The place in [`SEGMENTS`] of ES, DS, FS and GS.
    fn place(r: u8) -> u64 {
        [0, 0, 0, 16, 32, 48][r as usize]
    }

    pub(crate) fn segment(&mut self, r: u8) -> Val {
        let all = self.b.get(SEGMENTS);
        let v = self.b.bin(Bin::Shr, B8, all, Val::C(Self::place(r)));
        self.b.ext(v, B2, false, false)
    }

    /// Puts it, if there is such a segment. The base of FS and GS becomes 0, as those that there are begin there.
    pub(crate) fn set_segment(&mut self, r: u8, v: Val) -> Done {
        if self.inside {
            return self.leave(Why::Other, self.pc, PROTECTED);
        }
        let v = self.b.ext(v, B2, false, false);
        let good = self.b.call(helpers::segment, [v, Val::C((r == 2) as u64), ZERO], false, false);
        if r != 2 {
            let all = self.b.get(SEGMENTS);
            let at = Self::place(r);
            let all = self.b.bin(Bin::And, B8, all, Val::C(!(0xffff << at)));
            let v = self.b.bin(Bin::Shl, B8, v, Val::C(at));
            let new = self.b.bin(Bin::Or, B8, all, v);
            let old = self.b.get(SEGMENTS);
            let new = self.if_so(good, new, old);
            self.b.set(SEGMENTS, new);
            if r >= 4 {
                let g = if r == 4 { FS } else { GS };
                let old = self.b.get(g);
                let new = self.if_so(good, ZERO, old);
                self.b.set(g, new);
            }
        }
        let next = self.next();
        self.b.finish(End::IfBits { size: B8, a: good, bits: 1, zero: false, yes: To::Out(next), no: To::Out(self.pc ^ INSIDE) });
        Some(true)
    }

    pub(crate) fn flags(&mut self) -> Val {
        let d = self.b.tmp();
        self.b.put(Op::GetFlags { d });
        Val::T(d)
    }

    pub(crate) fn flags_word(&mut self) -> Val {
        let f = self.flags();
        let low = self.b.bin(Bin::Shr, B4, f, Val::C(8));
        let low = self.b.bin(Bin::And, B4, low, Val::C(0xd5));
        let o = self.b.bin(Bin::And, B4, f, Val::C(1));
        let o = self.b.bin(Bin::Shl, B4, o, Val::C(11));
        let way = self.b.get(WAY);
        let way = self.b.bin(Bin::And, B4, way, Val::C(0x400));
        let v = self.b.bin(Bin::Or, B4, low, o);
        let v = self.b.bin(Bin::Or, B4, v, way);
        self.b.bin(Bin::Or, B4, v, Val::C(0x202))
    }

    fn set_flags_word(&mut self, v: Val) {
        let low = self.b.bin(Bin::And, B4, v, Val::C(0xd5));
        let low = self.b.bin(Bin::Shl, B4, low, Val::C(8));
        let o = self.b.bin(Bin::Shr, B4, v, Val::C(11));
        let o = self.b.bin(Bin::And, B4, o, Val::C(1));
        let a = self.b.bin(Bin::Or, B4, low, o);
        // The bit 10 is 1 for -1.
        let way = self.b.bin(Bin::Shl, B8, v, Val::C(53));
        let way = self.b.bin(Bin::Sar, B8, way, Val::C(63));
        let way = self.b.bin(Bin::Or, B8, way, Val::C(1));
        self.b.set(WAY, way);
        self.b.put(Op::SetFlags { a });
    }

    /// One element, and round again if it repeats: a fault in the middle leaves the registers in the element that failed, as in the processor.
    fn string(&mut self, op: u8, size: Size) -> Done {
        let next = self.next();
        if self.rep != 0 && !self.inside {
            let a = self.b.get(1);
            self.b.finish(End::IfBits { size: B8, a, bits: u64::MAX, zero: true, yes: To::Out(next), no: To::Out(self.pc ^ INSIDE) });
            return Some(true);
        }
        let way = self.b.get(WAY);
        let step = self.b.bin(Bin::Shl, B8, way, Val::C(size as u64));
        let (si, di) = (self.b.get(6), self.b.get(7));
        let from = self.seg(Mem::at(si));
        let to = Mem::at(di);
        let mut compares = None;
        let mut loaded = None;
        let op = op & 0xfe;
        match op {
            0xa4 => {
                let v = self.b.load(from, size, false, false);
                self.b.store(to, v, size);
            }
            0xa6 => {
                let a = self.b.load(from, size, false, false);
                compares = Some((a, self.b.load(to, size, false, false)));
            }
            0xaa => {
                let v = self.b.get(0);
                self.b.store(to, v, size);
            }
            0xac => loaded = Some(self.b.load(from, size, false, false)),
            _ => {
                let a = self.b.get(0);
                compares = Some((a, self.b.load(to, size, false, false)));
            }
        }
        if matches!(op, 0xa4 | 0xa6 | 0xac) {
            let v = self.b.add(si, step);
            self.b.set(6, v);
        }
        if op != 0xac {
            let v = self.b.add(di, step);
            self.b.set(7, v);
        }
        if let Some(v) = loaded {
            self.set(size, 0, v, true);
        }
        if self.rep != 0 {
            let c = self.b.get(1);
            let c = self.b.add_n(c, -1);
            self.b.set(1, c);
        }
        if let Some((a, b)) = compares {
            self.b.bin_f(Bin::Sub, size, a, b, Fl::Set);
        }
        if self.rep == 0 {
            return Some(false);
        }
        self.b.finish(match compares {
            Some(_) => End::If { cc: if self.rep == 0xf3 { 5 } else { 4 }, yes: To::Out(next), no: To::Out(self.pc) },
            None => End::Go(To::Out(self.pc)),
        });
        Some(true)
    }
}
