// Spec: docs/engine-specs/linux-arches.md
// Public: System V Application Binary Interface, AMD64 Architecture Processor Supplement; asm/sigcontext.h, asm/ucontext.h, asm/hwcap.h (what the kernel gives to programs)
//! What each architecture has of its own when it asks the kernel for something, begins, or is given a signal.
#![allow(unsafe_code)]
use crate::signals::{Alt, Coming};
use crate::sys;
use oxhive_engine_cpu_x86::{FS, GS, WAY, X86};
use oxhive_engine_translate::Guest;
use oxhive_engine_translate::state::{State, from_eflags, to_eflags};

pub trait Arch: Guest + Default {
    const NAME: &'static str;
    /// Of the ELF.
    const MACHINE: u16;
    /// The oldest kernel that its C library takes.
    const LEAST: (u32, u32, u32);
    /// The register with the stack.
    const STACK: u8;
    /// How long the instruction that calls the kernel is.
    const CALL: u64;

    const PLATFORM: &'static str;
    /// Its numbers and structures are those that the kernel gives to the new architectures.
    const GENERIC: bool;

    fn has() -> [u64; 2];
    /// An address without code that is something for the kernel. Whether it was.
    fn special(_: &mut State) -> bool {
        false
    }
    /// The instructions that come back from a signal, if the program does not give its own.
    const BACK: &'static [u32] = &[];
    /// The code of `SIGILL` for an instruction that there is not.
    const UNKNOWN: i32 = 2;
    /// The code and the address of a stop.
    fn stop(_: &State) -> (i32, u64) {
        (0x80, 0)
    }
    /// The signal of what the processor calls by a number of its own.
    fn other(s: &mut State) -> (i32, i32);
    fn begin(_: &mut State) {}
    fn asked(s: &State) -> (i64, [u64; 6]);
    /// The number of the node for that of the guest.
    fn number(n: i64) -> Option<i64>;
    fn answer(s: &mut State, v: i64);
    fn thread_pointer(s: &mut State, v: u64);
    /// Those that only this one has.
    fn own_call(_: &mut State, _n: i64, _args: &[u64; 6]) -> Option<i64> {
        None
    }
    /// Leaves in the stack what the function needs, and the registers for it to begin. `false`: it does not fit.
    fn enter(s: &mut State, c: &Coming) -> bool;
    /// Puts back what `enter` left, and gives the mask of signals.
    fn leave(s: &mut State) -> Option<u64>;
}

#[derive(Default)]
pub struct X64(X86);

impl Guest for X64 {
    const HOMES: oxhive_engine_translate::Homes = X86::HOMES;
    fn one(&self, b: &mut oxhive_engine_translate::ir::Build, pc: u64, code: &[u8]) -> oxhive_engine_translate::Step {
        self.0.one(b, pc, code)
    }
}

/// The places of the registers in `struct sigcontext`, by their number.
const X64_PLACES: [u64; 16] = [13, 14, 12, 11, 15, 10, 9, 8, 0, 1, 2, 3, 4, 5, 6, 7];

impl Arch for X64 {
    const NAME: &'static str = "x86_64";
    const MACHINE: u16 = 62;
    const LEAST: (u32, u32, u32) = (3, 2, 0);
    const STACK: u8 = 4;
    const CALL: u64 = 2;
    const PLATFORM: &'static str = "x86_64";
    const GENERIC: bool = false;

    fn has() -> [u64; 2] {
        [oxhive_engine_cpu_x86::answers(1, 0)[3] as u64, 0]
    }

    fn begin(s: &mut State) {
        s.regs[WAY as usize] = 1;
    }

    fn special(s: &mut State) -> bool {
        // The page of old calls: as functions, with what they give in RAX.
        let n = match s.pc {
            0xffff_ffff_ff60_0000 => libc::SYS_gettimeofday,
            0xffff_ffff_ff60_0400 => libc::SYS_time,
            0xffff_ffff_ff60_0800 => libc::SYS_getcpu,
            _ => return false,
        };
        let Some(back) = sys::read::<u64>(s.regs[4]) else { return false };
        // SAFETY: they write only where the guest says, and the kernel looks at it.
        let r = unsafe { sys::quick(n, [s.regs[7], s.regs[6], 0, 0, 0, 0]) };
        if r == -(libc::EFAULT as i64) {
            return false;
        }
        s.regs[0] = r as u64;
        s.regs[4] += 8;
        s.pc = back;
        true
    }

