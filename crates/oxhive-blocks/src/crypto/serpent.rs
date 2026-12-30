// Public: "Serpent: A Proposal for the Advanced Encryption Standard", R. Anderson, E. Biham, L. Knudsen; "Speeding Up Serpent", D. A. Osvik
// The circuits of the S-boxes, `e0` to `d7`, are those of the crate serpent 0.6.0:
// Copyright (c) 2019-2024 The RustCrypto Project Developers
// Copyright (c) 2019 Jonathan Serra
// Under the MIT licence or Apache-2.0, as whoever uses it chooses. The whole notice is in NOTICES.md.
//! Serpent with four or eight blocks at once, one in each lane of a vector. The library does them one by one, and is the judge in the tests. There are no
//! tables: the time that it takes depends neither on the key nor on the data.

use cipher::array::Array;
#[cfg(target_arch = "x86_64")]
use cipher::consts::U8;
use cipher::consts::{U4, U16, U32};
use cipher::{Block, BlockCipherDecBackend, BlockCipherDecClosure, BlockCipherDecrypt, BlockCipherEncBackend, BlockCipherEncClosure, BlockCipherEncrypt};
use cipher::{BlockSizeUser, InOut, InvalidLength, KeyInit, KeySizeUser, ParBlocks, ParBlocksSizeUser};
use std::ops::{BitAnd, BitOr, BitXor, Not};
use zeroize::Zeroize;

/// A word of one block, or the same word of several.
trait Word: Copy + BitAnd<Output = Self> + BitOr<Output = Self> + BitXor<Output = Self> + Not<Output = Self> {
    fn all(word: u32) -> Self;
    fn shifted<const LEFT: i32>(self) -> Self;
    /// `BACK` is what is left of 32.
    fn turned<const LEFT: i32, const BACK: i32>(self) -> Self;
}

impl Word for u32 {
    #[inline(always)]
    fn all(word: u32) -> Self {
        word
    }
    #[inline(always)]
    fn shifted<const LEFT: i32>(self) -> Self {
        self << LEFT
    }
    #[inline(always)]
    fn turned<const LEFT: i32, const BACK: i32>(self) -> Self {
        self.rotate_left(LEFT as u32)
    }
}

/// Four lanes with SSE2, that every x86-64 has, and eight with AVX2, for whoever has asked the processor.
#[cfg(target_arch = "x86_64")]
mod lanes {
    use super::{Keys, Word, decrypted, encrypted};
    use std::arch::x86_64::*;
    use std::ops::{BitAnd, BitOr, BitXor, Not};

    /// Registers in, registers out.
    macro_rules! simd {
        ($e:expr) => {
            // SAFETY: none of these instructions touches memory. Those of SSE2 are in every processor that this is compiled for, and those of AVX2 are only
            // reached from `encrypt_eight` and `decrypt_eight`, which are not called without it.
            unsafe { $e }
        };
    }

    macro_rules! lanes {
        ($name:ident, $of:ident, $and:ident, $or:ident, $xor:ident, $all:ident, $left:ident, $right:ident,
         $low:ident, $high:ident, $lows:ident, $highs:ident) => {
            #[derive(Clone, Copy)]
            pub struct $name($of);

            impl BitAnd for $name {
                type Output = Self;
                #[inline(always)]
                fn bitand(self, other: Self) -> Self {
                    Self(simd!($and(self.0, other.0)))
                }
            }
            impl BitOr for $name {
                type Output = Self;
                #[inline(always)]
                fn bitor(self, other: Self) -> Self {
                    Self(simd!($or(self.0, other.0)))
                }
            }
            impl BitXor for $name {
                type Output = Self;
                #[inline(always)]
                fn bitxor(self, other: Self) -> Self {
                    Self(simd!($xor(self.0, other.0)))
                }
            }
            impl Not for $name {
                type Output = Self;
                #[inline(always)]
                fn not(self) -> Self {
                    Self(simd!($xor(self.0, $all(-1))))
                }
            }
            impl Word for $name {
                #[inline(always)]
                fn all(word: u32) -> Self {
                    Self(simd!($all(word as i32)))
                }
                #[inline(always)]
                fn shifted<const LEFT: i32>(self) -> Self {
                    Self(simd!($left::<LEFT>(self.0)))
                }
                #[inline(always)]
                fn turned<const LEFT: i32, const BACK: i32>(self) -> Self {
                    Self(simd!($or($left::<LEFT>(self.0), $right::<BACK>(self.0))))
                }
            }
            impl $name {
                /// Rows to columns, and back.
                #[inline(always)]
                fn turn([a, b, c, d]: [$of; 4]) -> [$of; 4] {
                    let (ab, cd) = simd!(($low(a, b), $low(c, d)));
                    let (ef, gh) = simd!(($high(a, b), $high(c, d)));
                    simd!([$lows(ab, cd), $highs(ab, cd), $lows(ef, gh), $highs(ef, gh)])
                }
            }
        };
    }

