// Public: Arm Architecture Reference Manual for A-profile architecture (DDI 0487), C7.2 and J1.3 (SHA1, SHA2, dot product); Intel SDM volume 2 (AESENC and its family, PCLMULQDQ)
//! What helps ciphers and sums: AES and the product of polynomials are those of the node, put in the order of ARM; SHA1, SHA-256 and the products of bytes that are added go by hand.
use crate::Did::{self, *};
use crate::{Arm, rd, rm, rn};
use oxhive_engine_translate::ir::*;
use oxhive_engine_translate::table::field;

const XOR: Vop = Vop(0x66, 1, 0xef);
const LAST: Vop = Vop(0x66, 2, 0xdd);
const ROUND: Vop = Vop(0x66, 2, 0xdc);
const LAST_BACK: Vop = Vop(0x66, 2, 0xdf);
const COLUMNS_BACK: Vop = Vop(0x66, 2, 0xdb);
const PRODUCT: Vop = Vop(0x66, 3, 0x44);

pub fn aes(a: &mut Arm, c: u32) -> Did {
    if !a.ciphers {
        return Unknown;
    }
    let (d, x) = (a.v(rd(c)), a.v(rn(c)));
    let z = a.zeros();
    let v = match field(c, 12, 2) {
        // In ARM the key goes in first; in x86, last.
        0 => {
            let v = a.b.vec(XOR, d, x);
            a.b.vec(LAST, v, z)
        }
        1 => {
            let v = a.b.vec(XOR, d, x);
            a.b.vec(LAST_BACK, v, z)
        }
        // Only the columns: the last round back undoes the rest of a round.
        2 => {
            let v = a.b.vec(LAST_BACK, x, z);
            a.b.vec(ROUND, v, z)
        }
        _ => a.b.vec(COLUMNS_BACK, x, x),
    };
    a.set_v(rd(c), v);
    Next
}

/// `pmull` of 64 bits.
pub fn product(a: &mut Arm, c: u32) -> Did {
    if !a.ciphers {
        return Unknown;
    }
    let (x, y) = (a.v(rn(c)), a.v(rm(c)));
    let v = a.b.vec_n(PRODUCT, x, y, if c >> 30 & 1 != 0 { 0x11 } else { 0 });
    a.set_v(rd(c), v);
    Next
}

type Vector = [u64; 2];
type Four = [u32; 4];

fn four(v: Vector) -> Four {
    [v[0] as u32, (v[0] >> 32) as u32, v[1] as u32, (v[1] >> 32) as u32]
}
fn two(v: Four) -> Vector {
    [v[0] as u64 | (v[1] as u64) << 32, v[2] as u64 | (v[3] as u64) << 32]
}
fn choose(x: u32, y: u32, z: u32) -> u32 {
    (y ^ z) & x ^ z
}
fn majority(x: u32, y: u32, z: u32) -> u32 {
    x & y | (x | y) & z
}
fn turned(v: u32, by: [u32; 3]) -> u32 {
    v.rotate_right(by[0]) ^ v.rotate_right(by[1]) ^ v.rotate_right(by[2])
}
fn small(v: u32, by: [u32; 3]) -> u32 {
    v.rotate_right(by[0]) ^ v.rotate_right(by[1]) ^ v >> by[2]
}

/// The four rounds of SHA-256: the two halves.
fn rounds(mut x: Four, mut y: Four, w: Four) -> (Four, Four) {
    for w in w {
        let t = y[3].wrapping_add(turned(y[0], [6, 11, 25])).wrapping_add(choose(y[0], y[1], y[2])).wrapping_add(w);
        let end = t.wrapping_add(x[3]);
        let first = t.wrapping_add(turned(x[0], [2, 13, 22])).wrapping_add(majority(x[0], x[1], x[2]));
        x = [first, x[0], x[1], x[2]];
        y = [end, y[0], y[1], y[2]];
    }
    (x, y)
}

