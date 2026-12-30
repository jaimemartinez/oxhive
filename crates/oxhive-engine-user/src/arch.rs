// Spec: docs/engine-specs/linux-arches.md
// Public: System V Application Binary Interface, AMD64 Architecture Processor Supplement; asm/sigcontext.h, asm/ucontext.h, asm/hwcap.h (what the kernel gives to programs)
//! What each architecture has of its own when it asks the kernel for something, begins, or is given a signal.
#![allow(unsafe_code)]
use crate::process::Process;
use crate::signals::{Alt, Coming};
use crate::sys;
use oxhive_engine_cpu_x86::{FS, GS, UPPER, WAY, X86, XMM};
use oxhive_engine_translate::Guest;
use oxhive_engine_translate::state::{State, from_eflags, to_eflags};

/// A register as a debugger or a plugin sees it.
pub struct Register {
    pub name: &'static str,
    pub group: &'static str,
}

/// Many of the same group.
macro_rules! registers {
    ($($group:literal: $($name:literal)*;)*) => { &[$($($crate::arch::Register { name: $name, group: $group }),*),*] };
}
pub(crate) use registers;

pub enum Other {
    /// A signal, with its code.
    Signal(i32, i32),
    On,
    /// The end of the program.
    End(i32),
}

pub trait Arch: Guest + Default {
    const REGISTERS: &'static [Register];
    /// Adds the bytes of one of them, by its place in the list.
    fn register(s: &State, n: usize, to: &mut Vec<u8>);

    /// Its name for a debugger.
    const GDB: &'static str;
    /// The same, from outside. As many bytes as it has.
    fn set_register(s: &mut State, n: usize, v: &[u8]);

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
    /// What the processor calls by a number of its own.
    fn other(p: &'static Process<Self>, s: &mut State) -> Other;
    /// The address of an access that failed because it had to be aligned.
    fn unaligned(_: &State) -> Option<u64> {
        None
    }
    /// How many bytes the address of an instruction has to be a multiple of.
    const ALIGN: u64 = 1;
    /// The permissions of a page that only this architecture has.
    const PAGES: i32 = 0;
    /// A page with one of them has been asked for: whether what was translated is not good any more.
    fn guards() -> bool {
        false
    }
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

/// Of up to eight bytes, the lowest first.
pub fn number(v: &[u8]) -> u64 {
    v.iter().take(8).enumerate().fold(0, |n, (i, b)| n | (*b as u64) << (8 * i))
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

/// Where the upper halves of the vectors are in the state.
const UPPERS: usize = (UPPER - XMM) as usize;
/// What says that the area of floating point goes on, and where it ends.
const GOES_ON: u32 = 0x4650_5853;
const GOES_ON_END: u32 = 0x4650_5845;
/// The area of `xsave` with those halves.
const AREA: u64 = 832;

impl Arch for X64 {
    const REGISTERS: &'static [Register] = registers! {
        "org.gnu.gdb.i386.core": "rax" "rcx" "rdx" "rbx" "rsp" "rbp" "rsi" "rdi" "r8" "r9" "r10" "r11" "r12" "r13" "r14" "r15" "rip" "eflags" "cs" "ss" "ds" "es" "fs" "gs" "st0" "st1" "st2" "st3" "st4" "st5" "st6" "st7" "fctrl" "fstat" "ftag" "fiseg" "fioff" "foseg" "fooff" "fop";
        "org.gnu.gdb.i386.sse": "xmm0" "xmm1" "xmm2" "xmm3" "xmm4" "xmm5" "xmm6" "xmm7" "xmm8" "xmm9" "xmm10" "xmm11" "xmm12" "xmm13" "xmm14" "xmm15" "mxcsr";
        "org.gnu.gdb.i386.linux": "orig_rax";
        "org.gnu.gdb.i386.segments": "fs_base" "gs_base";
    };

    fn register(s: &State, n: usize, to: &mut Vec<u8>) {
        match n {
            0..16 => to.extend(s.regs[n].to_le_bytes()),
            16 => to.extend(s.pc.to_le_bytes()),
            17 => to.extend((to_eflags(s.flags) as u32 | 0x202).to_le_bytes()),
            18 => to.extend(0x33u32.to_le_bytes()),
            19 => to.extend(0x2bu32.to_le_bytes()),
            20..24 => to.extend(0u32.to_le_bytes()),
            24..40 => {
                // They are in the node.
                let f = sys::float_out();
                sys::float_in(f);
                match n {
                    24..32 => to.extend(f[8 + (n - 24) * 4..].iter().flat_map(|w| w.to_le_bytes()).take(10)),
                    32 => to.extend((f[0] & 0xffff).to_le_bytes()),
                    33 => to.extend((f[0] >> 16).to_le_bytes()),
                    34 => to.extend((0..8).filter(|i| f[1] >> i & 1 == 0).fold(0u32, |t, i| t | 3 << (2 * i)).to_le_bytes()),
                    36 => to.extend(f[2].to_le_bytes()),
                    38 => to.extend(f[4].to_le_bytes()),
                    39 => to.extend((f[1] >> 16).to_le_bytes()),
                    _ => to.extend(0u32.to_le_bytes()),
                }
            }
            40..56 => s.vecs[n - 40].iter().for_each(|v| to.extend(v.to_le_bytes())),
            56 => to.extend(s.round.to_le_bytes()),
            57 => to.extend(u64::MAX.to_le_bytes()),
            58 => to.extend(s.regs[FS as usize].to_le_bytes()),
            _ => to.extend(s.regs[GS as usize].to_le_bytes()),
        }
    }

    const GDB: &'static str = "i386:x86-64";

    fn set_register(s: &mut State, n: usize, v: &[u8]) {
        let w = number(v);
        match n {
            0..16 => s.regs[n] = w,
            16 => s.pc = w,
            17 => {
                s.flags = from_eflags(w);
                s.regs[WAY as usize] = if w & 0x400 != 0 { u64::MAX } else { 1 };
            }
            24..34 => {
                let mut f = sys::float_out();
                match n {
                    32 => f[0] = f[0] & !0xffff | w as u32 & 0xffff,
                    33 => f[0] = f[0] & 0xffff | (w as u32) << 16,
                    _ => {
                        let at = 8 + (n - 24) * 4;
                        f[at] = w as u32;
                        f[at + 1] = (w >> 32) as u32;
                        f[at + 2] = number(v.get(8..).unwrap_or_default()) as u32 & 0xffff;
                    }
                }
                sys::float_in(f);
            }
            40..56 => s.vecs[n - 40] = [w, number(v.get(8..).unwrap_or_default())],
            56 => s.round = w as u32 & 0xffff,
            58 => s.regs[FS as usize] = w,
            59 => s.regs[GS as usize] = w,
            _ => {}
        }
    }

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
            // The fault is of what could not be written: the first one, or the second.
            let first = s.regs[7];
            let good = first == 0 || sys::read::<u64>(first).is_some_and(|v| sys::write(first, v));
            let address = if good { s.regs[6] } else { first };
            s.fault = oxhive_engine_translate::state::Fault { signal: libc::SIGSEGV, code: 1, address, write: true };
            s.n = u32::MAX;
            return false;
        }
        s.regs[0] = r as u64;
        s.regs[4] += 8;
        s.pc = back;
        true
    }

