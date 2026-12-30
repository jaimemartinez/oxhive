// Public: System V Application Binary Interface, AMD64 Architecture Processor Supplement
//! The few pieces of code that are written once: how it goes in and out of the code of the guest, and how a function of ours is called from it.
use super::asm::*;
use super::{Map, NOWHERE};
use crate::ir::Why;
use crate::state::*;

/// Where each one begins, from the beginning of the code.
#[derive(Clone, Copy, Default, Debug)]
pub struct Stubs {
    pub enter: u32,
    pub leave: u32,
    pub leave_link: u32,
    pub leave_go: u32,
    /// The registers are in the state already.
    pub leave_raw: u32,
    pub helper: u32,
    /// After the call: a signal from here on would not be seen by what looks for one.
    pub helper_back: u32,
    /// The instruction that is not one, where a call to a function of ours ends if a signal came during it.
    pub waiting: u32,
    /// Copies between ours and the guest's memory, that say if they could: `fn(to, from, len) -> what was left`.
    pub copy: u32,
    pub copy_fault: u32,
    pub copy_out: u32,
    /// Only in a machine: looks for the page of an access.
    pub slow: u32,
    pub slow_back: u32,
    pub slow_waiting: u32,
}

const SAVED: [Reg; 6] = [RBX, RBP, 12, 13, 14, 15];

fn homes(a: &mut Asm, m: &Map, over: i32, load: bool) {
    for (g, r) in m.pairs() {
        let at = Addr::at(RSP, of(g) + over);
        if load { a.load(r, at) } else { a.store(at, r) }
    }
    for (g, r) in m.pairs_v() {
        let at = Addr::at(RSP, of(g) + over);
        if load { a.movaps_load(r, at) } else { a.movaps_store(at, r) }
    }
}

fn round(a: &mut Asm, field: i32, load: bool) {
    a.ins(enc(0, 1, 0xae), if load { 2 } else { 3 }, Rm::M(Addr::at(RSP, field)));
}

fn put32(a: &mut Asm, field: i32, v: u32) {
    a.ins(enc(0, 0, 0xc7), 0, Rm::M(Addr::at(RSP, field)));
    a.imm32(v);
}

