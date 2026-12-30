// Public: IEEE 754-2019, 3.4 and 3.6; Intel SDM volume 1, 4.2 and 8.2; ARM Architecture Reference Manual, "Alternative half-precision"
//! The formats, bit by bit. None of them is a number of Rust: they are what a guest has in its registers.

use crate::quick::Quick;
use crate::word::{Bits, Word};
use std::fmt::Debug;

/// What a format has in each place.
pub trait Format: Quick + Copy + Eq + Debug + 'static {
    type Word: Word;
    const EXPONENT: u32;
    /// Digits after the point.
    const DIGITS: u32;
    const BIAS: i32 = (1 << (Self::EXPONENT - 1)) - 1;
    /// The exponent that infinity and NaN have, all ones.
    const LAST: u32 = (1 << Self::EXPONENT) - 1;
    /// It has no infinity and no NaN: the last exponent is one more for numbers.
    const ONLY_NUMBERS: bool = false;
    /// The first digit is written, as in 80 bits, and not left out.
    const FIRST_IS_WRITTEN: bool = false;

    /// Its sign, its exponent and its digits, at the right.
    fn split(self) -> (bool, u32, Self::Word);
    /// The digits may carry into the exponent.
    fn join(negative: bool, exponent: u32, digits: Self::Word) -> Self;

    #[inline(always)]
    fn negated(self) -> Self {
        let (negative, exponent, digits) = self.split();
        Self::join(!negative, exponent, digits)
    }
    #[inline(always)]
    fn absolute(self) -> Self {
        let (_, exponent, digits) = self.split();
        Self::join(false, exponent, digits)
    }
    #[inline(always)]
    fn is_negative(self) -> bool {
        self.split().0
    }
    #[inline(always)]
    fn is_nan(self) -> bool {
        let (_, exponent, digits) = self.split();
        // The digit that 80 bits write goes out at the left.
        !Self::ONLY_NUMBERS && exponent == Self::LAST && digits.left(Self::Word::BITS - Self::DIGITS) != Self::Word::ZERO
    }
}

macro_rules! shape {
    ($(#[$say:meta])* $name:ident($bits:ty), $word:ty, $exponent:literal, $digits:literal, $only:literal) => {
        $(#[$say])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
        #[repr(transparent)]
        pub struct $name(pub $bits);

        impl Format for $name {
            type Word = $word;
            const EXPONENT: u32 = $exponent;
            const DIGITS: u32 = $digits;
            const ONLY_NUMBERS: bool = $only;
            #[inline(always)]
            fn split(self) -> (bool, u32, $word) {
                (self.0 >> ($exponent + $digits) != 0, (self.0 >> $digits) as u32 & Self::LAST, <$word>::from(self.0 & ((1 << $digits) - 1)))
            }
            #[inline(always)]
            fn join(negative: bool, exponent: u32, digits: $word) -> Self {
                $name(((negative as $bits) << ($exponent + $digits)) + ((exponent as $bits) << $digits) + digits as $bits)
            }
        }
    };
}

shape! {
    /// 16 bits, as IEEE 754 says.
    F16(u16), u64, 5, 10, false
}
shape! {
    /// The other 16 bits of ARM: numbers up to 131,008 and neither infinity nor NaN. It is only converted.
    F16Alt(u16), u64, 5, 10, true
}
shape! {
    /// bfloat16: the first half of an `F32`.
    Bf16(u16), u64, 8, 7, false
}
shape! {
    /// 32 bits.
    F32(u32), u64, 8, 23, false
}
shape! {
    /// 64 bits.
    F64(u64), u64, 11, 52, false
}
shape! {
    /// 128 bits.
    F128(u128), u128, 15, 112, false
}

/// The 80 bits of the 387 and the 68881.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default, Debug)]
#[repr(C)]
pub struct F80 {
    /// Its 64 digits, also the one before the point.
    pub digits: u64,
    /// The sign, and 15 bits of exponent.
    pub head: u16,
}

impl Format for F80 {
    type Word = u128;
    const EXPONENT: u32 = 15;
    const DIGITS: u32 = 63;
    const FIRST_IS_WRITTEN: bool = true;
    #[inline(always)]
    fn split(self) -> (bool, u32, u128) {
        (self.head >> 15 != 0, u32::from(self.head & 0x7FFF), u128::from(self.digits))
    }
    #[inline(always)]
    fn join(negative: bool, exponent: u32, digits: u128) -> Self {
        F80 { head: u16::from(negative) << 15 | exponent as u16, digits: digits as u64 }
    }
}
