// Public: Intel SDM volume 2, CPUID; AMD64 Architecture Programmer's Manual volume 3, appendix E
//! What is easier to do with a function. Each one gets the state of the processor, that nobody else uses while it runs.
#![allow(unsafe_code)]
use oxhive_engine_translate::state::State;

/// What this processor says that it has: what is translated, and no more.
pub fn answers(leaf: u32, _sub: u32) -> [u32; 4] {
    let text = |t: &[u8; 16], i: usize| u32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
    let name = |t: &[u8; 16]| [text(t, 0), text(t, 4), text(t, 8), text(t, 12)];
    // FPU TSC CX8 SEP CMOV CLFLUSH FXSR SSE SSE2.
    let old = 1 | 1 << 4 | 1 << 8 | 1 << 15;
    match leaf {
        0 => [7, u32::from_le_bytes(*b"Auth"), u32::from_le_bytes(*b"cAMD"), u32::from_le_bytes(*b"enti")],
        // Family 15, model 107. SSE3 SSSE3 CX16 SSE4.1 POPCNT, and that it is inside of something.
        1 => [0x60fb1, 8 << 8, 1 | 1 << 9 | 1 << 13 | 1 << 19 | 1 << 23 | 1 << 31, old | 1 << 19 | 1 << 24 | 1 << 25 | 1 << 26],
        0x8000_0000 => [0x8000_0008, u32::from_le_bytes(*b"Auth"), u32::from_le_bytes(*b"cAMD"), u32::from_le_bytes(*b"enti")],
        // LAHF; SYSCALL NX LM.
        0x8000_0001 => [0x60fb1, 0, 1, old | 1 << 11 | 1 << 20 | 1 << 24 | 1 << 29],
        0x8000_0002 => name(b"Oxhive translate"),
        0x8000_0003 => name(b"d processor\0\0\0\0\0"),
        // 64 KiB of data and of code, 512 KiB of the second level.
        0x8000_0005 => [0x01ff_01ff, 0x01ff_01ff, 0x4002_0140, 0x4002_0140],
        0x8000_0006 => [0, 0x4200_4200, 0x0200_8140, 0],
        0x8000_0008 => [0x3028, 0, 0, 0],
        _ => [0; 4],
    }
}

pub unsafe extern "C" fn cpuid(s: *mut State, _: u64, _: u64, _: u64) -> u64 {
    // SAFETY: the state of the thread that calls.
    let r = unsafe { &mut (*s).regs };
    let a = answers(r[0] as u32, r[1] as u32);
    // EAX, EBX, ECX, EDX, by their numbers.
    for (g, v) in [0, 3, 1, 2].into_iter().zip(a) {
        r[g] = v as u64;
    }
    0
}

/// `fnstsw ax`: the numbers of the x87 are those of the node, and are still there.
pub unsafe extern "C" fn fnstsw(_: *mut State, _: u64, _: u64, _: u64) -> u64 {
    let v: u16;
    // SAFETY: it reads a register of the processor.
    unsafe { std::arch::asm!("fnstsw ax", out("ax") v, options(nomem, nostack)) };
    v as u64
}
