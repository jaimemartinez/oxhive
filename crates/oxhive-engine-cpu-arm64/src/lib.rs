// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), parts C and D
//! ARM64, as programs see it. [`TABLE`] has each group of instructions with who does it.
#![deny(unsafe_code)]
// What it gives to the translator is for a node with x86-64 under Linux, the only one that there is for now.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod crypto;
mod memory;
mod number;
mod point;
mod slow;
pub mod system;
mod vector;
mod whole;

use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::state::State;
use oxhive_engine_translate::table::{Row, Table, field_s, row};
use oxhive_engine_translate::{Guest, Homes, Step};
use std::sync::atomic::{AtomicBool, Ordering};

/// The numbers of the registers: 0 to 30 are those of the manual.
pub const SP: u8 = 31;
/// TPIDR_EL0.
pub const THREAD: u8 = 32;
/// What a load with a reservation had: its address, and what it read.
pub const HELD: u8 = 33;
pub(crate) const HAD: u8 = 34;
/// FPCR, and the bit QC of FPSR; the other bits are in the state, as x86 has them.
pub const FPCR: u8 = 36;
pub const QC: u8 = 37;
/// How the last jump by a register was done (BTYPE), if where it went to did not take it.
pub const BRANCH: u8 = 39;
/// Some page only takes jumps by a register in the places that say so: from now on each one is done by whoever runs the program ([`Why::Other`], 2).
pub static GUARDED: AtomicBool = AtomicBool::new(false);
/// The bit IDC, that x86 does not have.
pub(crate) const FLUSHED: u8 = 38;
pub const V: u8 = VECTORS;
/// Four more, for what is in the middle.
pub(crate) const MIDDLE: u8 = V + 32;

pub(crate) enum Did {
    Next,
    Done,
    Unknown,
}
use Did::*;

type Do = fn(&mut Arm<'_>, u32) -> Did;

pub struct Arm64 {
    table: Table<Do>,
    fma: bool,
    ciphers: bool,
    /// Somebody looks at FPSR.
    looked: AtomicBool,
    /// Somebody takes what is too small as zero.
    flush: AtomicBool,
    /// Every operation with a point is done exactly by hand: the way that somebody chose is not one of the node.
    careful: AtomicBool,
}

impl Default for Arm64 {
    fn default() -> Self {
        Arm64 { table: Table::new(&TABLE), fma: std::is_x86_feature_detected!("fma") && std::is_x86_feature_detected!("avx"), ciphers: ciphers(), looked: AtomicBool::new(false), flush: AtomicBool::new(false), careful: AtomicBool::new(false) }
    }
}

/// Whether AES and its relatives are there.
pub fn ciphers() -> bool {
    std::is_x86_feature_detected!("aes") && std::is_x86_feature_detected!("pclmulqdq")
}

/// Writes what one instruction does.
pub(crate) struct Arm<'a> {
    pub b: &'a mut Build,
    pub pc: u64,
    pub fma: bool,
    /// Whether the node has AES and the product of polynomials.
    pub ciphers: bool,
    pub careful: bool,
    /// Whether it is for a whole machine, that has spaces and says by itself what is wrong with an address.
    pub system: bool,
    looked: &'a AtomicBool,
    flush: &'a AtomicBool,
}

impl Guest for Arm64 {
    const HOMES: Homes = Homes { whole: &[31, 0, 1, 2, 3, 19, 20, 4, 8, 29, 30], vectors: &[64, 65, 66, 67, 68, 69, 70, 71, 80, 81, 82, 95, 94], flags: true, flags_in_node: false, shift: 2 };

    const POSITIVE: bool = true;

    fn exact(&self, s: &mut State, code: &[u8]) -> bool {
        let Some(c) = code.first_chunk::<4>().map(|c| u32::from_le_bytes(*c)) else { return false };
        s.pc = s.pc.wrapping_add(4);
        let r = (c & 31) as usize;
        let v = if r == 31 { 0 } else { s.regs[r] };
        match c & !31 {
            // msr fpcr
            0xd51b_4400 => {
                put_control(s, v);
                self.flush.fetch_or(v >> 24 & 1 != 0, Ordering::SeqCst);
                if v >> 25 & 1 == 0 && !(v >> 24 & 1 != 0 && self.looked.load(Ordering::SeqCst)) {
                    return false;
                }
            }
            // msr fpsr, mrs fpsr
            0xd51b_4420 => put_state(s, v),
            0xd53b_4420 if r != 31 => s.regs[r] = state(s),
            0xd53b_4420 => {}
            _ => {
                slow::by_hand(s, c);
                return false;
            }
        }
        !self.careful.swap(true, Ordering::SeqCst)
    }