    lanes!(
        Four, __m128i, _mm_and_si128, _mm_or_si128, _mm_xor_si128, _mm_set1_epi32, _mm_slli_epi32, _mm_srli_epi32,
        _mm_unpacklo_epi32, _mm_unpackhi_epi32, _mm_unpacklo_epi64, _mm_unpackhi_epi64
    );
    lanes!(
        Eight, __m256i, _mm256_and_si256, _mm256_or_si256, _mm256_xor_si256, _mm256_set1_epi32, _mm256_slli_epi32, _mm256_srli_epi32,
        _mm256_unpacklo_epi32, _mm256_unpackhi_epi32, _mm256_unpacklo_epi64, _mm256_unpackhi_epi64
    );

    /// The low half, and the high one.
    #[inline(always)]
    fn halves(block: [u8; 16]) -> (i64, i64) {
        let b = u128::from_le_bytes(block);
        (b as i64, (b >> 64) as i64)
    }

    #[inline(always)]
    fn block(r: __m128i) -> [u8; 16] {
        let (low, high) = simd!((_mm_cvtsi128_si64(r) as u64, _mm_cvtsi128_si64(_mm_unpackhi_epi64(r, r)) as u64));
        (u128::from(high) << 64 | u128::from(low)).to_le_bytes()
    }

    #[inline(always)]
    pub fn read(blocks: [[u8; 16]; 4]) -> [Four; 4] {
        let row = |b| {
            let (low, high) = halves(b);
            simd!(_mm_set_epi64x(high, low))
        };
        Four::turn(blocks.map(row)).map(Four)
    }

    #[inline(always)]
    pub fn write(words: [Four; 4]) -> [[u8; 16]; 4] {
        Four::turn(words.map(|w| w.0)).map(block)
    }

    /// The rows are turned in each half of the registers apart: the first four blocks go in one, and the others in the other.
    #[inline(always)]
    fn read_eight(blocks: &[[u8; 16]; 8]) -> [Eight; 4] {
        let row = |i: usize| {
            let ((a, b), (c, d)) = (halves(blocks[i]), halves(blocks[i + 4]));
            simd!(_mm256_set_epi64x(d, c, b, a))
        };
        Eight::turn([row(0), row(1), row(2), row(3)]).map(Eight)
    }

    #[inline(always)]
    fn write_eight(words: [Eight; 4]) -> [[u8; 16]; 8] {
        let rows = Eight::turn(words.map(|w| w.0));
        std::array::from_fn(|i| {
            let r = rows[i % 4];
            block(if i < 4 { simd!(_mm256_castsi256_si128(r)) } else { simd!(_mm256_extracti128_si256::<1>(r)) })
        })
    }

    #[target_feature(enable = "avx2")]
    pub fn encrypt_eight(keys: &Keys, blocks: &[[u8; 16]; 8]) -> [[u8; 16]; 8] {
        write_eight(encrypted(keys, read_eight(blocks)))
    }

    #[target_feature(enable = "avx2")]
    pub fn decrypt_eight(keys: &Keys, blocks: &[[u8; 16]; 8]) -> [[u8; 16]; 8] {
        write_eight(decrypted(keys, read_eight(blocks)))
    }
}

