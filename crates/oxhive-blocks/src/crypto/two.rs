// Public: FIPS 180-4 (SHA-256), RFC 2104 (HMAC), RFC 8018 (PBKDF2), Intel 64 and IA-32 Architectures Software Developer's Manual (what each instruction does)
//! Two pieces of a key at once. The key of AES-256-XTS has 64 bytes, which are two of SHA-256, and each has all the rounds of the password for itself. The
//! instructions of the processor for SHA-256 begin before the one of before has ended, but in one hash each waits for the last: with two, one works while the
//! other waits.

use zeroize::Zeroize;

/// The state of the hash, or what it gives.
pub(super) type Words = [u32; 8];

/// Two pieces that have had their first round. It is wiped when it is let go.
#[derive(Default)]
pub(super) struct Two {
    /// What the hash is after the password, in the inner and in the outer one of the HMAC.
    pub inner: Words,
    pub outer: Words,
    /// What the last round gave, and all of them together.
    pub last: [Words; 2],
    pub sum: [Words; 2],
}

impl Drop for Two {
    fn drop(&mut self) {
        self.inner.zeroize();
        self.outer.zeroize();
        self.last.zeroize();
        self.sum.zeroize();
    }
}

/// Whether this processor has what it takes.
#[cfg(target_arch = "x86_64")]
pub(super) fn can() -> bool {
    is_x86_feature_detected!("sha") && is_x86_feature_detected!("sse4.1") && is_x86_feature_detected!("ssse3")
}

#[cfg(not(target_arch = "x86_64"))]
pub(super) fn can() -> bool {
    false
}

impl Two {
    /// So many rounds more of each. Only if [`can`].
    pub fn go(&mut self, rounds: u32) {
        assert!(can());
        #[cfg(target_arch = "x86_64")]
        // SAFETY: the processor has the three features, as has just been seen.
        unsafe {
            x86::go(self, rounds)
        }
        #[cfg(not(target_arch = "x86_64"))]
        let _ = rounds;
    }
}

#[cfg(target_arch = "x86_64")]
mod x86 {
    use super::{Two, Words};
    use std::arch::x86_64::*;
    use zeroize::Zeroize;

    #[rustfmt::skip]
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
        0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
        0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
        0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
        0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
        0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
        0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
    ];

    /// Eight words, in their order.
    type Half = [__m128i; 2];

    /// The state as the instructions want it: from the highest word on, A B E F and C D G H.
    #[derive(Clone, Copy)]
    struct State {
        abef: __m128i,
        cdgh: __m128i,
    }

    #[inline]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    fn load(w: &Words) -> Half {
        let w = w.map(u32::cast_signed);
        [_mm_set_epi32(w[3], w[2], w[1], w[0]), _mm_set_epi32(w[7], w[6], w[5], w[4])]
    }

    #[inline]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    fn store(h: &Half, into: &mut Words) {
        let (low, high) = into.split_at_mut(4);
        // SAFETY: each half has four words, which are the 16 bytes that are written, and nothing is asked of how they are aligned.
        unsafe {
            _mm_storeu_si128(low.as_mut_ptr().cast(), h[0]);
            _mm_storeu_si128(high.as_mut_ptr().cast(), h[1]);
        }
    }

    #[inline]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    fn state(h: &Half) -> State {
        let (badc, fehg) = (_mm_shuffle_epi32::<0xb1>(h[0]), _mm_shuffle_epi32::<0xb1>(h[1]));
        State { abef: _mm_unpacklo_epi64(fehg, badc), cdgh: _mm_unpackhi_epi64(fehg, badc) }
    }

    /// The other way round.
    #[inline]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    fn words(s: State) -> Half {
        [_mm_shuffle_epi32::<0xb1>(_mm_unpackhi_epi64(s.abef, s.cdgh)), _mm_shuffle_epi32::<0xb1>(_mm_unpacklo_epi64(s.abef, s.cdgh))]
    }

    /// Four rounds of the hash in both, with the words of the message that they need: from the fifth time on they are made from the sixteen of before.
    macro_rules! four {
        ($s:ident, $w:ident, $($at:literal)*) => {
            $(
                let n: usize = $at;
                let k = _mm_set_epi32(K[n * 4 + 3].cast_signed(), K[n * 4 + 2].cast_signed(), K[n * 4 + 1].cast_signed(), K[n * 4].cast_signed());
                for (s, w) in $s.iter_mut().zip(&mut $w) {
                    if n > 3 {
                        let (before, last) = (w[(n + 2) % 4], w[(n + 3) % 4]);
                        let sum = _mm_add_epi32(_mm_sha256msg1_epu32(w[n % 4], w[(n + 1) % 4]), _mm_alignr_epi8::<4>(last, before));
                        w[n % 4] = _mm_sha256msg2_epu32(sum, last);
                    }
                    let wk = _mm_add_epi32(w[n % 4], k);
                    // After two rounds, what was A B E F is C D G H.
                    s.cdgh = _mm_sha256rnds2_epu32(s.cdgh, s.abef, wk);
                    s.abef = _mm_sha256rnds2_epu32(s.abef, s.cdgh, _mm_shuffle_epi32::<0x0e>(wk));
                }
            )*
        };
    }

    /// The hash of 32 bytes in each, after `begin`, which had one block.
    #[inline]
    #[target_feature(enable = "sha,sse4.1,ssse3")]
    fn hash(begin: State, of: &[Half; 2]) -> [Half; 2] {
        // After the 32 bytes, a bit; and at the end how many bits there are, with those of the block of before.
        let (bit, bits) = (_mm_set_epi32(0, 0, 0, i32::MIN), _mm_set_epi32((64 + 32) * 8, 0, 0, 0));
        let mut w = [[of[0][0], of[0][1], bit, bits], [of[1][0], of[1][1], bit, bits]];
        let mut s = [begin; 2];
        four!(s, w, 0 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15);
        for s in &mut s {
            s.abef = _mm_add_epi32(s.abef, begin.abef);
            s.cdgh = _mm_add_epi32(s.cdgh, begin.cdgh);
        }
        [words(s[0]), words(s[1])]
    }

    #[target_feature(enable = "sha,sse4.1,ssse3")]
    pub fn go(t: &mut Two, rounds: u32) {
        let (inner, outer) = (state(&load(&t.inner)), state(&load(&t.outer)));
        let mut last = [load(&t.last[0]), load(&t.last[1])];
        let mut sum = [load(&t.sum[0]), load(&t.sum[1])];
        for _ in 0..rounds {
            last = hash(outer, &hash(inner, &last));
            for (sum, last) in sum.iter_mut().zip(&last) {
                sum[0] = _mm_xor_si128(sum[0], last[0]);
                sum[1] = _mm_xor_si128(sum[1], last[1]);
            }
        }
        for (from, to) in last.iter().zip(&mut t.last).chain(sum.iter().zip(&mut t.sum)) {
            store(from, to);
        }
        last.zeroize();
        sum.zeroize();
    }
}
