// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2
//! What is written for each operation of the language.
use super::asm::*;
use super::emit::{At, How, Lower, V};
use crate::ir::*;
use crate::state::*;

fn fits(size: Size, v: u64) -> Option<i32> {
    match size {
        B1 => Some(v as i8 as i32),
        B2 => Some(v as i16 as i32),
        B4 => Some(v as i32),
        _ => (v as i32 as i64 as u64 == v).then_some(v as i32),
    }
}

/// The number of x86 for its first eight operations.
fn number(op: Bin) -> Option<u8> {
    Some(match op {
        Bin::Add => 0,
        Bin::Or => 1,
        Bin::Adc => 2,
        Bin::Sbb => 3,
        Bin::And => 4,
        Bin::Sub => 5,
        Bin::Xor => 6,
        _ => return None,
    })
}

fn shift(op: Bin) -> Option<u8> {
    Some(match op {
        Bin::Rol => 0,
        Bin::Ror => 1,
        Bin::Rcl => 2,
        Bin::Rcr => 3,
        Bin::Shl => 4,
        Bin::Shr => 5,
        Bin::Sar => 7,
        _ => return None,
    })
}

const CMP: u8 = 7;

fn kind(size: Size) -> u8 {
    if size == B2 { 0x66 } else { 0 }
}

/// Those that only look at their second operand, and write all of the first.
fn alone(op: Vop) -> bool {
    match (op.1, op.2) {
        (1, 0x51 | 0x5a | 0x5b) => op.0 == 0 || op.0 == 0x66 || (op.0 == 0xf3 && op.2 == 0x5b),
        (1, 0x70 | 0xe6) => true,
        (1, 0x12 | 0x16 | 0x7e) => op.0 == 0xf3 || (op.0 == 0xf2 && op.2 == 0x12),
        (2, 0x1c..=0x1e | 0x20..=0x25 | 0x30..=0x35 | 0x41) | (3, 0x08 | 0x09) => true,
        _ => false,
    }
}