/// The compiler makes vectors of these where it can.
#[cfg(not(target_arch = "x86_64"))]
mod lanes {
    use super::{Word, read_one, write_one};
    use std::array::from_fn;
    use std::ops::{BitAnd, BitOr, BitXor, Not};

    #[derive(Clone, Copy)]
    pub struct Four([u32; 4]);

    impl BitAnd for Four {
        type Output = Self;
        #[inline(always)]
        fn bitand(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] & other.0[i]))
        }
    }
    impl BitOr for Four {
        type Output = Self;
        #[inline(always)]
        fn bitor(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] | other.0[i]))
        }
    }
    impl BitXor for Four {
        type Output = Self;
        #[inline(always)]
        fn bitxor(self, other: Self) -> Self {
            Self(from_fn(|i| self.0[i] ^ other.0[i]))
        }
    }
    impl Not for Four {
        type Output = Self;
        #[inline(always)]
        fn not(self) -> Self {
            Self(self.0.map(|w| !w))
        }
    }
    impl Word for Four {
        #[inline(always)]
        fn all(word: u32) -> Self {
            Self([word; 4])
        }
        #[inline(always)]
        fn shifted<const LEFT: i32>(self) -> Self {
            Self(self.0.map(|w| w << LEFT))
        }
        #[inline(always)]
        fn turned<const LEFT: i32, const BACK: i32>(self) -> Self {
            Self(self.0.map(|w| w.rotate_left(LEFT as u32)))
        }
    }

    #[inline(always)]
    pub fn read(blocks: [[u8; 16]; 4]) -> [Four; 4] {
        let rows = blocks.map(read_one);
        from_fn(|word| Four(from_fn(|lane| rows[lane][word])))
    }

    #[inline(always)]
    pub fn write(words: [Four; 4]) -> [[u8; 16]; 4] {
        from_fn(|lane| write_one(words.map(|w| w.0[lane])))
    }
}

#[inline(always)]
fn read_one(block: [u8; 16]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from_le_bytes([block[4 * i], block[4 * i + 1], block[4 * i + 2], block[4 * i + 3]]))
}

#[inline(always)]
fn write_one(words: [u32; 4]) -> [u8; 16] {
    std::array::from_fn(|i| words[i / 4].to_le_bytes()[i % 4])
}

type Keys = [[u32; 4]; 33];

struct Ready(Keys);