    fn other(_: &'static Process<Self>, _: &mut State) -> Other {
        // General protection.
        Other::Signal(libc::SIGSEGV, 0x80)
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
        sp = sp.wrapping_sub(AREA + 4) & !63;
        let float = sp;
        // That of the x87 is in the node.
        let mut f = sys::float_out();
        f[6] = s.round;
        for (i, v) in s.vecs[..16].iter().enumerate() {
            for k in 0..4 {
                f[40 + i * 4 + k] = (v[k / 2] >> (32 * (k % 2))) as u32;
            }
        }
        f[116..121].copy_from_slice(&[GOES_ON, AREA as u32 + 4, 7, 0, AREA as u32]);
        let mut more = [0u64; 40];
        more[0] = 7;
        for (i, v) in s.vecs[UPPERS..UPPERS + 16].iter().enumerate() {
            more[8 + 2 * i..10 + 2 * i].copy_from_slice(v);
        }
        // Return, ucontext (40 + 256 + 8), siginfo (128).
        sp = (sp.wrapping_sub(8 + 304 + 128) & !15).wrapping_sub(8);
        let mut u = [0u64; 38];
        // That the area goes on, and that SS is there.
        u[0] = 7;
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
        if !(sys::write(float, f) && sys::write(float + 512, more) && sys::write(float + AREA, GOES_ON_END) && sys::write(sp, c.back) && sys::write(sp + 8, u) && sys::write(sp + 312, c.info)) {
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
            if f[116] == GOES_ON {
                let more: [u64; 40] = sys::read(u[5 + 23] + 512)?;
                for (i, v) in s.vecs[UPPERS..UPPERS + 16].iter_mut().enumerate() {
                    *v = if more[0] & 4 != 0 { [more[8 + 2 * i], more[9 + 2 * i]] } else { [0; 2] };
                }
            }
        }
        Some(u[37])
    }
}

const _: () = assert!(size_of::<Alt>() == 24);