    fn other(_: &mut State) -> (i32, i32) {
        // General protection.
        (libc::SIGSEGV, 0x80)
    }

    fn asked(s: &State) -> (i64, [u64; 6]) {
        let r = &s.regs;
        (r[0] as i64, [r[7], r[6], r[2], r[10], r[8], r[9]])
    }

    fn number(n: i64) -> Option<i64> {
        (0..=462).contains(&n).then_some(n)
    }

    fn answer(s: &mut State, v: i64) {
        s.regs[0] = v as u64;
    }

    fn thread_pointer(s: &mut State, v: u64) {
        s.regs[FS as usize] = v;
    }

    fn own_call(s: &mut State, n: i64, args: &[u64; 6]) -> Option<i64> {
        (n == libc::SYS_arch_prctl).then(|| {
            let bad = -(libc::EFAULT as i64);
            match args[0] {
                0x1001 => s.regs[GS as usize] = args[1],
                0x1002 => s.regs[FS as usize] = args[1],
                0x1003 if !sys::write(args[1], s.regs[FS as usize]) => return bad,
                0x1004 if !sys::write(args[1], s.regs[GS as usize]) => return bad,
                0x1003 | 0x1004 => {}
                _ => return -(libc::EINVAL as i64),
            }
            0
        })
    }

    fn enter(s: &mut State, c: &Coming) -> bool {
        // The way back is compulsory here.
        if c.back == 0 {
            return false;
        }
        let mut sp = c.stack.unwrap_or(s.regs[4].wrapping_sub(128));
        sp = sp.wrapping_sub(512) & !63;
        let float = sp;
        // That of the x87 is in the node.
        let mut f = sys::float_out();
        f[6] = s.round;
        for (i, v) in s.vecs[..16].iter().enumerate() {
            for k in 0..4 {
                f[40 + i * 4 + k] = (v[k / 2] >> (32 * (k % 2))) as u32;
            }
        }
        // Return, ucontext (40 + 256 + 8), siginfo (128).
        sp = (sp.wrapping_sub(8 + 304 + 128) & !15).wrapping_sub(8);
        let mut u = [0u64; 38];
        u[2] = c.alt.at;
        u[3] = c.alt.flags as u64;
        u[4] = c.alt.size;
        for (g, p) in X64_PLACES.iter().enumerate() {
            u[5 + *p as usize] = s.regs[g];
        }
        u[5 + 16] = s.pc;
        u[5 + 17] = to_eflags(s.flags) | 0x202 | s.regs[WAY as usize] & 0x400;
        u[5 + 18] = 0x33 | 0x2b << 48;
        u[5 + 19] = c.error;
        u[5 + 20] = c.trap;
        u[5 + 21] = c.mask;
        u[5 + 22] = c.address;
        u[5 + 23] = float;
        u[37] = c.mask;
        if !(sys::write(float, f) && sys::write(sp, c.back) && sys::write(sp + 8, u) && sys::write(sp + 312, c.info)) {
            return false;
        }
        s.regs[7] = c.number as u64;
        s.regs[6] = sp + 312;
        s.regs[2] = sp + 8;
        s.regs[0] = 0;
        s.regs[4] = sp;
        s.regs[WAY as usize] = 1;
        s.flags = 0x200;
        s.pc = c.function;
        true
    }

    fn leave(s: &mut State) -> Option<u64> {
        // `ret` took the way back out.
        let u: [u64; 38] = sys::read(s.regs[4])?;
        for (g, p) in X64_PLACES.iter().enumerate() {
            s.regs[g] = u[5 + *p as usize];
        }
        s.pc = u[5 + 16];
        s.flags = from_eflags(u[5 + 17]);
        s.regs[WAY as usize] = if u[5 + 17] & 0x400 != 0 { u64::MAX } else { 1 };
        if u[5 + 23] != 0 {
            let f: [u32; 128] = sys::read(u[5 + 23])?;
            sys::float_in(f);
            s.round = f[6] & 0xffff;
            for (i, v) in s.vecs[..16].iter_mut().enumerate() {
                let w = &f[40 + i * 4..];
                *v = [w[0] as u64 | (w[1] as u64) << 32, w[2] as u64 | (w[3] as u64) << 32];
            }
        }
        Some(u[37])
    }
}

const _: () = assert!(size_of::<Alt>() == 24);