    fn one(&self, b: &mut Build, pc: u64, code: &[u8]) -> Step {
        let Some(word) = code.first_chunk::<4>().filter(|_| pc.is_multiple_of(4)) else { return Step::Short };
        let word = u32::from_le_bytes(*word);
        let mut a = self.arm(b, pc);
        match self.did(&mut a, word) {
            Next => Step::Next(4),
            Done => Step::End(4),
            Unknown => {
                b.finish(End::Leave { why: Why::Unknown, pc, n: 0 });
                Step::End(4)
            }
        }
    }
}

impl Arm64 {
    pub(crate) fn arm<'a>(&'a self, b: &'a mut Build, pc: u64) -> Arm<'a> {
        Arm { b, pc, fma: self.fma, ciphers: self.ciphers, careful: self.careful.load(Ordering::SeqCst), system: false, looked: &self.looked, flush: &self.flush }
    }

    pub(crate) fn did(&self, a: &mut Arm, word: u32) -> Did {
        self.table.find(word).map_or(Unknown, |f| f(a, word))
    }
}

/// FPSR as the guest sees it.
pub fn state(s: &State) -> u64 {
    slow::state(s)
}
pub fn put_state(s: &mut State, v: u64) {
    slow::put_state(s, v);
}
/// FPCR.
pub fn put_control(s: &mut State, v: u64) {
    slow::put_control(s, v);
}

/// The address of an instruction with reservation, `code`, if it was wrong because it is not aligned.
pub fn unaligned(s: &State, code: u32) -> Option<u64> {
    if code & 0x3f80_0000 != 0x0800_0000 {
        return None;
    }
    let len = if code >> 21 & 1 != 0 { 8 << (code >> 30 & 1) } else { 1 << (code >> 30) };
    let at = s.regs[rn(code) as usize];
    (!at.is_multiple_of(len)).then_some(at)
}

/// The conditions in those of x86, with C turned. The last two are always so.
const CONDITIONS: [u8; 14] = [4, 5, 3, 2, 8, 9, 0, 1, 7, 6, 13, 12, 15, 14];

pub(crate) fn condition(c: u32) -> Option<u8> {
    CONDITIONS.get(c as usize).copied()
}

/// N Z C V, in the bits 3 to 0, as [`Op::GetFlags`] writes them.
pub(crate) fn flags_word(nzcv: u32) -> u16 {
    let b = |n: u32| (nzcv >> n & 1) as u16;
    b(3) << 15 | b(2) << 14 | (b(1) ^ 1) << 8 | b(0) | 1 << 9
}

impl Arm<'_> {
    /// A register, where 31 is zero.
    pub fn r(&mut self, n: u32) -> Val {
        if n == 31 { ZERO } else { self.b.get(n as u8) }
    }
    /// A register, where 31 is the stack.
    pub fn rs(&mut self, n: u32) -> Val {
        self.b.get(n as u8)
    }
    pub fn set(&mut self, n: u32, v: Val) {
        if n != 31 {
            self.b.set(n as u8, v);
        }
    }
    pub fn v(&mut self, n: u32) -> Val {
        self.b.get(V + n as u8)
    }
    pub fn set_v(&mut self, n: u32, v: Val) {
        self.b.set(V + n as u8, v);
    }
    /// FPSR is going to be looked at. If something was done with it that the node does not tell, it comes out, and from then on all is done by hand.
    fn look(&mut self) -> bool {
        self.looked.store(true, Ordering::SeqCst);
        let out = self.flush.load(Ordering::SeqCst) && !self.careful;
        if out {
            self.b.finish(End::Leave { why: Why::Exact, pc: self.pc, n: 0 });
        }
        out
    }

    /// The function that does all those of vectors, that knows them by their number.
    pub fn slow(&mut self, code: u32) -> Did {
        if !slow::knows(code) {
            return Unknown;
        }
        self.b.call(slow::run, [Val::C(code as u64), ZERO, ZERO], false, false);
        Next
    }
    pub fn turn_carry(&mut self) {
        self.b.put(Op::Carry { how: 2 });
    }

    fn go(&mut self, to: To) -> Did {
        self.b.finish(End::Go(to));
        Done
    }
}

