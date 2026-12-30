// Public: Intel 64 and IA-32 Architectures Software Developer's Manual, volume 2
//! Writes instructions of x86-64. It knows how each one is put in bytes, and nothing else.

pub type Reg = u8;
pub const RAX: Reg = 0;
pub const RCX: Reg = 1;
pub const RDX: Reg = 2;
pub const RBX: Reg = 3;
pub const RSP: Reg = 4;
pub const RBP: Reg = 5;
pub const RSI: Reg = 6;
pub const RDI: Reg = 7;

/// An address: base, index times 1, 2, 4 or 8, and a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addr {
    pub base: Option<Reg>,
    pub index: Option<Reg>,
    pub scale: u8,
    pub disp: i32,
}

impl Addr {
    pub fn at(base: Reg, disp: i32) -> Addr {
        Addr { base: Some(base), index: None, scale: 0, disp }
    }
}

/// The operand that may be a register or memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rm {
    R(Reg),
    M(Addr),
}

/// An instruction without its operands: `kind` is what goes before (0, 0x66, 0xf3, 0xf2), `map` 0 (none), 1 (0f), 2 (0f 38), 3 (0f 3a).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Enc {
    pub kind: u8,
    pub map: u8,
    pub op: u8,
    /// Of 64 bits.
    pub wide: bool,
    /// The register, or the other operand, is one of 8 bits: `spl` and those like it need a prefix.
    pub low: bool,
}

pub const fn enc(kind: u8, map: u8, op: u8) -> Enc {
    Enc { kind, map, op, wide: false, low: false }
}

impl Enc {
    pub const fn w(mut self, wide: bool) -> Enc {
        self.wide = wide;
        self
    }
    pub const fn b(mut self, low: bool) -> Enc {
        self.low = low;
        self
    }
}

/// A place in the code that a jump goes to, known now or later.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Label(pub u32);

#[derive(Default)]
pub struct Asm {
    pub buf: Vec<u8>,
    labels: Vec<u32>,
    fixes: Vec<(u32, Label)>,
    /// Places with the distance to a word that is not in the code: where, and the number of the word.
    pub words: Vec<(u32, u32)>,
}

const FAR: u32 = u32::MAX;

/// Conditions, with the numbers of the processor. The one with the lowest bit changed is its opposite.
pub mod cc {
    pub const O: u8 = 0;
    pub const NO: u8 = 1;
    pub const B: u8 = 2;
    pub const AE: u8 = 3;
    pub const E: u8 = 4;
    pub const NE: u8 = 5;
    pub const BE: u8 = 6;
    pub const A: u8 = 7;
    pub const S: u8 = 8;
    pub const NS: u8 = 9;
    pub const P: u8 = 10;
    pub const NP: u8 = 11;
    pub const L: u8 = 12;
    pub const GE: u8 = 13;
    pub const LE: u8 = 14;
    pub const G: u8 = 15;
}

impl Asm {
    pub fn clear(&mut self) {
        self.buf.clear();
        self.labels.clear();
        self.fixes.clear();
        self.words.clear();
    }

    pub fn here(&self) -> u32 {
        self.buf.len() as u32
    }

    pub fn label(&mut self) -> Label {
        self.labels.push(FAR);
        Label(self.labels.len() as u32 - 1)
    }

    pub fn put(&mut self, l: Label) {
        debug_assert_eq!(self.labels[l.0 as usize], FAR);
        self.labels[l.0 as usize] = self.here();
    }

    pub fn place_of(&self, l: Label) -> u32 {
        self.labels[l.0 as usize]
    }

    /// Fills in the distances of the jumps. Every label has to have its place.
    pub fn close(&mut self) {
        for &(at, l) in &self.fixes {
            let to = self.labels[l.0 as usize];
            assert!(to != FAR, "a jump to nowhere");
            let far = (to as i32) - (at as i32 + 4);
            self.buf[at as usize..at as usize + 4].copy_from_slice(&far.to_le_bytes());
        }
        self.fixes.clear();
    }

    pub fn byte(&mut self, b: u8) {
        self.buf.push(b);
    }