/// Those that go by hand: `None` if it is not one of them. The registers of the instruction, with the one that is written first.
pub fn by_hand(c: u32, d: Vector, n: Vector, m: Vector) -> Option<Vector> {
    // Products of bytes, by fours; `u` without sign.
    let dot = |m: [u32; 4]| {
        let q = c >> 30 & 1 != 0;
        let (d, n) = (four(d), four(n));
        let of = |v: u32, i: u32| if c >> 29 & 1 != 0 { (v >> (8 * i) & 0xff) as i32 } else { (v >> (8 * i)) as i8 as i32 };
        let mut r = [0; 4];
        for i in 0..if q { 4 } else { 2 } {
            r[i] = (0..4).fold(d[i], |s, k| s.wrapping_add((of(n[i], k) * of(m[i], k)) as u32));
        }
        Some(two(r))
    };
    if c & 0x9fe0_fc00 == 0x0e80_9400 {
        return dot(four(m));
    }
    if c & 0x9fc0_f400 == 0x0f80_e000 {
        // The fifth bit of the register is M, that `rm` has already.
        return dot([four(m)[(c >> 10 & 2 | c >> 21 & 1) as usize]; 4]);
    }
    let (x, s) = (four(d), four(n));
    if c & 0xffff_cc00 == 0x5e28_0800 {
        return Some(match c >> 12 & 3 {
            0 => [s[0].rotate_left(30) as u64, 0],
            1 => {
                let t = [x[0] ^ s[1], x[1] ^ s[2], x[2] ^ s[3], x[3]];
                two([t[0].rotate_left(1), t[1].rotate_left(1), t[2].rotate_left(1), t[3].rotate_left(1) ^ t[0].rotate_left(2)])
            }
            2 => {
                let t = [x[1], x[2], x[3], s[0]];
                two(std::array::from_fn(|i| small(t[i], [7, 18, 3]).wrapping_add(x[i])))
            }
            _ => return None,
        });
    }
    if c & 0xffe0_8c00 != 0x5e00_0000 {
        return None;
    }
    let w = four(m);
    Some(match c >> 12 & 7 {
        op @ 0..=2 => {
            let (mut x, mut y) = (x, s[0]);
            for w in w {
                let t = match op {
                    0 => choose(x[1], x[2], x[3]),
                    1 => x[1] ^ x[2] ^ x[3],
                    _ => majority(x[1], x[2], x[3]),
                };
                let new = y.wrapping_add(x[0].rotate_left(5)).wrapping_add(t).wrapping_add(w);
                y = x[3];
                x = [new, x[0], x[1].rotate_left(30), x[2]];
            }
            two(x)
        }
        3 => [d[1] ^ d[0] ^ m[0], n[0] ^ d[1] ^ m[1]],
        4 => two(rounds(x, s, w).0),
        5 => two(rounds(s, x, w).1),
        6 => {
            let t = [s[1], s[2], s[3], w[0]];
            let mut r = [0; 4];
            for i in 0..4 {
                let from = if i < 2 { w[2 + i] } else { r[i - 2] };
                r[i] = small(from, [17, 19, 10]).wrapping_add(x[i]).wrapping_add(t[i]);
            }
            two(r)
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// "abc", as FIPS 180 gives it, with the instructions in the order that a program uses.
    #[test]
    fn sums_of_abc() {
        let (h, h2, su0, su1) = (0x5e00_4000, 0x5e00_5000, 0x5e28_2800, 0x5e00_6000);
        // The constants: the first 32 bits of the fractions of the cubic roots of the first 64 primes.
        let primes: Vec<u64> = (2..312).filter(|n| (2..*n).all(|d| n % d != 0)).collect();
        assert_eq!(primes.len(), 64);
        let root = |p: u64| {
            // The largest whole r with r^3 <= p * 2^96.
            let (mut lo, mut hi) = (0u128, 1u128 << 36);
            while hi - lo > 1 {
                let r = (lo + hi) / 2;
                // r^3 / 2^96 < p, without going out of 128 bits
                if (r * r) as f64 * r as f64 <= p as f64 * 2f64.powi(96) { lo = r } else { hi = r }
            }
            lo as u32
        };
        assert_eq!(root(2), 0x428a_2f98);
        let k: Vec<u32> = primes.iter().map(|p| root(*p)).collect();
        let first = [0x6a09_e667, 0xbb67_ae85, 0x3c6e_f372, 0xa54f_f53a, 0x510e_527f, 0x9b05_688c, 0x1f83_d9ab, 0x5be0_cd19];
        let (mut abcd, mut efgh) = (two([first[0], first[1], first[2], first[3]]), two([first[4], first[5], first[6], first[7]]));
        let mut w = [two([0x6162_6380, 0, 0, 0]), [0; 2], [0; 2], two([0, 0, 0, 24])];
        for i in 0..16 {
            let t = four(w[0]);
            let wk = two(std::array::from_fn(|j| t[j].wrapping_add(k[4 * i + j])));
            let old = abcd;
            abcd = by_hand(h, abcd, efgh, wk).unwrap();
            efgh = by_hand(h2, efgh, old, wk).unwrap();
            let n = by_hand(su0, w[0], w[1], [0; 2]).unwrap();
            let n = by_hand(su1, n, w[2], w[3]).unwrap();
            w = [w[1], w[2], w[3], n];
        }
        let r: Vec<u32> = four(abcd).into_iter().chain(four(efgh)).zip(first).map(|(a, b)| a.wrapping_add(b)).collect();
        assert_eq!(r, [0xba78_16bf, 0x8f01_cfea, 0x4141_40de, 0x5dae_2223, 0xb003_61a3, 0x9617_7a9c, 0xb410_ff61, 0xf200_15ad]);
    }

    #[test]
    fn products_of_bytes() {
        // udot v0.2s, v1.8b, v2.8b; sdot v0.4s, v1.16b, v2.4b[3]
        assert_eq!(by_hand(0x2e82_9420, [1, 0], [0x0101_0101_ffff_ffff, 0], [0x0403_0201_ffff_ffff, 0]), Some([(1 + 4 * 255 * 255) | 10 << 32, 0]));
        assert_eq!(by_hand(0x4fa2_e820, [0; 2], [0xffff_ffff, 0], [0, 0x0101_0102 << 32]).unwrap()[0], (-5i32) as u32 as u64);
    }
}