impl Drop for Ready {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

pub(super) struct Serpent(Box<Ready>);

#[inline(always)]
fn mixed<W: Word>(words: [W; 4], key: &[u32; 4]) -> [W; 4] {
    std::array::from_fn(|i| words[i] ^ W::all(key[i]))
}

#[inline(always)]
fn linear<W: Word>([mut a, mut b, mut c, mut d]: [W; 4]) -> [W; 4] {
    a = a.turned::<13, 19>();
    c = c.turned::<3, 29>();
    b = (b ^ a ^ c).turned::<1, 31>();
    d = (d ^ c ^ a.shifted::<3>()).turned::<7, 25>();
    a = (a ^ b ^ d).turned::<5, 27>();
    c = (c ^ d ^ b.shifted::<7>()).turned::<22, 10>();
    [a, b, c, d]
}

#[inline(always)]
fn linear_back<W: Word>([mut a, mut b, mut c, mut d]: [W; 4]) -> [W; 4] {
    c = c.turned::<10, 22>() ^ d ^ b.shifted::<7>();
    a = a.turned::<27, 5>() ^ b ^ d;
    d = d.turned::<25, 7>() ^ c ^ a.shifted::<3>();
    b = b.turned::<31, 1>() ^ a ^ c;
    [a.turned::<19, 13>(), b, c.turned::<29, 3>(), d]
}

#[inline(always)]
fn encrypted<W: Word>(keys: &Keys, mut b: [W; 4]) -> [W; 4] {
    for (n, k) in keys.as_chunks::<8>().0.iter().enumerate() {
        b = linear(e0(mixed(b, &k[0])));
        b = linear(e1(mixed(b, &k[1])));
        b = linear(e2(mixed(b, &k[2])));
        b = linear(e3(mixed(b, &k[3])));
        b = linear(e4(mixed(b, &k[4])));
        b = linear(e5(mixed(b, &k[5])));
        b = linear(e6(mixed(b, &k[6])));
        b = e7(mixed(b, &k[7]));
        b = if n < 3 { linear(b) } else { mixed(b, &keys[32]) };
    }
    b
}

#[inline(always)]
fn decrypted<W: Word>(keys: &Keys, mut b: [W; 4]) -> [W; 4] {
    for (n, k) in keys.as_chunks::<8>().0.iter().enumerate().rev() {
        b = if n < 3 { linear_back(b) } else { mixed(b, &keys[32]) };
        b = mixed(d7(b), &k[7]);
        b = mixed(d6(linear_back(b)), &k[6]);
        b = mixed(d5(linear_back(b)), &k[5]);
        b = mixed(d4(linear_back(b)), &k[4]);
        b = mixed(d3(linear_back(b)), &k[3]);
        b = mixed(d2(linear_back(b)), &k[2]);
        b = mixed(d1(linear_back(b)), &k[1]);
        b = mixed(d0(linear_back(b)), &k[0]);
    }
    b
}

impl Serpent {
    fn with_key(key: &[u8]) -> Self {
        // It is filled where it stays, so that no copy of it is left behind.
        let mut ready = Box::new(Ready([[0; 4]; 33]));
        // A shorter key ends with a one, and zeros up to 32 bytes.
        let mut whole = zeroize::Zeroizing::new([0; 32]);
        whole[..key.len()].copy_from_slice(key);
        if key.len() < 32 {
            whole[key.len()] = 1;
        }
        // The eight words before the next one.
        let mut last = zeroize::Zeroizing::new([0; 8]);
        for (w, b) in last.iter_mut().zip(whole.as_chunks::<4>().0) {
            *w = u32::from_le_bytes(*b);
        }
        for i in 0..132 {
            let new = (last[i % 8] ^ last[(i + 3) % 8] ^ last[(i + 5) % 8] ^ last[(i + 7) % 8] ^ 0x9e37_79b9 ^ i as u32).rotate_left(11);
            last[i % 8] = new;
            ready.0[i / 4][i % 4] = new;
        }
        for (i, k) in ready.0.iter_mut().enumerate() {
            let s = [e3 as fn([u32; 4]) -> [u32; 4], e2, e1, e0, e7, e6, e5, e4][i % 8];
            *k = s(*k);
        }
        Self(ready)
    }
}

impl KeySizeUser for Serpent {
    type KeySize = U32;
}

impl KeyInit for Serpent {
    fn new(key: &Array<u8, U32>) -> Self {
        Self::with_key(key)
    }

    fn new_from_slice(key: &[u8]) -> Result<Self, InvalidLength> {
        if matches!(key.len(), 16 | 24 | 32) { Ok(Self::with_key(key)) } else { Err(InvalidLength) }
    }
}

impl BlockSizeUser for Serpent {
    type BlockSize = U16;
}

impl ParBlocksSizeUser for Serpent {
    type ParBlocksSize = U4;
}

impl BlockCipherEncrypt for Serpent {
    #[inline]
    fn encrypt_with_backend(&self, f: impl BlockCipherEncClosure<BlockSize = U16>) {
        #[cfg(target_arch = "x86_64")]
        if let Some(wide) = Wide::of(self) {
            return f.call(&wide);
        }
        f.call(self);
    }
}

impl BlockCipherEncBackend for Serpent {
    #[inline]
    fn encrypt_block(&self, mut block: InOut<'_, '_, Block<Self>>) {
        let done = encrypted(&self.0.0, read_one(block.get_in().0));
        block.get_out().0 = write_one(done);
    }
    #[inline]
    fn encrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let done = encrypted(&self.0.0, lanes::read(blocks.get_in().0.map(|b| b.0)));
        blocks.get_out().0 = lanes::write(done).map(Array);
    }
}