    pub fn imm32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    fn tail(&mut self, reg: u8, rm: Rm) {
        let reg = (reg & 7) << 3;
        match rm {
            Rm::R(r) => self.byte(0xc0 | reg | (r & 7)),
            Rm::M(a) => {
                debug_assert!(a.index != Some(RSP));
                let Some(base) = a.base else {
                    // Without a base: a SIB byte that says so, and 32 bits.
                    self.byte(reg | 4);
                    self.byte(a.scale << 6 | (a.index.unwrap_or(4) & 7) << 3 | 5);
                    self.imm32(a.disp as u32);
                    return;
                };
                let how = if a.disp == 0 && base & 7 != 5 { 0 } else if a.disp as i8 as i32 == a.disp { 0x40 } else { 0x80 };
                if a.index.is_some() || base & 7 == 4 {
                    self.byte(how | reg | 4);
                    self.byte(a.scale << 6 | (a.index.unwrap_or(4) & 7) << 3 | base & 7);
                } else {
                    self.byte(how | reg | base & 7);
                }
                match how {
                    0x40 => self.byte(a.disp as u8),
                    0x80 => self.imm32(a.disp as u32),
                    _ => {}
                }
            }
        }
    }

    fn head(&mut self, e: Enc, reg: u8, x: u8, b: u8, force: bool) {
        if e.kind != 0 {
            self.byte(e.kind);
        }
        let rex = (e.wide as u8) << 3 | (reg >> 3 & 1) << 2 | (x >> 3 & 1) << 1 | b >> 3 & 1;
        if rex != 0 || force {
            self.byte(0x40 | rex);
        }
        match e.map {
            0 => {}
            1 => self.byte(0x0f),
            2 => self.buf.extend_from_slice(&[0x0f, 0x38]),
            _ => self.buf.extend_from_slice(&[0x0f, 0x3a]),
        }
        self.byte(e.op);
    }

    /// Any instruction with a register (or a number in its place) and an operand.
    pub fn ins(&mut self, e: Enc, reg: u8, rm: Rm) {
        let (x, b, low) = match rm {
            Rm::R(r) => (0, r, r),
            Rm::M(a) => (a.index.unwrap_or(0), a.base.unwrap_or(0), 0),
        };
        let force = e.low && ((4..8).contains(&reg) || (4..8).contains(&low));
        self.head(e, reg, x, b, force);
        self.tail(reg, rm);
    }

    /// The same, with a third operand: those of VEX. `kind`: 0, 1 (66), 2 (f3), 3 (f2).
    #[allow(clippy::too_many_arguments)]
    pub fn vex(&mut self, kind: u8, map: u8, op: u8, wide: bool, reg: Reg, second: Reg, rm: Rm) {
        let (x, b) = match rm {
            Rm::R(r) => (0, r),
            Rm::M(a) => (a.index.unwrap_or(0), a.base.unwrap_or(0)),
        };
        self.byte(0xc4);
        self.byte((!reg >> 3 & 1) << 7 | (!x >> 3 & 1) << 6 | (!b >> 3 & 1) << 5 | map);
        self.byte((wide as u8) << 7 | (!second & 15) << 3 | kind);
        self.byte(op);
        self.tail(reg, rm);
    }

    // ---------------------------------------------------------------- moves

    /// Without touching the flags, whatever the number is.
    pub fn mov_imm(&mut self, r: Reg, v: u64) {
        if v >> 32 == 0 {
            if r > 7 {
                self.byte(0x41);
            }
            self.byte(0xb8 | r & 7);
            self.imm32(v as u32);
        } else if v as i32 as i64 as u64 == v {
            self.ins(enc(0, 0, 0xc7).w(true), 0, Rm::R(r));
            self.imm32(v as u32);
        } else {
            self.byte(0x48 | r >> 3);
            self.byte(0xb8 | r & 7);
            self.buf.extend_from_slice(&v.to_le_bytes());
        }
    }

    pub fn mov(&mut self, d: Reg, s: Reg) {
        if d != s {
            self.ins(enc(0, 0, 0x8b).w(true), d, Rm::R(s));
        }
    }

    /// The low half, and zeros above.
    pub fn mov32(&mut self, d: Reg, s: Reg) {
        self.ins(enc(0, 0, 0x8b), d, Rm::R(s));
    }

    pub fn load(&mut self, d: Reg, a: Addr) {
        self.ins(enc(0, 0, 0x8b).w(true), d, Rm::M(a));
    }