impl Lower {
    pub(super) fn op(&mut self, op: &Op) {
        match *op {
            Op::Nothing => {}
            Op::At { pc } => self.begin(pc),
            Op::Get { d, g } => self.get(d, g),
            Op::Set { g, a } => self.set(g, a),
            Op::Bin { op, size, d, a, b, f } => self.bin(op, size, d, a, b, f),
            Op::Un { op, size, d, a } => self.un(op, size, d, a),
            Op::Ext { d, a, from, sign, half } => {
                let rm = self.rm(a);
                let d = self.new_over(d);
                self.widen(d, rm, from, sign, half);
            }
            Op::Put { d, a, b, size, high } => self.put_part(d, a, b, size, high),
            Op::High { d, a } => {
                let r = self.legacy(a);
                let d = self.new_over(d);
                // movzx d, ah/ch/dh: without a prefix, 4 to 6 are those.
                if d < 8 {
                    self.a.ins(enc(0, 1, 0xb6), d, Rm::R(r + 4));
                } else {
                    let t = self.fresh(false);
                    self.a.ins(enc(0, 1, 0xb6), t, Rm::R(r + 4));
                    self.a.mov32(d, t);
                }
            }
            Op::Wide { sign, size, lo, hi, a, b, f } => self.wide(sign, size, lo, hi, a, b, f),
            Op::Div { sign, size, q, r, hi, lo, by } => {
                self.into(RAX, lo);
                self.into(RDX, hi);
                let rm = self.rm(by);
                self.a.unary(6 + sign as u8, size, rm);
                self.is_in(q, RAX);
                self.is_in(r, RDX);
                self.gave();
            }
            Op::Quot { sign, size, q, a, by } => self.quot(sign, size, q, a, by),
            Op::Pair { left, size, d, hi, lo, n, f } => self.pair(left, size, d, hi, lo, n, f),
            Op::Bit { how, size, d, a, n } => {
                self.in_node();
                let number = n.known();
                let nr = if number.is_none() { self.reg(n) } else { 0 };
                let r = if how == 0 { self.reg(a) } else { self.start(d, a) };
                let e = enc(kind(size), 1, 0).w(size == B8);
                if let Some(n) = number {
                    self.a.ins(Enc { op: 0xba, ..e }, 4 + how, Rm::R(r));
                    self.a.byte(n as u8 & ((8u8 << size) - 1));
                } else {
                    self.a.ins(Enc { op: 0xa3 | how << 3, ..e }, nr, Rm::R(r));
                }
                self.gave();
            }
            Op::Cond { d, cc } => {
                self.in_node();
                let d = self.give(d);
                self.a.setcc(cc, Rm::R(d));
                self.a.ins(enc(0, 1, 0xb6).b(true), d, Rm::R(d));
            }
            Op::Pick { d, cc, a, b } => {
                self.in_node();
                self.pick(d, cc, a, b);
            }
            Op::PickIf { d, t, a, b } => {
                let t = self.reg(t);
                let rm = self.rm(a);
                self.clobber();
                let d = self.start(d, b);
                self.a.test(B8, t, t);
                self.a.ins(enc(0, 1, 0x40 | cc::NE).w(true), d, rm);
            }
            Op::Again { cc, add, size, a, b, other } => self.again(cc, add, size, a, b, other),
            Op::GetFlags { d } => {
                self.in_slot();
                let d = self.give(d);
                self.a.ins(enc(0, 0, 0x8b), d, Rm::M(Addr::at(RSP, FLAGS)));
            }
            Op::SetFlags { a } => {
                self.into(RAX, a);
                self.a.ax_to_flags();
                self.gave();
            }
            Op::Carry { how } => {
                self.in_node();
                self.a.byte([0xf8, 0xf9, 0xf5][how as usize]);
                self.gave();
            }
            Op::FloatCmp { size, a, b, loud } => self.float_cmp(size, a, b, loud),
            Op::Space { n } => self.in_space(n),
            Op::More { d, n } => {
                let d = self.give(d);
                self.a.load(d, Addr::at(RSP, MORE + (n as i32 & (MORES as i32 - 1)) * 8));
            }
            Op::SetMore { n, a } => {
                let r = self.reg(a);
                self.a.store(Addr::at(RSP, MORE + (n as i32 & (MORES as i32 - 1)) * 8), r);
            }
            Op::Load { d, m, size, sign, half } => {
                let at = self.reach(&m, size, How::Read);
                let d = self.new_over(d);
                self.widen(d, Rm::M(at), size, sign, half);
            }
            Op::Store { m, a, size } if self.machine => {
                let r = self.reg(a);
                let at = Rm::M(self.reach(&m, size, How::Write(r)));
                self.a.ins(enc(kind(size), 0, 0x88 | (size != 0) as u8).w(size == B8).b(size == 0), r, at);
                self.wrote();
            }
            Op::Store { m, a, size } => {
                let at = Rm::M(self.addr(&m));
                match a.known().map(|c| fits(size, c)) {
                    Some(Some(c)) => {
                        self.a.ins(enc(kind(size), 0, 0xc6 | (size != 0) as u8).w(size == B8), 0, at);
                        self.imm(size, c);
                    }
                    _ => {
                        let r = self.reg(a);
                        self.a.ins(enc(kind(size), 0, 0x88 | (size != 0) as u8).w(size == B8).b(size == 0), r, at);
                    }
                }
            }
            Op::Change { op, m, a, size, f, lock } => self.change(op, &m, a, size, f, lock),
            Op::Fetch { op, d, m, a, size, f } => self.fetch(op, d, &m, a, size, f),
            Op::Swap { d, m, old, new, size, f } => {
                self.into(RAX, old);
                let at = self.reach(&m, size, How::Both);
                let r = self.reg(new);
                if f == Fl::Keep {
                    self.clobber();
                }
                self.a.byte(0xf0);
                self.a.ins(enc(kind(size), 1, 0xb0 | (size != 0) as u8).w(size == B8).b(size == 0), r, Rm::M(at));
                self.is_in(d, RAX);
                if f != Fl::Keep {
                    self.gave();
                }
            }
            Op::Swap2 { lo, hi, m, old, new } => {
                self.clobber();
                let at = self.reach(&m, B16, How::Both);
                let r = self.fresh(false);
                self.a.lea(true, r, at);
                // Only this is needed from here on: the others may go.
                self.lock = 1 << r;
                if r != RBP {
                    self.take(RBP);
                    self.a.mov(RBP, r);
                }
                self.lock = 1 << RBP;
                let at = Addr::at(RBP, 0);
                // If it cannot be, it has to be known before RBX, that is of the guest, is changed.
                let probe = self.fresh(true);
                self.a.movaps_load(probe, at);
                self.a.byte(0xf0);
                self.a.alu_imm(0, B4, Rm::M(at), 0);
                self.into(RAX, old[0]);
                self.into(RDX, old[1]);
                self.into(RCX, new[1]);
                self.a.store(Addr::at(RSP, KEEP_BX), RBX);
                self.copy(RBX, new[0]);
                self.a.byte(0xf0);
                self.a.ins(enc(0, 1, 0xc7).w(true), 1, Rm::M(at));
                self.a.load(RBX, Addr::at(RSP, KEEP_BX));
                self.is_in(lo, RAX);
                self.is_in(hi, RDX);
            }
            Op::Fence => self.a.buf.extend_from_slice(&[0x0f, 0xae, 0xf0]),
            Op::LoadV { d, m, size } => {
                let at = Rm::M(self.reach(&m, size, How::Read));
                let d = self.new_v(d);
                let e = match size {
                    B1 | B2 => {
                        // By way of a whole register, for there is no other that leaves zeros.
                        let Rm::M(at) = at else { unreachable!() };
                        let r = self.fresh(false);
                        self.a.ins(enc(0, 1, 0xb6 | size), r, Rm::M(at));
                        self.a.ins(enc(0x66, 1, 0x6e), d, Rm::R(r));
                        return;
                    }
                    B4 => enc(0xf3, 1, 0x10),
                    B8 => enc(0xf3, 1, 0x7e),
                    _ => enc(0, 1, 0x10),
                };
                self.a.ins(e, d, at);
            }
            Op::LoadA { d, m } => {
                let at = self.reach(&m, B16, How::Read);
                let d = self.new_v(d);
                self.a.movaps_load(d, at);
            }
            Op::StoreV { m, a, size } => {
                let r = self.reg_v(a);
                let at = Rm::M(self.reach(&m, size, How::WriteV(r)));
                match size {
                    B1 => {
                        self.a.ins(enc(0x66, 3, 0x14), r, at);
                        self.a.byte(0);
                    }
                    B2 => {
                        self.a.ins(enc(0x66, 3, 0x15), r, at);
                        self.a.byte(0);
                    }
                    B4 => self.a.ins(enc(0xf3, 1, 0x11), r, at),
                    B8 => self.a.ins(enc(0x66, 1, 0xd6), r, at),
                    _ => self.a.ins(enc(0, 1, 0x11), r, at),
                }
                self.wrote();
            }
            Op::StoreA { m, a } => {
                let r = self.reg_v(a);
                let at = self.reach(&m, B16, How::WriteV(r));
                self.a.movaps_store(at, r);
                self.wrote();
            }
            Op::Vec { op, d, a, b } => {
                let rm = self.rm_v(b);
                let d = if a == b && alone(op) { self.new_v(d) } else { self.start_v(d, a) };
                self.a.ins(enc(op.0, op.1, op.2), d, rm);
            }
            Op::VecN { op, d, a, b, n } => {
                let rm = self.rm_v(b);
                let d = if a == b && alone(op) { self.new_v(d) } else { self.start_v(d, a) };
                self.a.ins(enc(op.0, op.1, op.2), d, rm);
                self.a.byte(n);
            }
            Op::VecS { op, r, d, a, n } => {
                let d = self.start_v(d, a);
                self.a.ins(enc(0x66, 1, op), r, Rm::R(d));
                self.a.byte(n);
            }
            Op::Fused { d, a, b, c, less_product, less_sum, wide, all, odd } => {
                let x = self.reg_v(a);
                let rm = self.rm_v(b);
                let d = self.start_v(d, c);
                // The form that adds to where it writes.
                self.a.vex(1, 2, 0xb8 | (less_product as u8) << 2 | (less_sum as u8) << 1 | !all as u8, wide, d, x, rm);
                if odd {
                    let kind = if wide { 0x66 } else { 0 };
                    let good = if all {
                        // The operands are not looked at any more: whoever needs them after this finds them somewhere else.
                        self.only(d + V);
                        let t = self.fresh(true);
                        self.a.ins(enc(0, 1, 0x28), t, Rm::R(d));
                        self.a.ins(enc(kind, 1, 0xc2), t, Rm::R(d));
                        self.a.byte(3);
                        self.clobber();
                        self.a.ins(enc(0x66, 2, 0x17), t, Rm::R(t));
                        self.a.short(0x74)
                    } else {
                        self.clobber();
                        self.a.ins(enc(kind, 1, 0x2e), d, Rm::R(d));
                        self.a.short(0x7b)
                    };
                    self.by_hand(good);
                }
            }
            Op::Must { cc } => {
                self.in_node();
                let good = self.a.short(0x70 | cc);
                self.by_hand(good);
            }
            Op::MustBe { a } => {
                self.into(RCX, a);
                let bad = self.a.short(0xe3);
                let good = self.a.short(0xeb);
                self.a.short_end(bad);
                self.by_hand(good);
            }
            Op::VecF { op, a, b } => {
                let rm = self.rm_v(b);
                let r = self.reg_v(a);
                self.a.ins(enc(op.0, op.1, op.2), r, rm);
                self.gave();
            }
            Op::ToVec { d, a, wide } => {
                let rm = self.rm(a);
                let d = self.new_v(d);
                self.a.ins(enc(0x66, 1, 0x6e).w(wide), d, rm);
            }
            Op::FromVec { d, a, wide } => {
                let r = self.reg_v(a);
                let d = self.give(d);
                self.a.ins(enc(0x66, 1, 0x7e).w(wide), r, Rm::R(d));
            }
            Op::VecOut { op, d, a, wide, n } => {
                let r = self.reg_v(a);
                let d = self.give(d);
                // In those of the third map the vector goes in the other place.
                if op.1 == 3 { self.a.ins(enc(op.0, op.1, op.2).w(wide), r, Rm::R(d)) } else { self.a.ins(enc(op.0, op.1, op.2).w(wide), d, Rm::R(r)) }
                if let Some(n) = n {
                    self.a.byte(n);
                }
            }
            Op::VecIn { op, d, a, b, wide, n } => {
                let rm = Rm::R(self.reg(b));
                let d = self.start_v(d, a);
                self.a.ins(enc(op.0, op.1, op.2).w(wide), d, rm);
                if let Some(n) = n {
                    self.a.byte(n);
                }
            }
            // How much it reads is not said: whoever has the instruction does it.
            Op::Raw { m: Some(_), .. } if self.machine => {
                self.a.byte(0x0f);
                self.a.byte(0x0b);
            }
            Op::Raw { op, len, wide, reg, m, rm, flags } => {
                if flags == Fl::Part {
                    self.in_node();
                }
                let rm = match m {
                    Some(m) => Rm::M(self.addr(&m)),
                    None => Rm::R(rm),
                };
                if len == 0 { self.a.buf.extend(op.into_iter().skip_while(|b| *b == 0)) } else { self.a.ins(enc(op[0], op[1], op[2]).w(wide), reg, rm) }
                if flags != Fl::Keep {
                    self.gave();
                }
            }
            Op::Clock { d } => {
                self.clobber();
                self.take(RAX);
                self.take(RDX);
                self.a.buf.extend_from_slice(&[0x0f, 0x31]);
                self.a.shift_imm(4, B8, Rm::R(RDX), 32);
                self.a.alu(1, B8, RAX, Rm::R(RDX));
                self.is_in(d, RAX);
            }
            Op::GetRound { d } => {
                let d = self.give(d);
                self.a.ins(enc(0, 1, 0xae), 3, Rm::M(Addr::at(RSP, ROUND)));
                self.a.ins(enc(0, 0, 0x8b), d, Rm::M(Addr::at(RSP, ROUND)));
            }
            Op::SetRound { a } => {
                let r = self.reg(a);
                self.a.ins(enc(0, 0, 0x89), r, Rm::M(Addr::at(RSP, ROUND)));
                self.a.ins(enc(0, 1, 0xae), 2, Rm::M(Addr::at(RSP, ROUND)));
            }
            Op::Call { f, d, a, flags, leaves } => {
                for (i, v) in a.into_iter().enumerate() {
                    let at = Addr::at(RSP, ARGS + i as i32 * 8);
                    match v {
                        Val::C(c) if c as i32 as i64 as u64 == c => self.a.store_imm(at, c as i32),
                        _ => {
                            let r = self.reg(v);
                            self.a.store(at, r);
                        }
                    }
                }
                if self.map.homes.flags || flags || self.careful() {
                    self.in_slot();
                }
                self.empty();
                if leaves {
                    self.a.mov_imm(RAX, self.pc);
                    self.a.store(Addr::at(RSP, PC), RAX);
                }
                self.a.mov_imm(RAX, f as usize as u64);
                // call [word]
                self.a.buf.extend_from_slice(&[0xff, 0x15]);
                let at = self.a.here();
                self.a.words.push((at, super::Fixed::Helper as u32));
                self.a.imm32(0);
                self.f = At::Slot;
                if let Some(d) = d {
                    self.take(RAX);
                    self.is_in(d, RAX);
                }
            }
        }
    }