impl BlockCipherDecrypt for Serpent {
    #[inline]
    fn decrypt_with_backend(&self, f: impl BlockCipherDecClosure<BlockSize = U16>) {
        #[cfg(target_arch = "x86_64")]
        if let Some(wide) = Wide::of(self) {
            return f.call(&wide);
        }
        f.call(self);
    }
}

impl BlockCipherDecBackend for Serpent {
    #[inline]
    fn decrypt_block(&self, mut block: InOut<'_, '_, Block<Self>>) {
        let done = decrypted(&self.0.0, read_one(block.get_in().0));
        block.get_out().0 = write_one(done);
    }
    #[inline]
    fn decrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let done = decrypted(&self.0.0, lanes::read(blocks.get_in().0.map(|b| b.0)));
        blocks.get_out().0 = lanes::write(done).map(Array);
    }
}

/// Eight at once. There is one only where the processor has AVX2.
#[cfg(target_arch = "x86_64")]
struct Wide<'a>(&'a Serpent);

#[cfg(target_arch = "x86_64")]
impl<'a> Wide<'a> {
    #[inline]
    fn of(serpent: &'a Serpent) -> Option<Self> {
        std::arch::is_x86_feature_detected!("avx2").then_some(Self(serpent))
    }
}

#[cfg(target_arch = "x86_64")]
impl BlockSizeUser for Wide<'_> {
    type BlockSize = U16;
}

#[cfg(target_arch = "x86_64")]
impl ParBlocksSizeUser for Wide<'_> {
    type ParBlocksSize = U8;
}

#[cfg(target_arch = "x86_64")]
impl BlockCipherEncBackend for Wide<'_> {
    #[inline]
    fn encrypt_block(&self, block: InOut<'_, '_, Block<Self>>) {
        BlockCipherEncBackend::encrypt_block(self.0, block);
    }
    #[inline]
    fn encrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let from = blocks.get_in().0.map(|b| b.0);
        // SAFETY: `of` asked the processor for AVX2.
        let done = unsafe { lanes::encrypt_eight(&self.0.0.0, &from) };
        blocks.get_out().0 = done.map(Array);
    }
}

#[cfg(target_arch = "x86_64")]
impl BlockCipherDecBackend for Wide<'_> {
    #[inline]
    fn decrypt_block(&self, block: InOut<'_, '_, Block<Self>>) {
        BlockCipherDecBackend::decrypt_block(self.0, block);
    }
    #[inline]
    fn decrypt_par_blocks(&self, mut blocks: InOut<'_, '_, ParBlocks<Self>>) {
        let from = blocks.get_in().0.map(|b| b.0);
        // SAFETY: `of` asked the processor for AVX2.
        let done = unsafe { lanes::decrypt_eight(&self.0.0.0, &from) };
        blocks.get_out().0 = done.map(Array);
    }
}

#[inline(always)]
fn e0<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w4 = w4 ^ w1;
    let mut t0 = w2;
    w2 = w2 & w4;
    t0 = t0 ^ w3;
    w2 = w2 ^ w1;
    w1 = w1 | w4;
    w1 = w1 ^ t0;
    t0 = t0 ^ w4;
    w4 = w4 ^ w3;
    w3 = w3 | w2;
    w3 = w3 ^ t0;
    t0 = !t0;
    t0 = t0 | w2;
    w2 = w2 ^ w4;
    w2 = w2 ^ t0;
    w4 = w4 | w1;
    w2 = w2 ^ w4;
    t0 = t0 ^ w4;
    [w2, t0, w3, w1]
}

#[inline(always)]
fn e1<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w1 = !w1;
    w3 = !w3;
    let mut t0 = w1;
    w1 = w1 & w2;
    w3 = w3 ^ w1;
    w1 = w1 | w4;
    w4 = w4 ^ w3;
    w2 = w2 ^ w1;
    w1 = w1 ^ t0;
    t0 = t0 | w2;
    w2 = w2 ^ w4;
    w3 = w3 | w1;
    w3 = w3 & t0;
    w1 = w1 ^ w2;
    w2 = w2 & w3;
    w2 = w2 ^ w1;
    w1 = w1 & w3;
    t0 = t0 ^ w1;
    [w3, t0, w4, w2]
}