    pub fn store(&mut self, a: Addr, s: Reg) {
        self.ins(enc(0, 0, 0x89).w(true), s, Rm::M(a));
    }

    /// `mov qword [a], number`, for those of 32 bits with sign.
    pub fn store_imm(&mut self, a: Addr, v: i32) {
        self.ins(enc(0, 0, 0xc7).w(true), 0, Rm::M(a));
        self.imm32(v as u32);
    }

    pub fn lea(&mut self, wide: bool, d: Reg, a: Addr) {
        self.ins(enc(0, 0, 0x8d).w(wide), d, Rm::M(a));
    }

    pub fn movaps(&mut self, d: Reg, s: Reg) {
        if d != s {
            self.ins(enc(0, 1, 0x28), d, Rm::R(s));
        }
    }

    pub fn movaps_load(&mut self, d: Reg, a: Addr) {
        self.ins(enc(0, 1, 0x28), d, Rm::M(a));
    }

    pub fn movaps_store(&mut self, a: Addr, s: Reg) {
        self.ins(enc(0, 1, 0x29), s, Rm::M(a));
    }

    // ---------------------------------------------------------------- whole numbers

    /// `add or adc sbb and sub xor cmp`, by its number 0 to 7: `d = d op rm`. `size` is the logarithm of the bytes.
    pub fn alu(&mut self, op: u8, size: u8, d: Reg, rm: Rm) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, op << 3 | 2 | (size != 0) as u8).w(size == 3).b(size == 0), d, rm);
    }

    /// The same with the memory, or the other register, as the one that changes.
    pub fn alu_to(&mut self, op: u8, size: u8, rm: Rm, s: Reg) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, op << 3 | (size != 0) as u8).w(size == 3).b(size == 0), s, rm);
    }

    pub fn alu_imm(&mut self, op: u8, size: u8, rm: Rm, v: i32) {
        let kind = if size == 1 { 0x66 } else { 0 };
        if size == 0 {
            self.ins(enc(0, 0, 0x80).b(true), op, rm);
            self.byte(v as u8);
        } else if v as i8 as i32 == v {
            self.ins(enc(kind, 0, 0x83).w(size == 3), op, rm);
            self.byte(v as u8);
        } else {
            self.ins(enc(kind, 0, 0x81).w(size == 3), op, rm);
            if size == 1 {
                self.buf.extend_from_slice(&(v as u16).to_le_bytes());
            } else {
                self.imm32(v as u32);
            }
        }
    }

    pub fn test(&mut self, size: u8, a: Reg, b: Reg) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, 0x84 | (size != 0) as u8).w(size == 3).b(size == 0), b, Rm::R(a));
    }

    pub fn test_imm(&mut self, size: u8, a: Rm, v: i32) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, 0xf6 | (size != 0) as u8).w(size == 3).b(size == 0), 0, a);
        match size {
            0 => self.byte(v as u8),
            1 => self.buf.extend_from_slice(&(v as u16).to_le_bytes()),
            _ => self.imm32(v as u32),
        }
    }

    /// `test not neg mul imul div idiv` are 0, 2 to 7 of this group.
    pub fn unary(&mut self, op: u8, size: u8, rm: Rm) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, 0xf6 | (size != 0) as u8).w(size == 3).b(size == 0), op, rm);
    }

    /// `rol ror rcl rcr shl shr (sal) sar`, by its number, by a constant.
    pub fn shift_imm(&mut self, op: u8, size: u8, rm: Rm, n: u8) {
        let kind = if size == 1 { 0x66 } else { 0 };
        if n == 1 {
            self.ins(enc(kind, 0, 0xd0 | (size != 0) as u8).w(size == 3).b(size == 0), op, rm);
        } else {
            self.ins(enc(kind, 0, 0xc0 | (size != 0) as u8).w(size == 3).b(size == 0), op, rm);
            self.byte(n);
        }
    }

    /// The same, by CL.
    pub fn shift_cl(&mut self, op: u8, size: u8, rm: Rm) {
        let kind = if size == 1 { 0x66 } else { 0 };
        self.ins(enc(kind, 0, 0xd2 | (size != 0) as u8).w(size == 3).b(size == 0), op, rm);
    }

    pub fn setcc(&mut self, cc: u8, d: Rm) {
        self.ins(enc(0, 1, 0x90 | cc).b(true), 0, d);
    }

    // ---------------------------------------------------------------- jumps

    pub fn jmp(&mut self, l: Label) {
        self.byte(0xe9);
        self.fixes.push((self.here(), l));
        self.imm32(0);
    }

    pub fn jcc(&mut self, cc: u8, l: Label) {
        self.byte(0x0f);
        self.byte(0x80 | cc);
        self.fixes.push((self.here(), l));
        self.imm32(0);
    }

    pub fn call(&mut self, l: Label) {
        self.byte(0xe8);
        self.fixes.push((self.here(), l));
        self.imm32(0);
    }

    pub fn jmp_rm(&mut self, rm: Rm) {
        self.ins(enc(0, 0, 0xff), 4, rm);
    }

    pub fn call_rm(&mut self, rm: Rm) {
        self.ins(enc(0, 0, 0xff), 2, rm);
    }

    /// `jmp [word]`, with one of the words outside of the code.
    pub fn jmp_word(&mut self, word: u32) {
        self.buf.extend_from_slice(&[0xff, 0x25]);
        self.words.push((self.here(), word));
        self.imm32(0);
    }

    /// A short jump whose end is not known yet; [`Asm::short_end`] gives it.
    pub fn short(&mut self, op: u8) -> u32 {
        self.byte(op);
        self.byte(0);
        self.here()
    }

    pub fn short_end(&mut self, from: u32) {
        let far = self.here() - from;
        assert!(far < 128);
        self.buf[from as usize - 1] = far as u8;
    }

    // ---------------------------------------------------------------- flags

    /// The flags in AX: `lahf; seto al`.
    pub fn flags_to_ax(&mut self) {
        self.byte(0x9f);
        self.setcc(cc::O, Rm::R(RAX));
    }

    /// And back: `add al, 0x7f; sahf`. AX is lost.
    pub fn ax_to_flags(&mut self) {
        self.buf.extend_from_slice(&[0x04, 0x7f, 0x9e]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(f: impl FnOnce(&mut Asm)) -> String {
        let mut a = Asm::default();
        f(&mut a);
        a.close();
        a.buf.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join(" ")
    }

    /// The bytes on the right are those of the manual, put together by hand.
    #[test]
    fn as_the_manual_says() {
        assert_eq!(bytes(|a| a.mov(RAX, 8)), "49 8b c0");
        assert_eq!(bytes(|a| a.load(9, Addr::at(RSP, 0x10))), "4c 8b 4c 24 10");
        assert_eq!(bytes(|a| a.load(RAX, Addr::at(13, 0))), "49 8b 45 00");
        assert_eq!(bytes(|a| a.load(RAX, Addr { base: Some(12), index: Some(15), scale: 3, disp: 0x1000 })), "4b 8b 84 fc 00 10 00 00");
        assert_eq!(bytes(|a| a.load(RAX, Addr { base: None, index: Some(RCX), scale: 2, disp: 4 })), "48 8b 04 8d 04 00 00 00");
        assert_eq!(bytes(|a| a.alu(0, 0, RSI, Rm::R(RAX))), "40 02 f0");
        assert_eq!(bytes(|a| a.alu_imm(7, 3, Rm::R(RDI), -1)), "48 83 ff ff");
        assert_eq!(bytes(|a| a.alu_imm(4, 1, Rm::R(RDI), 0x1234)), "66 81 e7 34 12");
        assert_eq!(bytes(|a| a.mov_imm(10, 5)), "41 ba 05 00 00 00");
        assert_eq!(bytes(|a| a.mov_imm(10, u64::MAX)), "49 c7 c2 ff ff ff ff");
        assert_eq!(bytes(|a| a.vex(1, 2, 0xf7, true, RAX, RCX, Rm::R(RBX))), "c4 e2 f1 f7 c3");
        assert_eq!(bytes(|a| a.ins(enc(0x66, 2, 0x00), 9, Rm::R(1))), "66 44 0f 38 00 c9");
        assert_eq!(
            bytes(|a| {
                let l = a.label();
                a.put(l);
                a.jmp(l)
            }),
            "e9 fb ff ff ff"
        );
    }
}