    fn imm(&mut self, size: Size, v: i32) {
        match size {
            B1 => self.a.byte(v as u8),
            B2 => self.a.buf.extend_from_slice(&(v as u16).to_le_bytes()),
            _ => self.a.imm32(v as u32),
        }
    }

    fn widen(&mut self, d: Reg, rm: Rm, from: Size, sign: bool, half: bool) {
        let e = match (from, sign) {
            (B1 | B2, false) => enc(0, 1, 0xb6 | from).b(from == B1),
            (B1 | B2, true) => enc(0, 1, 0xbe | from).b(from == B1).w(!half),
            (B4, true) if !half => enc(0, 0, 0x63).w(true),
            (B4, _) => enc(0, 0, 0x8b),
            _ => enc(0, 0, 0x8b).w(true),
        };
        self.a.ins(e, d, rm);
    }

    /// In RAX, RCX or RDX: those whose second byte has a name.
    fn legacy(&mut self, a: Val) -> Reg {
        if let Rm::R(r) = self.rm(a)
            && matches!(r, RAX | RCX | RDX)
        {
            return r;
        }
        self.lock = 0;
        let r = [RAX, RCX, RDX].into_iter().find(|r| self.who[*r as usize] == u32::MAX).unwrap_or(RAX);
        self.take(r);
        self.copy(r, a);
        r
    }