#[inline(always)]
fn e2<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w1;
    w1 = w1 & w3;
    w1 = w1 ^ w4;
    w3 = w3 ^ w2;
    w3 = w3 ^ w1;
    w4 = w4 | t0;
    w4 = w4 ^ w2;
    t0 = t0 ^ w3;
    w2 = w4;
    w4 = w4 | t0;
    w4 = w4 ^ w1;
    w1 = w1 & w2;
    t0 = t0 ^ w1;
    w2 = w2 ^ w4;
    w2 = w2 ^ t0;
    t0 = !t0;
    [w3, w4, w2, t0]
}

#[inline(always)]
fn e3<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w1;
    w1 = w1 | w4;
    w4 = w4 ^ w2;
    w2 = w2 & t0;
    t0 = t0 ^ w3;
    w3 = w3 ^ w4;
    w4 = w4 & w1;
    t0 = t0 | w2;
    w4 = w4 ^ t0;
    w1 = w1 ^ w2;
    t0 = t0 & w1;
    w2 = w2 ^ w4;
    t0 = t0 ^ w3;
    w2 = w2 | w1;
    w2 = w2 ^ w3;
    w1 = w1 ^ w4;
    w3 = w2;
    w2 = w2 | w4;
    w1 = w1 ^ w2;
    [w1, w3, w4, t0]
}

#[inline(always)]
fn e4<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w2 = w2 ^ w4;
    w4 = !w4;
    w3 = w3 ^ w4;
    w4 = w4 ^ w1;
    let mut t0 = w2;
    w2 = w2 & w4;
    w2 = w2 ^ w3;
    t0 = t0 ^ w4;
    w1 = w1 ^ t0;
    w3 = w3 & t0;
    w3 = w3 ^ w1;
    w1 = w1 & w2;
    w4 = w4 ^ w1;
    t0 = t0 | w2;
    t0 = t0 ^ w1;
    w1 = w1 | w4;
    w1 = w1 ^ w3;
    w3 = w3 & w4;
    w1 = !w1;
    t0 = t0 ^ w3;
    [w2, t0, w1, w4]
}

#[inline(always)]
fn e5<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w1 = w1 ^ w2;
    w2 = w2 ^ w4;
    w4 = !w4;
    let mut t0 = w2;
    w2 = w2 & w1;
    w3 = w3 ^ w4;
    w2 = w2 ^ w3;
    w3 = w3 | t0;
    t0 = t0 ^ w4;
    w4 = w4 & w2;
    w4 = w4 ^ w1;
    t0 = t0 ^ w2;
    t0 = t0 ^ w3;
    w3 = w3 ^ w1;
    w1 = w1 & w4;
    w3 = !w3;
    w1 = w1 ^ t0;
    t0 = t0 | w4;
    t0 = t0 ^ w3;
    w3 = w1;
    w1 = w2;
    w2 = w4;
    w4 = t0;
    [w1, w2, w3, w4]
}

#[inline(always)]
fn e6<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w3 = !w3;
    let mut t0 = w4;
    w4 = w4 & w1;
    w1 = w1 ^ t0;
    w4 = w4 ^ w3;
    w3 = w3 | t0;
    w2 = w2 ^ w4;
    w3 = w3 ^ w1;
    w1 = w1 | w2;
    w3 = w3 ^ w2;
    t0 = t0 ^ w1;
    w1 = w1 | w4;
    w1 = w1 ^ w3;
    t0 = t0 ^ w4;
    t0 = t0 ^ w1;
    w4 = !w4;
    w3 = w3 & t0;
    w4 = w4 ^ w3;
    w3 = t0;
    [w1, w2, w3, w4]
}

