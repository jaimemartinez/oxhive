// From: subprojects/berkeley-testfloat-3/source/genCases_f32.c
//
// This is taken from parts of TestFloat, Release 3e, a package of programs for testing the correctness of floating-point arithmetic complying with the
// IEEE Standard for Floating-Point, by John R. Hauser: which numbers are tried, and how they are put together.
//
// Copyright 2011, 2012, 2013, 2014, 2015, 2016, 2017, 2018 The Regents of the University of California.  All rights reserved.
//
// Redistribution and use in source and binary forms, with or without modification, are permitted provided that the following conditions are met:
//
//  1. Redistributions of source code must retain the above copyright notice, this list of conditions, and the following disclaimer.
//
//  2. Redistributions in binary form must reproduce the above copyright notice, this list of conditions, and the following disclaimer in the
//     documentation and/or other materials provided with the distribution.
//
//  3. Neither the name of the University nor the names of its contributors may be used to endorse or promote products derived from this software
//     without specific prior written permission.
//
// THIS SOFTWARE IS PROVIDED BY THE REGENTS AND CONTRIBUTORS "AS IS", AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
// IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE, ARE DISCLAIMED.  IN NO EVENT SHALL THE REGENTS OR CONTRIBUTORS BE
// LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF
// SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN
// CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF
// THE POSSIBILITY OF SUCH DAMAGE.
//! The numbers that are tried.

use super::{Known, pattern};

/// The same numbers each time.
pub struct Chance(pub u64);

impl Chance {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let a = (self.0 ^ self.0 >> 30).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        let a = (a ^ a >> 27).wrapping_mul(0x94D0_49BB_1331_11EB);
        a ^ a >> 31
    }
    pub fn of(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    pub fn long(&mut self) -> u128 {
        u128::from(self.next()) << 64 | u128::from(self.next())
    }
    /// Digits with long rows of ones and zeros, or by chance.
    pub fn digits<F: Known>(&mut self) -> u128 {
        let all = (1u128 << F::DIGITS) - 1;
        let mut row = || {
            let n = self.next();
            let one = 1u128 << (n as u32 % F::DIGITS);
            match n >> 60 {
                0..4 => one,
                4..8 => one - 1,
                8..12 => all ^ (one - 1),
                _ => all ^ one,
            }
        };
        let two = row().wrapping_add(row()) & all;
        if self.next() & 3 == 0 { self.long() & all } else { two }
    }
    pub fn number<F: Known>(&mut self) -> F {
        let n = self.next();
        // Most of them near one, so that they have to do with each other.
        let near = F::BIAS as u32;
        let exponent = match n >> 32 & 7 {
            0..2 => n as u32 & F::LAST,
            2..5 => near - F::DIGITS.min(near - 1) / 2 + n as u32 % F::DIGITS.min(near),
            5 => near + n as u32 % 4,
            _ => {
                let list = exponents::<F>();
                list[n as u32 as usize % list.len()]
            }
        };
        pattern(n >> 63 != 0, exponent, self.digits::<F>())
    }
}

/// The eleven exponents where something changes.
fn exponents<F: Known>() -> [u32; 11] {
    let (one, digits) = (F::BIAS as u32, F::DIGITS + 1);
    [0, 1, one - digits.min(one - 2), one - 2, one - 1, one, one + 1, one + 2, one + digits.min(one - 1), F::LAST - 1, F::LAST]
}

/// 88 numbers: those exponents with both signs, and four rows of digits.
pub fn few<F: Known>() -> Vec<F> {
    let all = (1u128 << F::DIGITS) - 1;
    exponents::<F>().iter().flat_map(|&e| [0, 1, all, all - 1].map(|d| [pattern(false, e, d), pattern(true, e, d)])).flatten().collect()
}

pub fn one<F: Known>(chance: &mut Chance, n: usize) -> Vec<F> {
    let mut out = few::<F>();
    // Around every power of two that a whole number ends at.
    for e in 0..=F::LAST.min(F::BIAS as u32 + 130) {
        if F::LAST < 300 || e < 4 || e + 130 > F::BIAS as u32 {
            for d in [0, 1, (1 << F::DIGITS) - 1, 1 << (F::DIGITS - 1)] {
                out.extend([pattern::<F>(false, e, d), pattern::<F>(true, e, d)]);
            }
        }
    }
    out.extend((0..n).map(|_| chance.number::<F>()));
    out
}