    fn put_part(&mut self, d: Tmp, a: Val, b: Val, size: Size, high: bool) {
        if high {
            self.take(RAX);
            self.take(RCX);
            self.copy(RAX, a);
            self.copy(RCX, b);
            // mov ah, cl
            self.a.buf.extend_from_slice(&[0x88, 0xcc]);
            self.is_in(d, RAX);
            return;
        }
        if let Some(c) = b.known() {
            let d = self.start(d, a);
            self.a.ins(enc(kind(size), 0, 0xc6 | (size != 0) as u8).b(size == 0), 0, Rm::R(d));
            self.imm(size, c as i32);
            return;
        }
        let rm = self.rm(b);
        let d = self.start(d, a);
        self.a.ins(enc(kind(size), 0, 0x8a | (size != 0) as u8).b(size == 0), d, rm);
    }

    fn pick(&mut self, d: Tmp, cc: u8, a: Val, b: Val) {
        let rm = self.rm(a);
        let d = self.start(d, b);
        self.a.ins(enc(0, 1, 0x40 | cc).w(true), d, rm);
    }

    // ---------------------------------------------------------------- whole numbers

    fn bin(&mut self, op: Bin, size: Size, d: Tmp, a: Val, b: Val, f: Fl) {
        let keep = f == Fl::Keep;
        if matches!(op, Bin::Adc | Bin::Sbb | Bin::Rcl | Bin::Rcr) || f == Fl::Part {
            self.in_node();
        }
        let unused = self.t[d as usize].last <= self.i;
        if let Some(n) = number(op) {
            if keep {
                if matches!(op, Bin::Add | Bin::Sub) && self.by_lea(op, size, d, a, b) {
                    return;
                }
                self.clobber();
            }
            // cmp and test, that leave no result.
            if unused && op == Bin::Sub {
                self.compare(CMP, size, a, b);
            } else if unused && op == Bin::And {
                match b.known().and_then(|c| fits(size, c)) {
                    Some(c) => {
                        let rm = self.rm(a);
                        self.a.test_imm(size, rm, c);
                    }
                    None => {
                        let (a, b) = (self.reg(a), self.reg(b));
                        self.a.test(size, a, b);
                    }
                }
            } else if let Some(c) = b.known().and_then(|c| fits(size, c)) {
                let d = self.start(d, a);
                self.a.alu_imm(n, size, Rm::R(d), c);
            } else if a == b && op == Bin::Xor {
                let d = self.new_over(d);
                self.a.alu(6, B4, d, Rm::R(d));
            } else {
                let rm = self.rm(b);
                let d = self.start(d, a);
                self.a.alu(n, size, d, rm);
            }
        } else if let Some(n) = shift(op) {
            let count = if size == B8 { 63 } else { 31 };
            if let Some(c) = b.known() {
                let c = c as u8 & count;
                if c == 0 {
                    // Nothing changes, flags neither, but what is above in one of 32 bits.
                    let rm = self.rm(a);
                    let d = self.new_over(d);
                    self.widen(d, rm, size.max(B4), false, false);
                    return;
                }
                if keep && self.careful() && size >= B4 {
                    if op == Bin::Shl && c <= 3 {
                        let r = self.reg(a);
                        let d = self.new_over(d);
                        self.a.lea(size == B8, d, Addr { base: None, index: Some(r), scale: c, disp: 0 });
                        return;
                    }
                    if self.bmi && matches!(op, Bin::Ror | Bin::Rol) {
                        let rm = self.rm(a);
                        let d = self.new_over(d);
                        self.a.vex(3, 3, 0xf0, size == B8, d, 0, rm);
                        self.a.byte(if op == Bin::Ror { c } else { (8u8 << size) - c });
                        return;
                    }
                    if self.bmi && matches!(op, Bin::Shl | Bin::Shr | Bin::Sar) {
                        return self.shift_x(op, size, d, a, b);
                    }
                }
                if keep {
                    self.clobber();
                }
                let d = self.start(d, a);
                self.a.shift_imm(n, size, Rm::R(d), c);
            } else {
                if keep && self.bmi && size >= B4 && matches!(op, Bin::Shl | Bin::Shr | Bin::Sar) {
                    return self.shift_x(op, size, d, a, b);
                }
                if keep {
                    self.clobber();
                }
                self.into(RCX, b);
                let d = self.start(d, a);
                self.a.shift_cl(n, size, Rm::R(d));
            }
        } else if op == Bin::Mul {
            if keep {
                self.clobber();
            }
            // Of 8 bits it is asked for with `Wide`.
            let size = size.max(B2);
            if let Some(c) = b.known().and_then(|c| fits(size, c)) {
                let rm = self.rm(a);
                let d = self.new_over(d);
                self.a.ins(enc(kind(size), 0, 0x69).w(size == B8), d, rm);
                self.imm(size, c);
            } else {
                let rm = self.rm(b);
                let d = self.start(d, a);
                self.a.ins(enc(kind(size), 1, 0xaf).w(size == B8), d, rm);
            }
        } else {
            if keep {
                self.clobber();
            }
            let d = self.start(d, a);
            self.a.ins(enc(kind(size), 0, 0xfe | (size != 0) as u8).w(size == B8).b(size == 0), (op == Bin::Dec) as u8, Rm::R(d));
        }
        if !keep {
            self.gave();
        }
    }

