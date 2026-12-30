// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volumes 1 and 2
//! x86-64, as programs see it.
#![deny(unsafe_code)]
// What it gives to the translator is for a node with x86-64 under Linux, the only one that there is for now.
#![cfg(all(target_arch = "x86_64", target_os = "linux"))]
mod avx;
mod helpers;
mod more;
pub use avx::UPPER;
pub use helpers::{answers, say_all};
mod sse;
mod two;
mod whole;
mod x87;

use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::{Guest, Homes, Step};

/// The numbers of the registers: 0 to 15 are those of the manual.
pub const RSP: u8 = 4;
pub const FS: u8 = 16;
pub const GS: u8 = 17;
/// 1 if the strings go upwards, -1 if downwards.
pub const WAY: u8 = 18;
/// The numbers of ES, DS, FS and GS, 16 bits each: only what a program put in them.
pub const SEGMENTS: u8 = 19;
pub const XMM: u8 = VECTORS;

/// Numbers of [`Why::Other`].
pub const PROTECTED: u32 = 1;

#[derive(Default)]
pub struct X86;

impl Guest for X86 {
    // The first vector has to be in the first of the node: some instructions use it without saying it.
    const HOMES: Homes = Homes { whole: &[4, 0, 7, 6, 2, 1, 3, 5, 8, 12, 13], vectors: &[64, 65, 66, 67, 68, 69, 70, 71, 72, 73, 74, 75, 76], flags: true, flags_in_node: true, shift: 0 };

    fn one(&self, b: &mut Build, pc: u64, code: &[u8]) -> Step {
        let mut r = Reader { b, pc: outside(pc), inside: inside(pc), code, at: 0, wide: false, rex: 0, small: false, rep: 0, seg: None, lock: false, short: false, no_index: None };
        match r.instruction() {
            None => Step::Short,
            Some(false) => Step::Next(r.at as u8),
            Some(true) => Step::End(r.at as u8),
        }
    }
}

/// An operand that may be a register or memory.
#[derive(Clone, Copy)]
pub(crate) enum Rm {
    R(u8),
    M(Mem),
}

/// Reads one instruction. All that reads bytes gives `None` when there are no more.
pub(crate) struct Reader<'a> {
    pub b: &'a mut Build,
    pub pc: u64,
    pub inside: bool,
    code: &'a [u8],
    pub at: usize,
    /// REX.W.
    pub wide: bool,
    pub rex: u8,
    /// 0x66.
    pub small: bool,
    /// 0xf3 or 0xf2.
    pub rep: u8,
    pub seg: Option<u8>,
    pub lock: bool,
    /// Addresses of 32 bits.
    pub short: bool,
    /// Where the byte of an address is whose index is a vector: it is not added.
    pub no_index: Option<usize>,
}

/// Whether the block ends.
pub(crate) type Done = Option<bool>;

