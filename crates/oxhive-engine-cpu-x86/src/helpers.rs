// Public: Intel SDM volume 2, CPUID; AMD64 Architecture Programmer's Manual volume 3, appendix E
//! What is easier to do with a function. Each one gets the state of the processor, that nobody else uses while it runs.
#![allow(unsafe_code)]
use oxhive_engine_translate::state::State;

/// What this processor says that it has: what is translated, and no more.
pub fn answers(leaf: u32, sub: u32) -> [u32; 4] {
    let all = ALL.load(std::sync::atomic::Ordering::Relaxed);
    let more = |v: u32| if all { v } else { 0 };
    let text = |t: &[u8; 16], i: usize| u32::from_le_bytes([t[i], t[i + 1], t[i + 2], t[i + 3]]);
    let name = |t: &[u8; 16]| [text(t, 0), text(t, 4), text(t, 8), text(t, 12)];
    // FPU TSC CX8 SEP CMOV MMX CLFLUSH FXSR SSE SSE2.
    let old = 1 | 1 << 4 | 1 << 8 | 1 << 15 | 1 << 23;
    match leaf {
        0 => [0xd, u32::from_le_bytes(*b"Auth"), u32::from_le_bytes(*b"cAMD"), u32::from_le_bytes(*b"enti")],
        // Family 15, model 107. SSE3 PCLMULQDQ SSSE3 CX16 SSE4.1 SSE4.2 MOVBE POPCNT AES, and that it is inside of something. FMA XSAVE OSXSAVE AVX F16C.
        1 => [0x60fb1, 8 << 8, 3 | 1 << 9 | 1 << 13 | 1 << 19 | 1 << 20 | 1 << 22 | 1 << 23 | 1 << 25 | 1 << 31 | more(1 << 12 | 7 << 26 | 1 << 29), old | 1 << 19 | 1 << 24 | 1 << 25 | 1 << 26],
        // BMI1 BMI2 ADX SHA, and AVX2.
        7 if sub == 0 => [0, 1 << 3 | 1 << 8 | 1 << 19 | 1 << 29 | more(1 << 5), 0, 0],
        // The area of `xsave`: 512, 64 and 256 bytes.
        0xd if all => match sub {
            0 => [7, 832, 832, 0],
            1 => [3, 832, 0, 0],
            2 => [256, 576, 0, 0],
            _ => [0; 4],
        },
        0x8000_0000 => [0x8000_0008, u32::from_le_bytes(*b"Auth"), u32::from_le_bytes(*b"cAMD"), u32::from_le_bytes(*b"enti")],
        // LAHF LZCNT 3DNowPrefetch; SYSCALL NX MMXEXT LM 3DNow!.
        0x8000_0001 => [0x60fb1, 0, 1 | 1 << 5 | 1 << 8, old | 1 << 11 | 1 << 20 | 1 << 22 | 1 << 24 | 1 << 29 | 3 << 30],
        0x8000_0002 => name(b"Oxhive translate"),
        0x8000_0003 => name(b"d processor\0\0\0\0\0"),
        // 64 KiB of data and of code, 512 KiB of the second level.
        0x8000_0005 => [0x01ff_01ff, 0x01ff_01ff, 0x4002_0140, 0x4002_0140],
        0x8000_0006 => [0, 0x4200_4200, 0x0200_8140, 0],
        0x8000_0008 => [0x3028, 0, 0, 0],
        _ => [0; 4],
    }
}