    pub(super) fn compare(&mut self, n: u8, size: Size, a: Val, b: Val) {
        if let Some(c) = b.known().and_then(|c| fits(size, c)) {
            let rm = self.rm(a);
            self.a.alu_imm(n, size, rm, c);
        } else if let (Rm::M(at), true) = (self.rm(a), b.known().is_none()) {
            let r = self.reg(b);
            self.a.alu_to(n, size, Rm::M(at), r);
        } else {
            let r = self.reg(a);
            let rm = self.rm(b);
            self.a.alu(n, size, r, rm);
        }
    }

    fn shift_x(&mut self, op: Bin, size: Size, d: Tmp, a: Val, b: Val) {
        let kind = match op {
            Bin::Shl => 1,
            Bin::Sar => 2,
            _ => 3,
        };
        let n = self.reg(b);
        let rm = self.rm(a);
        let d = self.new_over(d);
        self.a.vex(kind, 2, 0xf7, size == B8, d, n, rm);
    }

    /// A sum or a subtraction that does not touch the flags, if it is worth it.
    fn by_lea(&mut self, op: Bin, size: Size, d: Tmp, a: Val, b: Val) -> bool {
        // Of 8 and 16 bits what is above is not looked at.
        let wide = size == B8;
        if let Some(c) = b.known() {
            let c = if op == Bin::Sub { c.wrapping_neg() } else { c };
            let Some(c) = fits(size, c) else {
                if op == Bin::Sub {
                    return false;
                }
                let (r, n) = (self.reg(a), self.reg(b));
                let d = self.new_over(d);
                self.a.lea(wide, d, Addr { base: Some(r), index: Some(n), scale: 0, disp: 0 });
                return true;
            };
            let r = self.reg(a);
            let d = self.new_over(d);
            if d == r && !self.careful() {
                self.clobber();
                self.a.alu_imm(0, size.max(B4), Rm::R(d), c);
            } else {
                self.a.lea(wide, d, Addr::at(r, c));
            }
            return true;
        }
        if op == Bin::Sub {
            if !self.careful() {
                return false;
            }
            // ~(~a + b)
            let r = self.reg(b);
            let d = self.start(d, a);
            if d == r {
                self.a.mov_imm(d, 0);
                return true;
            }
            self.a.unary(2, B8, Rm::R(d));
            self.a.lea(wide, d, Addr { base: Some(d), index: Some(r), scale: 0, disp: 0 });
            self.a.unary(2, size.max(B4), Rm::R(d));
            return true;
        }
        let (x, y) = (self.reg(a), self.reg(b));
        let d = self.new_over(d);
        if d == x && !self.careful() {
            self.clobber();
            self.a.alu(0, size.max(B4), d, Rm::R(y));
        } else if d == y && !self.careful() {
            self.clobber();
            self.a.alu(0, size.max(B4), d, Rm::R(x));
        } else {
            self.a.lea(wide, d, Addr { base: Some(x), index: Some(y), scale: 0, disp: 0 });
        }
        true
    }