#[inline(always)]
fn e7<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w2;
    w2 = w2 | w3;
    w2 = w2 ^ w4;
    t0 = t0 ^ w3;
    w3 = w3 ^ w2;
    w4 = w4 | t0;
    w4 = w4 & w1;
    t0 = t0 ^ w3;
    w4 = w4 ^ w2;
    w2 = w2 | t0;
    w2 = w2 ^ w1;
    w1 = w1 | t0;
    w1 = w1 ^ w3;
    w2 = w2 ^ t0;
    w3 = w3 ^ w2;
    w2 = w2 & w1;
    w2 = w2 ^ t0;
    w3 = !w3;
    w3 = w3 | w1;
    t0 = t0 ^ w3;
    [t0, w4, w2, w1]
}

#[inline(always)]
fn d0<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w3 = !w3;
    let mut t0 = w2;
    w2 = w2 | w1;
    t0 = !t0;
    w2 = w2 ^ w3;
    w3 = w3 | t0;
    w2 = w2 ^ w4;
    w1 = w1 ^ t0;
    w3 = w3 ^ w1;
    w1 = w1 & w4;
    t0 = t0 ^ w1;
    w1 = w1 | w2;
    w1 = w1 ^ w3;
    w4 = w4 ^ t0;
    w3 = w3 ^ w2;
    w4 = w4 ^ w1;
    w4 = w4 ^ w2;
    w3 = w3 & w4;
    t0 = t0 ^ w3;
    [w1, t0, w2, w4]
}

#[inline(always)]
fn d1<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w2;
    w2 = w2 ^ w4;
    w4 = w4 & w2;
    t0 = t0 ^ w3;
    w4 = w4 ^ w1;
    w1 = w1 | w2;
    w3 = w3 ^ w4;
    w1 = w1 ^ t0;
    w1 = w1 | w3;
    w2 = w2 ^ w4;
    w1 = w1 ^ w2;
    w2 = w2 | w4;
    w2 = w2 ^ w1;
    t0 = !t0;
    t0 = t0 ^ w2;
    w2 = w2 | w1;
    w2 = w2 ^ w1;
    w2 = w2 | t0;
    w4 = w4 ^ w2;
    [t0, w1, w4, w3]
}

#[inline(always)]
fn d2<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w3 = w3 ^ w4;
    w4 = w4 ^ w1;
    let mut t0 = w4;
    w4 = w4 & w3;
    w4 = w4 ^ w2;
    w2 = w2 | w3;
    w2 = w2 ^ t0;
    t0 = t0 & w4;
    w3 = w3 ^ w4;
    t0 = t0 & w1;
    t0 = t0 ^ w3;
    w3 = w3 & w2;
    w3 = w3 | w1;
    w4 = !w4;
    w3 = w3 ^ w4;
    w1 = w1 ^ w4;
    w1 = w1 & w2;
    w4 = w4 ^ t0;
    w4 = w4 ^ w1;
    [w2, t0, w3, w4]
}

#[inline(always)]
fn d3<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w3;
    w3 = w3 ^ w2;
    w1 = w1 ^ w3;
    t0 = t0 & w3;
    t0 = t0 ^ w1;
    w1 = w1 & w2;
    w2 = w2 ^ w4;
    w4 = w4 | t0;
    w3 = w3 ^ w4;
    w1 = w1 ^ w4;
    w2 = w2 ^ t0;
    w4 = w4 & w3;
    w4 = w4 ^ w2;
    w2 = w2 ^ w1;
    w2 = w2 | w3;
    w1 = w1 ^ w4;
    w2 = w2 ^ t0;
    w1 = w1 ^ w2;
    [w3, w2, w4, w1]
}

#[inline(always)]
fn d4<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w3;
    w3 = w3 & w4;
    w3 = w3 ^ w2;
    w2 = w2 | w4;
    w2 = w2 & w1;
    t0 = t0 ^ w3;
    t0 = t0 ^ w2;
    w2 = w2 & w3;
    w1 = !w1;
    w4 = w4 ^ t0;
    w2 = w2 ^ w4;
    w4 = w4 & w1;
    w4 = w4 ^ w3;
    w1 = w1 ^ w2;
    w3 = w3 & w1;
    w4 = w4 ^ w1;
    w3 = w3 ^ t0;
    w3 = w3 | w4;
    w4 = w4 ^ w1;
    w3 = w3 ^ w2;
    [w1, w4, w3, t0]
}