pub(crate) fn rd(c: u32) -> u32 {
    c & 31
}
pub(crate) fn rn(c: u32) -> u32 {
    c >> 5 & 31
}
pub(crate) fn rm(c: u32) -> u32 {
    c >> 16 & 31
}
pub(crate) fn ra(c: u32) -> u32 {
    c >> 10 & 31
}
/// 32 or 64 bits, by the first bit.
pub(crate) fn sf(c: u32) -> Size {
    if c >> 31 != 0 { B8 } else { B4 }
}

// ------------------------------------------------------------------- jumps

fn jump(a: &mut Arm, c: u32) -> Did {
    let to = a.pc.wrapping_add((field_s(c, 0, 26) * 4) as u64);
    if c >> 31 != 0 {
        a.b.far = true;
        a.set(30, Val::C(a.pc + 4));
    }
    a.go(To::Out(to))
}

fn jump_if(a: &mut Arm, c: u32) -> Did {
    let to = To::Out(a.pc.wrapping_add((field_s(c, 5, 19) * 4) as u64));
    match condition(c & 15) {
        Some(cc) => {
            a.b.finish(End::If { cc, yes: to, no: To::Out(a.pc + 4) });
            Done
        }
        None => a.go(to),
    }
}

fn jump_zero(a: &mut Arm, c: u32) -> Did {
    let to = To::Out(a.pc.wrapping_add((field_s(c, 5, 19) * 4) as u64));
    let zero = c >> 24 & 1 == 0;
    match a.r(rd(c)) {
        Val::C(v) => {
            let to = if (v & mask(sf(c)) == 0) == zero { to } else { To::Out(a.pc + 4) };
            a.go(to)
        }
        v => {
            a.b.finish(End::IfBits { size: sf(c), a: v, bits: mask(sf(c)), zero, yes: to, no: To::Out(a.pc + 4) });
            Done
        }
    }
}

fn jump_bit(a: &mut Arm, c: u32) -> Did {
    let to = To::Out(a.pc.wrapping_add((field_s(c, 5, 14) * 4) as u64));
    let bit = c >> 31 << 5 | c >> 19 & 31;
    let zero = c >> 24 & 1 == 0;
    match a.r(rd(c)) {
        Val::C(v) => {
            let to = if (v >> bit & 1 == 0) == zero { to } else { To::Out(a.pc + 4) };
            a.go(to)
        }
        v => {
            a.b.finish(End::IfBits { size: if bit < 32 { B4 } else { B8 }, a: v, bits: 1 << bit, zero, yes: to, no: To::Out(a.pc + 4) });
            Done
        }
    }
}

fn jump_register(a: &mut Arm, c: u32) -> Did {
    if c >> 21 & 3 != 2 && GUARDED.load(Ordering::Relaxed) {
        return leave(a, Why::Other, a.pc, 2);
    }
    let to = a.r(rn(c));
    if c >> 21 & 3 == 1 {
        a.set(30, Val::C(a.pc + 4));
    }
    a.b.finish(End::Jump(to));
    Done
}

// ------------------------------------------------------------------ system

fn leave(a: &mut Arm, why: Why, pc: u64, n: u32) -> Did {
    a.b.finish(End::Leave { why, pc, n });
    Done
}

fn system_call(a: &mut Arm, _: u32) -> Did {
    leave(a, Why::System, a.pc + 4, 0)
}

/// `hlt`: only the one of what a program asks of whoever looks after it.
fn halt(a: &mut Arm, c: u32) -> Did {
    if c >> 5 & 0xffff == 0xf000 { leave(a, Why::Other, a.pc, 1) } else { Unknown }
}

fn stop(a: &mut Arm, _: u32) -> Did {
    leave(a, Why::Stop, a.pc, 0)
}

fn nothing(_: &mut Arm, _: u32) -> Did {
    Next
}

fn barrier(a: &mut Arm, c: u32) -> Did {
    match c >> 5 & 7 {
        // clrex
        2 => a.b.set(HELD, Val::C(u64::MAX)),
        4 | 5 => a.b.put(Op::Fence),
        6 => {}
        _ => return Unknown,
    }
    Next
}