pub fn stubs(a: &mut Asm, homes_: super::Homes) -> Stubs {
    let m = Map::new(homes_);
    debug_assert!(m.home[127] == NOWHERE);
    let mut s = Stubs { enter: a.here(), ..Stubs::default() };
    // enter(state, address). A signal before this looks is seen here; one after it finds this address among those of the code.
    a.alu_imm(7, 2, Rm::M(Addr::at(RDI, PENDING)), 0);
    let quiet = a.short(0x74);
    a.ins(enc(0, 0, 0xc7), 0, Rm::M(Addr::at(RDI, WHY)));
    a.imm32(Why::Signal as u32);
    a.byte(0xc3);
    a.short_end(quiet);
    for r in SAVED {
        a.byte_push(r);
    }
    a.store(Addr::at(RDI, OURS), RSP);
    a.mov(RSP, RDI);
    a.store(Addr::at(RSP, GO), RSI);
    round(a, ROUND_OURS, false);
    round(a, ROUND, true);
    if homes_.flags_in_node {
        a.ins(enc(0, 0, 0x8b), RAX, Rm::M(Addr::at(RSP, FLAGS)));
        a.ax_to_flags();
    }
    homes(a, &m, 0, true);
    a.jmp_rm(Rm::M(Addr::at(RSP, GO)));

    let (leave, raw) = (a.label(), a.label());
    s.leave_link = a.here();
    put32(a, WHY, Why::Link as u32);
    a.jmp(leave);
    s.leave_go = a.here();
    put32(a, WHY, Why::Go as u32);
    s.leave = a.here();
    a.put(leave);
    homes(a, &m, 0, false);
    if homes_.flags_in_node {
        a.flags_to_ax();
        a.ins(enc(0, 0, 0x89), RAX, Rm::M(Addr::at(RSP, FLAGS)));
    }
    s.leave_raw = a.here();
    a.put(raw);
    round(a, ROUND, false);
    round(a, ROUND_OURS, true);
    a.load(RSP, Addr::at(RSP, OURS));
    for r in SAVED.iter().rev() {
        a.byte_pop(*r);
    }
    a.byte(0xfc); // cld: what the functions of ours expect
    a.byte(0xc3);

    // The function is in RAX, its operands in the state, the flags too.
    s.helper = a.here();
    a.alu_imm(5, 3, Rm::R(RSP), 8);
    homes(a, &m, 16, false);
    round(a, ROUND + 16, false);
    round(a, ROUND_OURS + 16, true);
    a.lea(true, RDI, Addr::at(RSP, 16));
    for (i, r) in [RSI, RDX, RCX].into_iter().enumerate() {
        a.load(r, Addr::at(RSP, 16 + ARGS + i as i32 * 8));
    }
    a.call_rm(Rm::R(RAX));
    s.helper_back = a.here();
    round(a, ROUND + 16, true);
    let out = a.label();
    a.alu_imm(7, 2, Rm::M(Addr::at(RSP, 16 + LEAVE)), 0);
    a.jcc(cc::NE, out);
    homes(a, &m, 16, true);
    a.alu_imm(0, 3, Rm::R(RSP), 8);
    a.alu_imm(7, 2, Rm::M(Addr::at(RSP, 8 + PENDING)), 0);
    let w = a.label();
    a.jcc(cc::NE, w);
    a.byte(0xc3);
    a.put(w);
    s.waiting = a.here();
    a.buf.extend_from_slice(&[0x0f, 0x0b]);
    a.put(out);
    a.alu_imm(0, 3, Rm::R(RSP), 16);
    put32(a, LEAVE, 0);
    a.jmp(raw);

    // copy(to, from, len): `rep movsb`, whose fault leaves in RCX what was not copied.
    s.copy = a.here();
    a.mov(RCX, RDX);
    s.copy_fault = a.here();
    a.buf.extend_from_slice(&[0xf3, 0xa4]);
    s.copy_out = a.here();
    a.mov(RAX, RCX);
    a.byte(0xc3);

    // The access is in the state. All the registers stay as they were; the flags of the node do not.
    s.slow = a.here();
    let rest: Vec<Reg> = (0..16).filter(|r| *r != RSP && !m.pairs().any(|(_, h)| h == *r)).collect();
    a.alu_imm(5, 3, Rm::R(RSP), 8);
    homes(a, &m, 16, false);
    for &r in &rest {
        a.store(Addr::at(RSP, 16 + KEEP + r as i32 * 8), r);
    }
    for i in 0..3 {
        a.movaps_store(Addr::at(RSP, 16 + KEEP_V + i * 16), 13 + i as u8);
    }
    round(a, ROUND + 16, false);
    round(a, ROUND_OURS + 16, true);
    a.lea(true, RDI, Addr::at(RSP, 16));
    a.load(RSI, Addr::at(RSP, 8));
    a.byte(0xfc);
    a.call_rm(Rm::M(Addr::at(RSP, 16 + SLOW)));
    s.slow_back = a.here();
    round(a, ROUND + 16, true);
    let out = a.label();
    a.alu_imm(7, 2, Rm::R(RAX), 2);
    a.jcc(cc::E, out);
    a.ins(enc(0, 0, 0x89), RAX, Rm::M(Addr::at(RSP, 16 + DID)));
    homes(a, &m, 16, true);
    for &r in &rest {
        a.load(r, Addr::at(RSP, 16 + KEEP + r as i32 * 8));
    }
    for i in 0..3 {
        a.movaps_load(13 + i as u8, Addr::at(RSP, 16 + KEEP_V + i * 16));
    }
    a.alu_imm(0, 3, Rm::R(RSP), 8);
    a.alu_imm(7, 2, Rm::M(Addr::at(RSP, 8 + PENDING)), 0);
    let w = a.label();
    a.jcc(cc::NE, w);
    a.byte(0xc3);
    a.put(w);
    s.slow_waiting = a.here();
    a.buf.extend_from_slice(&[0x0f, 0x0b]);
    a.put(out);
    a.alu_imm(0, 3, Rm::R(RSP), 16);
    a.jmp(raw);
    a.close();
    s
}

impl Asm {
    fn byte_push(&mut self, r: Reg) {
        if r > 7 {
            self.byte(0x41);
        }
        self.byte(0x50 | r & 7);
    }
    fn byte_pop(&mut self, r: Reg) {
        if r > 7 {
            self.byte(0x41);
        }
        self.byte(0x58 | r & 7);
    }
}