impl Reader<'_> {
    pub fn byte(&mut self) -> Option<u8> {
        let v = *self.code.get(self.at)?;
        self.at += 1;
        Some(v)
    }
    /// The one that was read at this place.
    pub fn code_at(&self, at: usize) -> u8 {
        self.code[at]
    }
    pub fn peek(&self, more: usize) -> Option<u8> {
        self.code.get(self.at + more).copied()
    }

    /// A number of so many bytes, with its sign.
    pub fn number(&mut self, bytes: usize) -> Option<i64> {
        let mut v = [0; 8];
        for x in &mut v[..bytes] {
            *x = self.byte()?;
        }
        let n = 64 - 8 * bytes as u32;
        Some(((u64::from_le_bytes(v) << n) as i64) >> n)
    }

    /// The size of the operands that are not bytes.
    pub fn size(&self) -> Size {
        if self.wide {
            B8
        } else if self.small {
            B2
        } else {
            B4
        }
    }
    /// The same for what goes by the stack.
    pub fn stack_size(&self) -> Size {
        if self.small { B2 } else { B8 }
    }

    pub fn next(&self) -> u64 {
        self.pc + self.at as u64
    }

    /// ModRM and what follows it: the register, and the operand. `after`: how many bytes of numbers come after it, that count for the addresses that begin at the next instruction.
    pub fn modrm(&mut self, after: usize) -> Option<(u8, Rm)> {
        let m = self.byte()?;
        let reg = m >> 3 & 7 | (self.rex & 4) << 1;
        let low = m & 7;
        if m >> 6 == 3 {
            return Some((reg, Rm::R(low | (self.rex & 1) << 3)));
        }
        let (mut base, mut index, mut scale) = (ZERO, ZERO, 0);
        let mut disp = 0i64;
        let mut no_base = false;
        if low == 4 {
            let s = self.byte()?;
            scale = s >> 6;
            let i = s >> 3 & 7 | (self.rex & 2) << 2;
            if i != 4 && self.no_index != Some(self.at - 1) {
                index = self.b.get(i);
            }
            if s & 7 == 5 && m >> 6 == 0 {
                no_base = true;
            } else {
                base = self.b.get(s & 7 | (self.rex & 1) << 3);
            }
        } else if low == 5 && m >> 6 == 0 {
            let far = self.number(4)?;
            base = Val::C((self.next() + after as u64).wrapping_add(far as u64));
        } else {
            base = self.b.get(low | (self.rex & 1) << 3);
        }
        match m >> 6 {
            0 if no_base => disp = self.number(4)?,
            1 => disp = self.number(1)?,
            2 => disp = self.number(4)?,
            _ => {}
        }
        let mut mem = Mem { base, index, scale, disp: disp as i32 };
        if self.short {
            let a = self.lea(&mem);
            mem = Mem::at(self.b.ext(a, B4, false, false));
        }
        Some((reg, Rm::M(mem)))
    }

    /// With what its segment adds.
    pub fn seg(&mut self, m: Mem) -> Mem {
        let Some(s) = self.seg else { return m };
        let s = self.b.get(s);
        if m.base == ZERO {
            return Mem { base: s, ..m };
        }
        if m.index == ZERO {
            return Mem { index: s, scale: 0, ..m };
        }
        let base = self.b.add(m.base, s);
        Mem { base, ..m }
    }

    pub fn lea(&mut self, m: &Mem) -> Val {
        let mut v = m.base;
        if m.index != ZERO {
            let i = self.b.bin(Bin::Shl, B8, m.index, Val::C(m.scale as u64));
            v = self.b.add(v, i);
        }
        self.b.add_n(v, m.disp as i64)
    }

    // ---------------------------------------------------------------- registers

    /// What is above the size may be anything.
    pub fn get(&mut self, size: Size, r: u8) -> Val {
        if size == B1 && self.rex == 0 && (4..8).contains(&r) {
            let a = self.b.get(r - 4);
            let d = self.b.tmp();
            self.b.put(Op::High { d, a });
            return Val::T(d);
        }
        self.b.get(r)
    }

    /// `clean`: a number of 32 bits that has zeros above.
    pub fn set(&mut self, size: Size, r: u8, v: Val, clean: bool) {
        match size {
            B8 => self.b.set(r, v),
            B4 => {
                let v = if clean { v } else { self.b.ext(v, B4, false, false) };
                self.b.set(r, v)
            }
            _ => {
                let high = size == B1 && self.rex == 0 && (4..8).contains(&r);
                let g = if high { r - 4 } else { r };
                let a = self.b.get(g);
                let d = self.b.tmp();
                self.b.put(Op::Put { d, a, b: v, size, high });
                self.b.set(g, Val::T(d));
            }
        }
    }

    pub fn read(&mut self, size: Size, rm: Rm) -> Val {
        match rm {
            Rm::R(r) => self.get(size, r),
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.load(m, size, false, false)
            }
        }
    }

    pub fn write(&mut self, size: Size, rm: Rm, v: Val, clean: bool) {
        match rm {
            Rm::R(r) => self.set(size, r, v, clean),
            Rm::M(m) => {
                let m = self.seg(m);
                self.b.store(m, v, size);
            }
        }
    }

    pub fn leave(&mut self, why: Why, pc: u64, n: u32) -> Done {
        self.b.finish(End::Leave { why, pc, n });
        Some(true)
    }

    pub fn unknown(&mut self) -> Done {
        self.leave(Why::Unknown, self.pc, 0)
    }

    /// Reads what goes before, and the operation.
    fn instruction(&mut self) -> Done {
        loop {
            match self.byte()? {
                0x66 => self.small = true,
                x @ (0xf2 | 0xf3) => self.rep = x,
                0x64 => self.seg = Some(FS),
                0x65 => self.seg = Some(GS),
                0x26 | 0x2e | 0x36 | 0x3e => {}
                0x67 => self.short = true,
                0xf0 => self.lock = true,
                x @ 0x40..=0x4f => {
                    self.rex = x;
                    self.wide = x & 8 != 0;
                    let op = self.byte()?;
                    return self.operation(op);
                }
                op => return self.operation(op),
            }
            if self.at > 14 {
                return self.leave(Why::Other, self.pc, PROTECTED);
            }
        }
    }

    fn operation(&mut self, op: u8) -> Done {
        match op {
            0x0f => {
                let op = self.byte()?;
                self.two(op)
            }
            0xc4 | 0xc5 => self.vex(op),
            0xd8..=0xdf => self.x87(op),
            _ => self.one(op),
        }
    }
}