#[inline(always)]
fn d5<W: Word>([w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w2 = !w2;
    let mut t0 = w4;
    w3 = w3 ^ w2;
    w4 = w4 | w1;
    w4 = w4 ^ w3;
    w3 = w3 | w2;
    w3 = w3 & w1;
    t0 = t0 ^ w4;
    w3 = w3 ^ t0;
    t0 = t0 | w1;
    t0 = t0 ^ w2;
    w2 = w2 & w3;
    w2 = w2 ^ w4;
    t0 = t0 ^ w3;
    w4 = w4 & t0;
    t0 = t0 ^ w2;
    w4 = w4 ^ t0;
    t0 = !t0;
    w4 = w4 ^ w1;
    [w2, t0, w4, w3]
}

#[inline(always)]
fn d6<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    w1 = w1 ^ w3;
    let mut t0 = w3;
    w3 = w3 & w1;
    t0 = t0 ^ w4;
    w3 = !w3;
    w4 = w4 ^ w2;
    w3 = w3 ^ w4;
    t0 = t0 | w1;
    w1 = w1 ^ w3;
    w4 = w4 ^ t0;
    t0 = t0 ^ w2;
    w2 = w2 & w4;
    w2 = w2 ^ w1;
    w1 = w1 ^ w4;
    w1 = w1 | w3;
    w4 = w4 ^ w2;
    t0 = t0 ^ w1;
    [w2, w3, t0, w4]
}

#[inline(always)]
fn d7<W: Word>([mut w1, mut w2, mut w3, mut w4]: [W; 4]) -> [W; 4] {
    let mut t0 = w3;
    w3 = w3 ^ w1;
    w1 = w1 & w4;
    t0 = t0 | w4;
    w3 = !w3;
    w4 = w4 ^ w2;
    w2 = w2 | w1;
    w1 = w1 ^ w3;
    w3 = w3 & t0;
    w4 = w4 & t0;
    w2 = w2 ^ w3;
    w3 = w3 ^ w1;
    w1 = w1 | w3;
    t0 = t0 ^ w2;
    w1 = w1 ^ w4;
    w4 = w4 ^ t0;
    t0 = t0 | w1;
    w4 = w4 ^ w3;
    t0 = t0 ^ w3;
    [w4, w1, w2, t0]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As many at once as this processor can, those that are left over one by one, and also four by four.
    #[test]
    fn as_the_library() {
        for n in 0..3000 {
            let mut b = [0; 32 + 23 * 16];
            getrandom::fill(&mut b).unwrap();
            let (key, text) = (&b[..[16, 24, 32][n % 3]], b[32..].as_chunks::<16>().0);
            let (ours, theirs) = (Serpent::new_from_slice(key).unwrap(), serpent::Serpent::new_from_slice(key).unwrap());
            let text: Vec<_> = text.iter().map(|&b| Array(b)).collect();
            let (mut a, mut b) = (text.clone(), text.clone());
            let mut four: ParBlocks<Serpent> = Array(std::array::from_fn(|i| text[i]));
            BlockCipherEncBackend::encrypt_par_blocks(&ours, (&mut four).into());
            ours.encrypt_blocks(&mut a);
            theirs.encrypt_blocks(&mut b);
            assert!(a == b, "{key:02x?} {text:02x?}");
            assert!(four[..] == b[..4], "{key:02x?} {text:02x?}");
            BlockCipherDecBackend::decrypt_par_blocks(&ours, (&mut four).into());
            assert!(four[..] == text[..4], "{key:02x?} {text:02x?}");
            ours.decrypt_blocks(&mut a);
            assert!(a == text, "{key:02x?} {text:02x?}");
            ours.decrypt_blocks(&mut a);
            theirs.decrypt_blocks(&mut b);
            theirs.decrypt_blocks(&mut b);
            assert!(a == b, "{key:02x?} {text:02x?}");
        }
        assert!([0, 8, 15, 17, 33, 64].iter().all(|&n| Serpent::new_from_slice(&vec![0; n]).is_err()));
    }
}