/// Caches: only to clean some memory does something. What was translated is thrown away when it is written.
fn cache(a: &mut Arm, c: u32) -> Did {
    match c >> 5 & 0x3fff {
        // op1, CRn, CRm and op2 of `dc zva`
        0x1ba1 => {
            let at = a.r(rd(c));
            let at = a.b.bin(Bin::And, B8, at, Val::C(!63));
            let zero = a.b.to_vec(ZERO, true);
            for i in 0..4 {
                a.b.put(Op::StoreV { m: Mem::at(at).plus(i * 16), a: zero, size: B16 });
            }
            Next
        }
        // ic ivau; dc cvac, cvau, cvap, civac
        0x1ba9 | 0x1bd1 | 0x1bd9 | 0x1be1 | 0x1bf1 => Next,
        _ => Unknown,
    }
}

/// How many times a second the clock that programs see goes: once a nanosecond.
const HERTZ: u64 = 1_000_000_000;

fn register(a: &mut Arm, c: u32) -> Did {
    let (reads, which, t) = (c >> 21 & 1 != 0, c >> 5 & 0x7fff, rd(c));
    // The bit 14 is op0 - 2, then op1, CRn, CRm and op2.
    const fn of(op1: u32, n: u32, m: u32, op2: u32) -> u32 {
        1 << 14 | op1 << 11 | n << 7 | m << 3 | op2
    }
    const THREAD_: u32 = of(3, 13, 0, 2);
    const FLAGS: u32 = of(3, 4, 2, 0);
    const POINT: u32 = of(3, 4, 4, 0);
    const POINT_STATE: u32 = of(3, 4, 4, 1);
    if reads {
        let v = match which {
            THREAD_ => a.b.get(THREAD),
            // TPIDRRO, CTR, DCZID, CNTFRQ
            w if w == of(3, 13, 0, 3) => ZERO,
            w if w == of(3, 0, 0, 1) => Val::C(0x8444_c004),
            w if w == of(3, 0, 0, 7) => Val::C(4),
            w if w == of(3, 14, 0, 0) => Val::C(HERTZ),
            w if w == of(3, 14, 0, 2) => a.b.call(slow::clock, [ZERO; 3], false, false),
            FLAGS => {
                let d = a.b.tmp();
                a.b.put(Op::GetFlags { d });
                let f = Val::T(d);
                let b = &mut *a.b;
                let f = b.bin(Bin::Xor, B4, f, Val::C(1 << 8));
                let mut v = ZERO;
                for (from, to) in [(15, 31), (14, 30), (8, 29), (0, 28)] {
                    let x = b.bin(Bin::Shr, B4, f, Val::C(from));
                    let x = b.bin(Bin::And, B4, x, Val::C(1));
                    let x = b.bin(Bin::Shl, B4, x, Val::C(to));
                    v = b.bin(Bin::Or, B4, v, x);
                }
                v
            }
            POINT => a.b.get(FPCR),
            POINT_STATE => {
                if a.look() {
                    return Done;
                }
                a.b.call(slow::get_state, [ZERO; 3], false, false)
            }
            // What it is and what it has, as the kernel lets a program see it (`HWCAP_CPUID`): only what is done here.
            w if w & !0x3f == of(0, 0, 0, 0) && matches!(w >> 3 & 7, 0 | 4..=7) => Val::C(told(w >> 3 & 7, w & 7)),
            _ => return Unknown,
        };
        a.set(t, v);
        return Next;
    }
    let v = a.r(t);
    match which {
        THREAD_ => a.b.set(THREAD, v),
        FLAGS => {
            let b = &mut *a.b;
            let mut f = Val::C(1 << 9);
            for (from, to) in [(31, 15), (30, 14), (29, 8), (28, 0)] {
                let x = b.bin(Bin::Shr, B4, v, Val::C(from));
                let x = b.bin(Bin::And, B4, x, Val::C(1));
                let x = b.bin(Bin::Shl, B4, x, Val::C(to));
                f = b.bin(Bin::Or, B4, f, x);
            }
            let f = b.bin(Bin::Xor, B4, f, Val::C(1 << 8));
            b.put(Op::SetFlags { a: f });
        }
        POINT => {
            a.b.finish(End::Leave { why: Why::Exact, pc: a.pc, n: 0 });
            return Done;
        }
        POINT_STATE => {
            if a.look() {
                return Done;
            }
            a.b.call(slow::set_state, [v, ZERO, ZERO], false, false);
        }
        _ => return Unknown,
    }
    Next
}