/// Those of SHA-1 and SHA-256, by their byte of operation; the lanes go from the lowest.
fn sums(op: u64, a: [u64; 2], b: [u64; 2], k: [u64; 2], n: u64) -> [u64; 2] {
    let four = |v: [u64; 2]| [v[0] as u32, (v[0] >> 32) as u32, v[1] as u32, (v[1] >> 32) as u32];
    let (x, y, k) = (four(a), four(b), four(k));
    let small = |v: u32, r: [u32; 3]| v.rotate_right(r[0]) ^ v.rotate_right(r[1]) ^ v >> r[2];
    let large = |v: u32, r: [u32; 3]| v.rotate_right(r[0]) ^ v.rotate_right(r[1]) ^ v.rotate_right(r[2]);
    let r: [u32; 4] = match op {
        // sha1nexte
        0xc8 => [y[0], y[1], y[2], y[3].wrapping_add(x[3].rotate_left(30))],
        // sha1msg1
        0xc9 => [x[0] ^ y[2], x[1] ^ y[3], x[2] ^ x[0], x[3] ^ x[1]],
        // sha1msg2
        0xca => {
            let w = [3, 2, 1].map(|i: usize| (x[i] ^ y[i - 1]).rotate_left(1));
            [(x[0] ^ w[0]).rotate_left(1), w[2], w[1], w[0]]
        }
        // sha256rnds2
        0xcb => {
            let (mut p, mut q) = ([y[3], y[2], x[3], x[2]], [y[1], y[0], x[1], x[0]]);
            for k in [k[0], k[1]] {
                let e = q[0];
                let t = q[3].wrapping_add(large(e, [6, 11, 25])).wrapping_add(e & q[1] ^ !e & q[2]).wrapping_add(k);
                let new = t.wrapping_add(large(p[0], [2, 13, 22])).wrapping_add(p[0] & p[1] ^ p[0] & p[2] ^ p[1] & p[2]);
                q = [t.wrapping_add(p[3]), q[0], q[1], q[2]];
                p = [new, p[0], p[1], p[2]];
            }
            [q[1], q[0], p[1], p[0]]
        }
        // sha256msg1
        0xcc => {
            let next = [x[1], x[2], x[3], y[0]];
            std::array::from_fn(|i| x[i].wrapping_add(small(next[i], [7, 18, 3])))
        }
        // sha256msg2
        0xcd => {
            let mut r = [0u32; 4];
            for i in 0..4 {
                let from = if i < 2 { y[i + 2] } else { r[i - 2] };
                r[i] = x[i].wrapping_add(small(from, [17, 19, 10]));
            }
            r
        }
        // sha1rnds4
        _ => {
            let [mut e, mut p] = [0, x[3]];
            let (mut q, mut r, mut s) = (x[2], x[1], x[0]);
            for i in 0..4 {
                let (f, k) = match n & 3 {
                    0 => (q & r ^ !q & s, 0x5a82_7999),
                    1 => (q ^ r ^ s, 0x6ed9_eba1),
                    2 => (q & r ^ q & s ^ r & s, 0x8f1b_bcdc),
                    _ => (q ^ r ^ s, 0xca62_c1d6u32),
                };
                // The first one has E in its number already.
                let new = f.wrapping_add(p.rotate_left(5)).wrapping_add(y[3 - i]).wrapping_add(e).wrapping_add(k);
                (e, s, r, q, p) = (s, r, q.rotate_left(30), p, new);
            }
            [s, r, q, p]
        }
    };
    [r[0] as u64 | (r[1] as u64) << 32, r[2] as u64 | (r[3] as u64) << 32]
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

/// The table of segments that Linux gives to a program of 64 bits: what `lar` and `lsl` say of each one.
fn table(n: u64) -> Option<(u32, u32)> {
    match n & 0xffff & !3 {
        0x20 => Some((0x00cf_fb00, u32::MAX)),
        0x28 => Some((0x00cf_f300, u32::MAX)),
        0x30 => Some((0x00af_fb00, u32::MAX)),
        _ => None,
    }
}

/// Of a segment: 0, its rights; 1, its limit; 2, whether it can be read; 3, whether it can be written. 0 if there is none.
pub unsafe extern "C" fn about(_: *mut State, n: u64, what: u64, _: u64) -> u64 {
    let Some((rights, limit)) = table(n) else { return 0 };
    match what {
        0 => rights as u64,
        1 => limit as u64,
        2 => 1,
        _ => (rights >> 11 & 1 == 0) as u64,
    }
}

/// Whether a program may put this number in a segment of data, or in that of the stack.
pub unsafe extern "C" fn segment(_: *mut State, n: u64, stack: u64, _: u64) -> u64 {
    (if stack != 0 { n == 0x2b } else { n & !3 == 0 || table(n).is_some() }) as u64
}

/// A place that is of nobody, for what a mask says that is not to be read nor written.
pub fn nowhere() -> u64 {
    static NOWHERE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NOWHERE.as_ptr() as u64
}

/// `pext`: the bits of `v` where `mask` has ones, together.
pub unsafe extern "C" fn pull(_: *mut State, v: u64, mask: u64, _: u64) -> u64 {
    let (mut r, mut m, mut k) = (0, mask, 0);
    while m != 0 {
        r |= (v >> m.trailing_zeros() & 1) << k;
        m &= m - 1;
        k += 1;
    }
    r
}

/// `pdep`: the other way.
pub unsafe extern "C" fn spread(_: *mut State, v: u64, mask: u64, _: u64) -> u64 {
    let (mut r, mut m, mut k) = (0, mask, 0);
    while m != 0 {
        r |= (v >> k & 1) << m.trailing_zeros();
        m &= m - 1;
        k += 1;
    }
    r
}

/// `bextr`: so many bits from one on.
pub unsafe extern "C" fn part(_: *mut State, v: u64, how: u64, _: u64) -> u64 {
    let (from, many) = ((how & 0xff) as u32, (how >> 8 & 0xff) as u32);
    let v = v.checked_shr(from).unwrap_or(0);
    if many < 64 { v & ((1 << many) - 1) } else { v }
}

/// The operations of vectors that the node may not have, element by element: the operands are in `HAND`, and so is what it gives.
pub unsafe extern "C" fn vector(s: *mut State, op: u64, n: u64, long: u64) -> u64 {
    // SAFETY: the state of the thread that calls.
    let v = unsafe { &mut (*s).vecs };
    let from = (crate::avx::HAND - crate::XMM) as usize;
    let get = |k: usize| -> [u64; 4] { [v[from + 2 * k][0], v[from + 2 * k][1], v[from + 2 * k + 1][0], v[from + 2 * k + 1][1]] };
    let (a, b, c) = (get(0), get(1), get(2));
    let half = |x: &[u64; 4], i: usize| (x[i / 2] >> (i % 2 * 32)) as u32;
    let mut r = [0u64; 4];
    let put = |r: &mut [u64; 4], i: usize, w: u32| r[i / 2] |= (w as u64) << (i % 2 * 32);
    let wide = n & 1 != 0;
    // SAFETY: the state of the thread that calls.
    let round = unsafe { (*s).round };
    match op {
        0x20c => (0..8).for_each(|i| put(&mut r, i, half(&a, i / 4 * 4 + (half(&b, i) & 3) as usize))),
        0x20d => (0..4).for_each(|i| r[i] = a[i / 2 * 2 + (b[i] >> 1 & 1) as usize]),
        0x216 | 0x236 => (0..8).for_each(|i| put(&mut r, i, half(&b, (half(&a, i) & 7) as usize))),
        0x245 if wide => (0..4).for_each(|i| r[i] = if b[i] < 64 { a[i] >> b[i] } else { 0 }),
        0x247 if wide => (0..4).for_each(|i| r[i] = if b[i] < 64 { a[i] << b[i] } else { 0 }),
        0x245 => (0..8).for_each(|i| put(&mut r, i, half(&a, i).checked_shr(half(&b, i)).unwrap_or(0))),
        0x246 => (0..8).for_each(|i| put(&mut r, i, ((half(&a, i) as i32) >> half(&b, i).min(31)) as u32)),
        0x247 => (0..8).for_each(|i| put(&mut r, i, half(&a, i).checked_shl(half(&b, i)).unwrap_or(0))),
        0x213 => (0..8).for_each(|i| put(&mut r, i, from_half((b[i / 4] >> (i % 4 * 16)) as u16))),
        0x11d => {
            let way = if n & 4 != 0 { round >> 13 & 3 } else { n as u32 & 3 };
            (0..if long != 0 { 8 } else { 4 }).for_each(|i| r[i / 4] |= (to_half(half(&a, i), way) as u64) << (i % 4 * 16));
        }
        // Products and sums with one rounding.
        0x306..=0x30f => {
            let k = op & 15;
            let signs = |i: usize| match k {
                6 => (false, i & 1 == 0),
                7 => (false, i & 1 != 0),
                _ => (k >= 12, matches!(k, 10 | 11 | 14 | 15)),
            };
            if wide {
                for i in 0..4 {
                    let (p, q) = signs(i);
                    let (x, y, z) = (f64::from_bits(a[i] ^ (p as u64) << 63), f64::from_bits(b[i]), f64::from_bits(c[i] ^ (q as u64) << 63));
                    r[i] = x.mul_add(y, z).to_bits();
                }
            } else {
                for i in 0..8 {
                    let (p, q) = signs(i);
                    let (x, y, z) = (f32::from_bits(half(&a, i) ^ (p as u32) << 31), f32::from_bits(half(&b, i)), f32::from_bits(half(&c, i) ^ (q as u32) << 31));
                    put(&mut r, i, x.mul_add(y, z).to_bits());
                }
            }
        }
        _ => {}
    }
    v[from + 6] = [r[0], r[1]];
    v[from + 7] = [r[2], r[3]];
    0
}

/// From 16 to 32 bits, that is always exact.
fn from_half(h: u16) -> u32 {
    let (sign, e, m) = ((h as u32 & 0x8000) << 16, h >> 10 & 31, h as u32 & 0x3ff);
    sign | match (e, m) {
        (0, 0) => 0,
        (0, _) => (m as f32 * f32::from_bits(0x3380_0000)).to_bits(),
        (31, 0) => 0x7f80_0000,
        (31, _) => 0x7fc0_0000 | m << 13,
        _ => (e as u32 + 112) << 23 | m << 13,
    }
}

/// From 32 to 16 bits: to the nearest, down, up or towards zero, by the number of MXCSR.
fn to_half(v: u32, way: u32) -> u16 {
    let (sign, e, m) = ((v >> 16 & 0x8000) as u16, (v >> 23 & 0xff) as i32, v & 0x7f_ffff);
    if e == 255 {
        return sign | 0x7c00 | if m != 0 { 0x200 | (m >> 13) as u16 } else { 0 };
    }
    // Its value is `whole * 2^(shift)` steps of the least one that has this size.
    let whole = if e == 0 { m } else { m | 0x80_0000 };
    let step = (e.max(1) - 113).max(0);
    let drop = 13 + (113 - e.max(1)).max(0) as u32;
    let (kept, rest, middle) = if drop > 31 { (0, (whole != 0) as u32, 2) } else { (whole >> drop, whole & ((1 << drop) - 1), 1 << (drop - 1)) };
    let up = match way {
        0 => rest > middle || rest == middle && kept & 1 != 0,
        1 => rest != 0 && sign != 0,
        2 => rest != 0 && sign == 0,
        _ => false,
    };
    // Beyond the largest, rounding decides whether it is that one or the infinite.
    let r = ((step as u32) << 10) + kept + up as u32;
    if r >= 0x7c00 || step >= 31 {
        let largest = way == 3 || way == 1 && sign == 0 || way == 2 && sign != 0;
        return sign | if largest { 0x7bff } else { 0x7c00 };
    }
    sign | r as u16
}

/// Whether AVX and what goes with it is said to be there: it is translated always.
static ALL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
pub fn say_all() {
    ALL.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// What a register of MMX has.
pub unsafe extern "C" fn mmx_out(_: *mut State, n: u64, _: u64, _: u64) -> u64 {
    let v: u64;
    // SAFETY: the registers of the x87 are those of the guest, and no code of ours uses them.
    unsafe {
        match n {
            0 => std::arch::asm!("movq {}, mm0", out(reg) v, options(nomem, nostack, preserves_flags)),
            1 => std::arch::asm!("movq {}, mm1", out(reg) v, options(nomem, nostack, preserves_flags)),
            2 => std::arch::asm!("movq {}, mm2", out(reg) v, options(nomem, nostack, preserves_flags)),
            3 => std::arch::asm!("movq {}, mm3", out(reg) v, options(nomem, nostack, preserves_flags)),
            4 => std::arch::asm!("movq {}, mm4", out(reg) v, options(nomem, nostack, preserves_flags)),
            5 => std::arch::asm!("movq {}, mm5", out(reg) v, options(nomem, nostack, preserves_flags)),
            6 => std::arch::asm!("movq {}, mm6", out(reg) v, options(nomem, nostack, preserves_flags)),
            _ => std::arch::asm!("movq {}, mm7", out(reg) v, options(nomem, nostack, preserves_flags)),
        }
    }
    v
}

pub unsafe extern "C" fn mmx_in(_: *mut State, n: u64, v: u64, _: u64) -> u64 {
    // SAFETY: as above.
    unsafe {
        match n {
            0 => std::arch::asm!("movq mm0, {}", in(reg) v, options(nomem, nostack)),
            1 => std::arch::asm!("movq mm1, {}", in(reg) v, options(nomem, nostack)),
            2 => std::arch::asm!("movq mm2, {}", in(reg) v, options(nomem, nostack)),
            3 => std::arch::asm!("movq mm3, {}", in(reg) v, options(nomem, nostack)),
            4 => std::arch::asm!("movq mm4, {}", in(reg) v, options(nomem, nostack)),
            5 => std::arch::asm!("movq mm5, {}", in(reg) v, options(nomem, nostack)),
            6 => std::arch::asm!("movq mm6, {}", in(reg) v, options(nomem, nostack)),
            _ => std::arch::asm!("movq mm7, {}", in(reg) v, options(nomem, nostack)),
        }
    }
    0
}

pub unsafe extern "C" fn sum(_: *mut State, a: u64, v: u64, size: u64) -> u64 {
    let mut a = a as u32 as u64;
    // SAFETY: only registers; the engine does not begin without SSE4.2.
    unsafe {
        match size {
            0 => std::arch::asm!("crc32 {0:e}, {1:l}", inout(reg) a, in(reg) v, options(nomem, nostack, preserves_flags)),
            1 => std::arch::asm!("crc32 {0:e}, {1:x}", inout(reg) a, in(reg) v, options(nomem, nostack, preserves_flags)),
            2 => std::arch::asm!("crc32 {0:e}, {1:e}", inout(reg) a, in(reg) v, options(nomem, nostack, preserves_flags)),
            _ => std::arch::asm!("crc32 {0:r}, {1:r}", inout(reg) a, in(reg) v, options(nomem, nostack, preserves_flags)),
        }
    }
    a as u32 as u64
}

pub fn is_3d(op: u8) -> bool {
    matches!(op, 0x0c | 0x0d | 0x1c | 0x1d | 0x8a | 0x8e | 0x90 | 0x94 | 0x96 | 0x97 | 0x9a | 0x9e | 0xa0 | 0xa4 | 0xa6 | 0xa7 | 0xaa | 0xae | 0xb0 | 0xb4 | 0xb6 | 0xb7 | 0xbb | 0xbf)
}

/// 3DNow!: two numbers of 32 bits in each operand. What is nearly the inverse in the processor is exact here, so its two steps more only give it again.
pub unsafe extern "C" fn three_d(_: *mut State, op: u64, a: u64, b: u64) -> u64 {
    let of = |v: u64| [f32::from_bits(v as u32), f32::from_bits((v >> 32) as u32)];
    let words = |v: u64| [v as u32, (v >> 32) as u32];
    let join = |l: u32, h: u32| l as u64 | (h as u64) << 32;
    let ([a0, a1], [b0, b1]) = (of(a), of(b));
    let two = |f: fn(f32, f32) -> f32| join(f(a0, b0).to_bits(), f(a1, b1).to_bits());
    let is = |f: fn(&f32, &f32) -> bool| join(if f(&a0, &b0) { !0 } else { 0 }, if f(&a1, &b1) { !0 } else { 0 });
    let small = |v: f32| v.clamp(-32768.0, 32767.0) as i32 as u32;
    let same = |v: f32| join(v.to_bits(), v.to_bits());
    match op {
        0x0c => join((words(b)[0] as i16 as f32).to_bits(), (words(b)[1] as i16 as f32).to_bits()),
        0x0d => join((words(b)[0] as i32 as f32).to_bits(), (words(b)[1] as i32 as f32).to_bits()),
        0x1c => join(small(b0), small(b1)),
        0x1d => join(b0 as i32 as u32, b1 as i32 as u32),
        0x8a => join((a0 - a1).to_bits(), (b0 - b1).to_bits()),
        0x8e => join((a0 - a1).to_bits(), (b0 + b1).to_bits()),
        0xae => join((a0 + a1).to_bits(), (b0 + b1).to_bits()),
        0x90 => is(f32::ge),
        0xa0 => is(f32::gt),
        0xb0 => is(f32::eq),
        0x94 => two(|a, b| if b < a { b } else { a }),
        0xa4 => two(|a, b| if b > a { b } else { a }),
        0x96 => same(1.0 / b0),
        0x97 => same((1.0 / b0.abs().sqrt()).copysign(b0)),
        0x9a => two(|a, b| a - b),
        0xaa => two(|a, b| b - a),
        0x9e => two(|a, b| a + b),
        0xb4 => two(|a, b| a * b),
        0xa6 | 0xa7 | 0xb6 => b,
        0xb7 => (0..4).fold(0, |r, i| r | (((((a >> (16 * i)) as i16 as i32 * (b >> (16 * i)) as i16 as i32 + 0x8000) >> 16) as u16 as u64) << (16 * i))),
        0xbb => b.rotate_left(32),
        _ => (0..8).fold(0, |r, i| r | ((((a >> (8 * i) & 0xff) + (b >> (8 * i) & 0xff) + 1) >> 1) << (8 * i))),
    }
}

/// `pcmpestrm` and its three kin. The number of the element, and the flags above; or the mask in `HAND`. `how`: the number of the instruction, its operation, and whether the lengths are of 64 bits.
pub unsafe extern "C" fn texts(s: *mut State, how: u64, la: u64, lb: u64) -> u64 {
    // SAFETY: the state of the thread that calls.
    let v = unsafe { &mut (*s).vecs };
    let at = (crate::avx::HAND - crate::XMM) as usize;
    let (n, op, wide) = (how as u8, how >> 8 & 0xff, how >> 16 != 0);
    let many = if n & 1 != 0 { 8usize } else { 16 };
    let item = |x: [u64; 2], i: usize| -> i32 {
        let bits = 128 / many;
        let w = x[i * bits / 64] >> (i * bits % 64);
        match n & 3 {
            0 => w as u8 as i32,
            1 => w as u16 as i32,
            2 => w as i8 as i32,
            _ => w as i16 as i32,
        }
    };
    let long = |x: [u64; 2], l: u64| -> usize {
        if op >= 0x62 {
            (0..many).find(|i| item(x, *i) == 0).unwrap_or(many)
        } else {
            let l = if wide { (l as i64).unsigned_abs() } else { (l as i32).unsigned_abs() as u64 };
            l.min(many as u64) as usize
        }
    };
    let (a, b) = (v[at], v[at + 1]);
    let (la, lb) = (long(a, la), long(b, lb));
    let mut r = 0u32;
    for j in 0..many {
        let yes = match n >> 2 & 3 {
            0 => j < lb && (0..la).any(|i| item(a, i) == item(b, j)),
            1 => j < lb && (0..la / 2).any(|i| (item(a, 2 * i)..=item(a, 2 * i + 1)).contains(&item(b, j))),
            2 => (j < la) == (j < lb) && (j >= la || item(a, j) == item(b, j)),
            _ => (0..la.min(many - j)).all(|i| j + i < lb && item(a, i) == item(b, j + i)),
        };
        r |= (yes as u32) << j;
    }
    match n >> 4 & 3 {
        1 => r ^= (1 << many) - 1,
        3 => r ^= (1u32 << lb) - 1,
        _ => {}
    }
    // S Z C from the bit 8 on, and O.
    let f = 0x200 | ((la < many) as u64) << 15 | ((lb < many) as u64) << 14 | ((r != 0) as u64) << 8 | (r & 1) as u64;
    if op & 1 != 0 {
        let i = if r == 0 { many as u32 } else if n & 0x40 != 0 { 31 - r.leading_zeros() } else { r.trailing_zeros() };
        return i as u64 | f << 32;
    }
    v[at] = if n & 0x40 == 0 {
        [r as u64, 0]
    } else {
        let bits = 128 / many;
        let mut m = [0u64; 2];
        (0..many).filter(|i| r >> i & 1 != 0).for_each(|i| m[i * bits / 64] |= ((1 << bits) - 1) << (i * bits % 64));
        m
    };
    f << 32
}

/// By two in the field of AES.
const fn double(v: u8) -> u8 {
    v << 1 ^ if v & 0x80 != 0 { 0x1b } else { 0 }
}
const fn times(mut a: u8, mut b: u8) -> u8 {
    let mut r = 0;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        a = double(a);
        b >>= 1;
    }
    r
}
/// The table of substitutions, and the opposite.
const fn tables() -> [[u8; 256]; 2] {
    let mut t = [[0; 256]; 2];
    // 3 goes through all the numbers but 0, and its inverse, 0xf6, through their inverses.
    let (mut p, mut q) = (1u8, 1u8);
    let mut i = 0;
    while i < 256 {
        let s = if i == 255 { 0x63 } else { q ^ q.rotate_left(1) ^ q.rotate_left(2) ^ q.rotate_left(3) ^ q.rotate_left(4) ^ 0x63 };
        let of = if i == 255 { 0 } else { p };
        t[0][of as usize] = s;
        t[1][s as usize] = of;
        p = times(p, 3);
        q = times(q, 0xf6);
        i += 1;
    }
    t
}
static BOXES: [[u8; 256]; 2] = tables();

fn columns(s: [u8; 16], by: [u8; 4]) -> [u8; 16] {
    std::array::from_fn(|i| (0..4).fold(0, |r, k| r ^ times(s[i / 4 * 4 + k], by[(k + 4 - i % 4) % 4])))
}

/// AES by its instructions, and `pclmulqdq`.
pub unsafe extern "C" fn cipher(s: *mut State, op: u64, n: u64, _: u64) -> u64 {
    // SAFETY: the state of the thread that calls.
    let v = unsafe { &mut (*s).vecs };
    let at = (crate::avx::HAND - crate::XMM) as usize;
    let (a, b) = (v[at], v[at + 1]);
    let bytes = |x: [u64; 2]| ((x[1] as u128) << 64 | x[0] as u128).to_le_bytes();
    let (text, key) = (bytes(a), bytes(b));
    let r: [u8; 16] = match op {
        0x144 => {
            let (x, y) = (a[n as usize & 1], b[n as usize >> 4 & 1]);
            let r = (0..64).filter(|i| y >> i & 1 != 0).fold(0u128, |r, i| r ^ (x as u128) << i);
            v[at] = [r as u64, (r >> 64) as u64];
            return 0;
        }
        0xc8..=0xcd | 0x1cc => {
            v[at] = sums(op, a, b, v[at + 2], n);
            return 0;
        }
        0xdb => columns(key, [14, 11, 13, 9]),
        // aeskeygenassist
        0x1df => {
            let sub = |i: usize| BOXES[0][key[i] as usize];
            let mut r = [0; 16];
            for (k, from) in [4, 12].into_iter().enumerate() {
                for i in 0..4 {
                    r[8 * k + i] = sub(from + i);
                    r[8 * k + 4 + i] = sub(from + (i + 1) % 4);
                }
                r[8 * k + 4] ^= n as u8;
            }
            r
        }
        _ => {
            let back = op >= 0xde;
            let mut t: [u8; 16] = std::array::from_fn(|i| {
                let from = if back { (i + 16 - 4 * (i % 4)) % 16 } else { (i + 4 * (i % 4)) % 16 };
                BOXES[back as usize][text[from] as usize]
            });
            if op & 1 == 0 {
                t = columns(t, if back { [14, 11, 13, 9] } else { [2, 3, 1, 1] });
            }
            std::array::from_fn(|i| t[i] ^ key[i])
        }
    };
    let r = u128::from_le_bytes(r);
    v[at] = [r as u64, (r >> 64) as u64];
    0
}

/// The x87 of an area of `xrstor`: what it has, or what there is at the beginning.
pub unsafe extern "C" fn x87_in(_: *mut State, at: u64, asked: u64, has: u64) -> u64 {
    #[repr(align(16))]
    struct Area([u32; 128]);
    if asked & 1 == 0 {
        return 0;
    }
    let mut f = Area([0; 128]);
    // SAFETY: the memory of the guest was read by it right before. The rest is a structure of ours, and what it changes is said.
    unsafe {
        if has & 1 != 0 {
            std::ptr::copy_nonoverlapping(at as *const u8, f.0.as_mut_ptr().cast(), 160);
        } else {
            f.0[0] = 0x37f;
        }
        f.0[6] = 0x1f80;
        f.0[7] = 0xffff;
        std::arch::asm!("fxrstor64 [{}]", in(reg) &f, out("xmm0") _, out("xmm1") _, out("xmm2") _, out("xmm3") _, out("xmm4") _, out("xmm5") _, out("xmm6") _, out("xmm7") _, out("xmm8") _, out("xmm9") _, out("xmm10") _, out("xmm11") _, out("xmm12") _, out("xmm13") _, out("xmm14") _, out("xmm15") _, options(nostack));
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves() {
        for h in 0..=u16::MAX {
            let nan = h & 0x7c00 == 0x7c00 && h & 0x3ff != 0;
            for way in 0..4 {
                assert_eq!(to_half(from_half(h), way), if nan { h | 0x200 } else { h }, "{h:x}");
            }
        }
        let of = |v: f32, way| to_half(v.to_bits(), way);
        assert_eq!((of(65519.0, 0), of(65520.0, 0), of(1e9, 3), of(1e9, 1), of(-1e9, 1)), (0x7bff, 0x7c00, 0x7bff, 0x7bff, 0xfc00));
        assert_eq!((of(1.0 + 1.0 / 2048.0, 0), of(1.0 + 3.0 / 2048.0, 0), of(1.0001, 2), of(1e-20, 2), of(1e-20, 0)), (0x3c00, 0x3c02, 0x3c01, 1, 0));
    }

    #[test]
    fn bits() {
        // SAFETY: they do not look at the state.
        unsafe {
            let no = std::ptr::null_mut();
            assert_eq!(pull(no, 0xabcd, 0xf0f0, 0), 0xac);
            assert_eq!(spread(no, 0xac, 0xf0f0, 0), 0xa0c0);
            assert_eq!(part(no, 0xabcd, 0x804, 0), 0xbc);
        }
    }
}