    fn un(&mut self, op: Un, size: Size, d: Tmp, a: Val) {
        let s = size.max(B4);
        match op {
            Un::Not => {
                let d = self.start(d, a);
                self.a.unary(2, s, Rm::R(d));
            }
            Un::Neg => {
                if self.careful() {
                    // -a = ~a + 1
                    let d = self.start(d, a);
                    self.a.unary(2, B8, Rm::R(d));
                    self.a.lea(s == B8, d, Addr::at(d, 1));
                } else {
                    self.clobber();
                    let d = self.start(d, a);
                    self.a.unary(3, s, Rm::R(d));
                }
            }
            Un::Bswap => {
                let d = self.start(d, a);
                let rex = 0x40 | ((s == B8) as u8) << 3 | d >> 3;
                if rex != 0x40 {
                    self.a.byte(rex);
                }
                self.a.byte(0x0f);
                self.a.byte(0xc8 | d & 7);
                debug_assert!(size >= B4);
            }
            Un::Popcnt => {
                self.clobber();
                let rm = self.rm(a);
                let d = self.new_over(d);
                self.a.ins(enc(0xf3, 1, 0xb8).w(s == B8), d, rm);
            }
            Un::Clz | Un::Ctz => {
                self.clobber();
                let bits = 8u32 << s;
                if self.bmi {
                    let rm = self.rm(a);
                    let d = self.new_over(d);
                    self.a.ins(enc(0xf3, 1, if op == Un::Clz { 0xbd } else { 0xbc }).w(s == B8), d, rm);
                } else {
                    // Of 0 the old ones say nothing: then the number is chosen so that it comes out right.
                    let rm = self.rm(a);
                    let t = self.fresh(false);
                    let d = self.give(d);
                    self.a.mov_imm(t, if op == Un::Clz { 2 * bits as u64 - 1 } else { bits as u64 });
                    self.a.ins(enc(0, 1, if op == Un::Clz { 0xbd } else { 0xbc }).w(s == B8), d, rm);
                    self.a.ins(enc(0, 1, 0x40 | cc::E).w(true), d, Rm::R(t));
                    if op == Un::Clz {
                        self.a.alu_imm(6, B4, Rm::R(d), bits as i32 - 1);
                    }
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn wide(&mut self, sign: bool, size: Size, lo: Tmp, hi: Tmp, a: Val, b: Val, f: Fl) {
        if f == Fl::Keep {
            if !sign && self.bmi && size >= B4 {
                self.into(RDX, a);
                let rm = self.rm(b);
                let hi = self.give(hi);
                let lo = self.give(lo);
                self.a.vex(3, 2, 0xf6, size == B8, hi, lo, rm);
                return;
            }
            self.clobber();
        }
        self.into(RAX, a);
        self.take(RDX);
        let rm = self.rm(b);
        self.a.unary(4 + sign as u8, size, rm);
        if size == B1 {
            // All of it is in AX.
            self.a.mov(RDX, RAX);
        }
        self.is_in(lo, RAX);
        self.is_in(hi, RDX);
        if f != Fl::Keep {
            self.gave();
        }
    }

    fn quot(&mut self, sign: bool, size: Size, q: Tmp, a: Val, by: Val) {
        self.clobber();
        self.into(RAX, a);
        self.take(RDX);
        let by = self.reg(by);
        // By 0, 0; by -1, the opposite, that does not fail with the least one.
        self.a.test(size, by, by);
        let not_zero = self.a.short(0x75);
        self.a.mov_imm(RAX, 0);
        let end = self.a.short(0xeb);
        self.a.short_end(not_zero);
        let mut end2 = None;
        if sign {
            self.a.alu_imm(CMP, size, Rm::R(by), -1);
            let other = self.a.short(0x75);
            self.a.unary(3, size, Rm::R(RAX));
            end2 = Some(self.a.short(0xeb));
            self.a.short_end(other);
            // cdq, cqo
            if size == B8 {
                self.a.byte(0x48);
            }
            self.a.byte(0x99);
        } else {
            self.a.mov_imm(RDX, 0);
        }
        self.a.unary(6 + sign as u8, size, Rm::R(by));
        if let Some(e) = end2 {
            self.a.short_end(e);
        }
        self.a.short_end(end);
        self.is_in(q, RAX);
    }

    #[allow(clippy::too_many_arguments)]
    fn pair(&mut self, left: bool, size: Size, d: Tmp, hi: Val, lo: Val, n: Val, f: Fl) {
        match f {
            Fl::Part => self.in_node(),
            Fl::Keep => self.clobber(),
            Fl::Set => {}
        }
        let e = enc(kind(size), 1, if left { 0xa4 } else { 0xac }).w(size == B8);
        // The one that changes, and the one that gives its bits.
        let (a, b) = if left { (hi, lo) } else { (lo, hi) };
        if let Some(c) = n.known() {
            let b = self.reg(b);
            let d = self.start(d, a);
            self.a.ins(e, b, Rm::R(d));
            self.a.byte(c as u8);
        } else {
            self.into(RCX, n);
            let b = self.reg(b);
            let d = self.start(d, a);
            self.a.ins(Enc { op: e.op + 1, ..e }, b, Rm::R(d));
        }
        if f != Fl::Keep {
            self.gave();
        }
    }

    fn again(&mut self, cc: u8, add: bool, size: Size, a: Val, b: Val, other: u16) {
        self.take(RAX);
        self.in_node();
        let x = self.reg(a);
        let y = match b.known().and_then(|c| fits(size, c)) {
            Some(c) => Err(c),
            None => Ok(self.reg(b)),
        };
        let so = self.a.short(0x70 | cc);
        self.a.mov_imm(RAX, other as u64);
        self.a.ax_to_flags();
        let end = self.a.short(0xeb);
        self.a.short_end(so);
        if add {
            self.a.mov(RAX, x);
            match y {
                Ok(y) => self.a.alu(0, size, RAX, Rm::R(y)),
                Err(c) => self.a.alu_imm(0, size, Rm::R(RAX), c),
            }
            self.a.byte(0xf5);
        } else {
            match y {
                Ok(y) => self.a.alu(CMP, size, x, Rm::R(y)),
                Err(c) => self.a.alu_imm(CMP, size, Rm::R(x), c),
            }
        }
        self.a.short_end(end);
        self.gave();
    }

    /// Whether some of these bits of it are 1, or if all of them are 0: the condition that says so.
    pub(super) fn bits(&mut self, size: Size, rm: Rm, bits: u64, zero: bool) -> u8 {
        let whole = mask(size);
        if bits & whole == whole {
            match rm {
                Rm::R(r) => self.a.test(size, r, r),
                m => self.a.alu_imm(CMP, size, m, 0),
            }
        } else if bits >> 31 == 0 {
            self.a.test_imm(if bits < 0x80 { B1 } else { B4 }, rm, bits as i32);
        } else {
            debug_assert!(bits.is_power_of_two());
            self.a.ins(enc(0, 1, 0xba).w(true), 4, rm);
            self.a.byte(bits.trailing_zeros() as u8);
            return if zero { cc::AE } else { cc::B };
        }
        if zero { cc::E } else { cc::NE }
    }

    /// Less: S and C (nothing is greater or equal without borrowing); equal: Z; greater: none; without order: O.
    fn float_cmp(&mut self, size: Size, a: Val, b: Val, loud: bool) {
        let rm = self.rm_v(b);
        let r = self.reg_v(a);
        self.take(RAX);
        self.take(RCX);
        self.a.ins(enc(if size == B8 { 0x66 } else { 0 }, 1, 0x2e + loud as u8), r, rm);
        let none = self.a.short(0x70 | cc::P);
        // 0, 1 or 2 against 1.
        self.a.setcc(cc::A, Rm::R(RAX));
        self.a.setcc(cc::AE, Rm::R(RCX));
        self.a.alu(0, B1, RAX, Rm::R(RCX));
        self.a.alu_imm(CMP, B1, Rm::R(RAX), 1);
        let end = self.a.short(0xeb);
        self.a.short_end(none);
        self.a.alu_imm(CMP, B4, Rm::M(Addr::at(RSP, LEAST)), 1);
        self.a.short_end(end);
        self.gave();
    }

    // ---------------------------------------------------------------- memory that is read and written at once

    fn change(&mut self, op: Bin, m: &Mem, a: Val, size: Size, f: Fl, lock: bool) {
        if matches!(op, Bin::Adc | Bin::Sbb | Bin::Rcl | Bin::Rcr) || f == Fl::Part {
            self.in_node();
        }
        if f == Fl::Keep {
            self.clobber();
        }
        let by_cl = shift(op).is_some() && a.known().is_none();
        if by_cl {
            self.into(RCX, a);
        }
        let at = self.reach(m, size, How::Both);
        if self.machine && (matches!(op, Bin::Adc | Bin::Sbb | Bin::Rcl | Bin::Rcr) || f == Fl::Part) {
            self.in_node();
        }
        let rm = Rm::M(at);
        if let Some(n) = number(op) {
            if let Some(c) = a.known().and_then(|c| fits(size, c)) {
                if lock {
                    self.a.byte(0xf0);
                }
                self.a.alu_imm(n, size, rm, c);
            } else {
                let r = self.reg(a);
                if lock {
                    self.a.byte(0xf0);
                }
                self.a.alu_to(n, size, rm, r);
            }
        } else if let Some(n) = shift(op) {
            match a.known() {
                Some(c) => self.a.shift_imm(n, size, rm, c as u8),
                None => self.a.shift_cl(n, size, rm),
            }
        } else {
            if lock {
                self.a.byte(0xf0);
            }
            debug_assert!(matches!(op, Bin::Inc | Bin::Dec));
            self.a.ins(enc(kind(size), 0, 0xfe | (size != 0) as u8).w(size == B8).b(size == 0), (op == Bin::Dec) as u8, rm);
        }
        if f != Fl::Keep {
            self.gave();
        }
    }

    fn fetch(&mut self, op: Locked, d: Tmp, m: &Mem, a: Val, size: Size, f: Fl) {
        let sized = |op: u8, map: u8| enc(kind(size), map, op | (size != 0) as u8).w(size == B8).b(size == 0);
        match op {
            Locked::Xchg | Locked::Add => {
                if op == Locked::Add && f == Fl::Keep {
                    self.clobber();
                }
                let at = self.reach(m, size, How::Both);
                // In a register that is not of the guest: if this fails, nothing has to have changed.
                let r = self.fresh(false);
                self.copy(r, a);
                if op == Locked::Add {
                    self.a.byte(0xf0);
                    self.a.ins(sized(0xc0, 1), r, Rm::M(at));
                    if f != Fl::Keep {
                        self.gave();
                    }
                } else {
                    self.a.ins(sized(0x86, 0), r, Rm::M(at));
                }
                self.is_in(d, r);
            }
            _ => {
                self.clobber();
                self.take(RAX);
                let v = self.rm(a);
                let mut at = self.reach(m, size, How::Both);
                if at.index.is_some() {
                    // One of the two that is not needed any more, or a new one.
                    let both = [at.base, at.index].into_iter().flatten();
                    let old = both.clone().find(|b| self.lock >> b & 1 != 0 && !self.is_live(*b) && Rm::R(*b) != v);
                    let r = old.unwrap_or_else(|| self.fresh(false));
                    self.a.lea(true, r, at);
                    both.filter(|b| *b != r && Rm::R(*b) != v).for_each(|b| self.lock &= !(1 << b));
                    at = Addr::at(r, 0);
                }
                let t = self.fresh(false);
                self.widen(RAX, Rm::M(at), size, false, false);
                let again = self.a.here();
                self.a.mov(t, RAX);
                let n = match op {
                    Locked::Or => 1,
                    Locked::And => 4,
                    _ => 6,
                };
                self.a.alu(n, size, t, v);
                self.a.byte(0xf0);
                self.a.ins(sized(0xb0, 1), t, Rm::M(at));
                self.a.byte(0x75);
                let far = again as i32 - (self.a.here() as i32 + 1);
                self.a.byte(far as i8 as u8);
                self.is_in(d, RAX);
            }
        }
    }

    fn is_live(&self, r: Reg) -> bool {
        let x = self.who[r as usize];
        x != u32::MAX && self.t[x as usize].last > self.i
    }
}