/// The registers that say what the processor is: CRm and op2.
fn told(m: u32, op2: u32) -> u64 {
    match (m, op2) {
        // MIDR: of nobody, like the general one of QEMU; MPIDR: the only one.
        (0, 0) => 0x000f_0510,
        (0, 5) => 0x8000_0000,
        // Programs of 64 bits.
        (4, 0) => 0x11,
        // AES and the product, SHA1, SHA-256, CRC32, LSE, products of bytes.
        (6, 0) => (if ciphers() { 2 << 4 } else { 0 }) | 1 << 8 | 1 << 12 | 1 << 16 | 2 << 20 | 1 << 44,
        _ => 0,
    }
}

/// All of them. A line goes before those that would take it too.
static TABLE: [Row<Do>; 79] = [
    row("x001 01ii iiii iiii iiii iiii iiii iiii", jump as Do),
    row("0101 0100 iiii iiii iiii iiii iii0 cccc", jump_if),
    row("s011 010n iiii iiii iiii iiii iiit tttt", jump_zero),
    row("b011 011n bbbb biii iiii iiii iiit tttt", jump_bit),
    row("1101 0110 0001 1111 0000 00nn nnn0 0000", jump_register),
    row("1101 0110 0011 1111 0000 00nn nnn0 0000", jump_register),
    row("1101 0110 0101 1111 0000 00nn nnn0 0000", jump_register),
    row("1101 0100 000i iiii iiii iiii iii0 0001", system_call),
    row("1101 0100 001i iiii iiii iiii iii0 0000", stop),
    row("1101 0100 010i iiii iiii iiii iii0 0000", halt),
    row("1101 0101 0000 0011 0010 xxxx xxx1 1111", nothing),
    row("1101 0101 0000 0011 0011 xxxx xxx1 1111", barrier),
    row("1101 0101 0000 1ooo nnnn mmmm ooot tttt", cache),
    row("1101 0101 00l1 xooo nnnn mmmm ooot tttt", register),
    // Whole numbers.
    row("0ii1 0000 iiii iiii iiii iiii iiid dddd", whole::address),
    row("1ii1 0000 iiii iiii iiii iiii iiid dddd", whole::address),
    row("sos1 0001 0hii iiii iiii iinn nnnd dddd", whole::add_number),
    row("soo1 0010 0nrr rrrr ssss ssnn nnnd dddd", whole::logic_number),
    row("soo1 0010 1hhi iiii iiii iiii iiid dddd", whole::move_number),
    row("soo1 0011 0nrr rrrr ssss ssnn nnnd dddd", whole::field_of),
    row("s001 0011 1n0m mmmm ssss ssnn nnnd dddd", whole::extract),
    row("soo0 1010 hhnm mmmm iiii iinn nnnd dddd", whole::logic),
    row("soo0 1011 hh0m mmmm iiii iinn nnnd dddd", whole::add_moved),
    row("soo0 1011 001m mmmm oooi iinn nnnd dddd", whole::add_extended),
    row("soo1 1010 000m mmmm 0000 00nn nnnd dddd", whole::add_carry),
    row("so11 1010 010m mmmm cccc i0nn nnn0 ffff", whole::compare_if),
    row("so01 1010 100m mmmm cccc 0onn nnnd dddd", whole::select),
    row("s001 1010 110m mmmm oooo oonn nnnd dddd", whole::two),
    row("s101 1010 1100 0000 000o oonn nnnd dddd", whole::one),
    row("s001 1011 ooom mmmm oaaa aann nnnd dddd", whole::three),
    // Memory.
    row("oo01 1000 iiii iiii iiii iiii iiit tttt", memory::literal),
    row("oo01 1100 iiii iiii iiii iiii iiit tttt", memory::literal_v),
    row("ss00 1000 0l0s ssss 0ttt ttnn nnnt tttt", memory::exclusive),
    row("ss00 1000 0l0s ssss 1ttt ttnn nnnt tttt", memory::exclusive),
    row("1s00 1000 0l1s ssss ottt ttnn nnnt tttt", memory::exclusive_two),
    row("0s00 1000 0l1s ssss o111 11nn nnnt tttt", memory::compare_two),
    row("ss00 1000 1l0x xxxx o111 11nn nnnt tttt", memory::ordered),
    row("ss00 1000 1l1s ssss o111 11nn nnnt tttt", memory::compare),
    row("oo10 100m mlii iiii ittt ttnn nnnt tttt", memory::pair),
    row("oo10 110m mlii iiii ittt ttnn nnnt tttt", memory::pair_v),
    row("ss11 1000 al1s ssss oooo 00nn nnnt tttt", memory::atomic),
    row("ss11 1000 oo1m mmmm ooox 10nn nnnt tttt", memory::by_register),
    row("ss11 1100 oo1m mmmm ooox 10nn nnnt tttt", memory::by_register_v),
    row("ss11 1000 oo0i iiii iiii mmnn nnnt tttt", memory::near),
    row("ss11 1100 oo0i iiii iiii m0nn nnnt tttt", memory::near_v),
    row("ss11 1100 oo0i iiii iiii 01nn nnnt tttt", memory::near_v),
    row("ss11 1100 oo0i iiii iiii 11nn nnnt tttt", memory::near_v),
    row("ss11 1001 ooii iiii iiii iinn nnnt tttt", memory::up),
    row("ss11 1101 ooii iiii iiii iinn nnnt tttt", memory::up_v),
    row("0q00 1100 0l00 0000 oooo ssnn nnnt tttt", memory::many),
    row("0q00 1100 1l0m mmmm oooo ssnn nnnt tttt", memory::many),
    row("0q00 1101 0lr0 0000 ooos ssnn nnnt tttt", memory::lane),
    row("0q00 1101 1lrm mmmm ooos ssnn nnnt tttt", memory::lane),
    // Numbers with a point.
    row("0001 1110 tt1m mmmm 0000 10nn nnnd dddd", point::two),
    row("0001 1110 tt1m mmmm 0001 10nn nnnd dddd", point::two),
    row("0001 1110 tt1m mmmm 0010 10nn nnnd dddd", point::two),
    row("0001 1110 tt1m mmmm 0011 10nn nnnd dddd", point::two),
    row("0001 1110 tt1m mmmm 1000 10nn nnnd dddd", point::two),
    row("0001 1110 tt1m mmmm 01oo 10nn nnnd dddd", point::slow),
    row("0001 1110 tt1o oooo o100 00nn nnnd dddd", point::one),
    row("0001 1110 tt1m mmmm 0010 00nn nnno o000", point::compare),
    row("0001 1110 tt1m mmmm cccc 01nn nnno ffff", point::compare_if),
    row("0001 1110 tt1m mmmm cccc 11nn nnnd dddd", point::select),
    row("0001 1110 tt1i iiii iii1 0000 000d dddd", point::number),
    row("0001 1111 ttom mmmm oaaa aann nnnd dddd", point::fused),
    row("s001 1110 tt1m mooo 0000 00nn nnnd dddd", point::whole),
    row("s001 1110 tt0m mooo ffff ffnn nnnd dddd", point::slow),
    // Vectors.
    row("0100 1110 0010 1000 01oo 10nn nnnd dddd", crypto::aes),
    row("0q00 1110 111m mmmm 1110 00nn nnnd dddd", crypto::product),
    row("0qu0 1110 ss1m mmmm oooo o1nn nnnd dddd", vector::same),
    row("0q00 1110 000i iiii 0ooo o1nn nnnd dddd", vector::copy),
    row("0110 1110 000i iiii 0jjj j1nn nnnd dddd", vector::insert),
    row("0q00 1110 ss0m mmmm 0ooo 10nn nnnd dddd", vector::permute),
    row("0q10 1110 000m mmmm 0iii i0nn nnnd dddd", vector::extract),
    row("0qu0 1111 0hhh hbbb oooo o1nn nnnd dddd", vector::moved),
    row("0qu0 1110 ss10 000o oooo 10nn nnnd dddd", vector::one),
    row("0101 1110 000i iiii 0000 01nn nnnd dddd", vector::copy_one),
    row("0qx0 111x xxxx xxxx xxxx xxxx xxxx xxxx", point::slow),
    row("01x1 111x xxxx xxxx xxxx xxxx xxxx xxxx", point::slow),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_flags_are_turned() {
        assert_eq!(flags_word(0), 1 << 9 | 1 << 8);
        assert_eq!(flags_word(0b1111), 1 << 15 | 1 << 14 | 1 << 9 | 1);
    }

    #[test]
    fn some_are_known() {
        let t = Arm64::default();
        // ret, svc, add x0 x1 x2, ldr q0 [x0], fadd d0 d1 d2, cmeq v0.16b v1.16b v2.16b
        for c in [0xd65f_03c0, 0xd400_0001, 0x8b02_0020, 0x3dc0_0000, 0x1e62_2820, 0x6e22_8c20] {
            assert!(t.table.find(c).is_some(), "{c:x}");
        }
        assert!(t.table.find(0).is_none());
    }
}
