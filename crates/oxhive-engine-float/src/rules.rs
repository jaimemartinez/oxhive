// From: subprojects/berkeley-softfloat-3/source/8086/specialize.h
// From: subprojects/berkeley-softfloat-3/source/8086/s_propagateNaNExtF80UI.c
// From: subprojects/berkeley-softfloat-3/source/8086-SSE/specialize.h
// From: subprojects/berkeley-softfloat-3/source/8086-SSE/s_propagateNaNF64UI.c
// From: subprojects/berkeley-softfloat-3/source/ARM-VFPv2/specialize.h
// From: subprojects/berkeley-softfloat-3/source/ARM-VFPv2/s_propagateNaNF64UI.c
// From: subprojects/berkeley-softfloat-3/source/RISCV/specialize.h
// Public: IEEE 754-2019; the manuals of each architecture; what each one answers under qemu-user (packaging/engine/float/probe.sh)
//
// This is taken from parts of the SoftFloat IEEE Floating-Point Arithmetic Package, Release 3e, by John R. Hauser.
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
//! What a processor does in its own way: what IEEE 754 leaves open, and where some do not follow it.

/// To which side a result goes that does not fit.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Round {
    /// The nearest one; in the middle, the one that ends in 0.
    #[default]
    Even,
    Zero,
    Down,
    Up,
    /// The nearest one; in the middle, the one that is further from zero.
    Away,
    /// Of the two that it is between, the one that ends in 1. What is rounded again later comes out right.
    Odd,
    /// The same, but what is too big gives infinity: BFDOT of ARM.
    OddInfinite,
}

/// What happened, one bit for each thing. Nothing here takes a bit away.
pub mod flag {
    pub const INVALID: u32 = 1;
    pub const DIVIDED_BY_ZERO: u32 = 1 << 1;
    pub const OVERFLOW: u32 = 1 << 2;
    pub const UNDERFLOW: u32 = 1 << 3;
    pub const INEXACT: u32 = 1 << 4;
    /// The five of IEEE 754.
    pub const ALL: u32 = 31;

    /// A number under the normal ones was worked with (DE of x86).
    pub const SMALL_IN: u32 = 1 << 5;
    /// One of those was taken as zero (IDC of ARM).
    pub const ZEROED_IN: u32 = 1 << 6;
    /// A result that small was given as zero.
    pub const ZEROED_OUT: u32 = 1 << 7;

    // Why something was invalid (POWER says each one apart).
    pub const SIGNALLING: u32 = 1 << 8;
    pub const INFINITY_LESS_INFINITY: u32 = 1 << 9;
    pub const INFINITY_BY_ZERO: u32 = 1 << 10;
    pub const ZERO_BETWEEN_ZERO: u32 = 1 << 11;
    pub const INFINITY_BETWEEN_INFINITY: u32 = 1 << 12;
    pub const ROOT_OF_NEGATIVE: u32 = 1 << 13;
    pub const TO_WHOLE: u32 = 1 << 14;
    /// A comparison that does not accept a NaN, of any kind.
    pub const COMPARED: u32 = 1 << 15;
    /// What was rounded is further from zero than the exact result: C1 of the 387, and FR of POWER. Whoever wants it takes it away before each operation. Those of 32 and
    /// 64 bits that the node works out do not say it.
    pub const GREW: u32 = 1 << 16;
}

/// When a result is seen to be too small.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tiny {
    Before,
    After,
}

/// Which NaN comes out when several go in.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pick {
    /// The first one, whichever its kind.
    First,
    /// The first signalling one, and if there is none the first one.
    SignallingFirst,
    /// The one with the greatest digits, as the 387; a quiet one goes before a signalling one.
    Greatest,
}

/// How a signalling NaN is made quiet.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Quiet {
    /// Its first bit is set.
    Set,
    /// The one of the processor takes its place.
    Default,
    /// Its first bit is cleared and the second one is set: PA-RISC.
    Next,
}

/// Infinity by zero, plus a quiet NaN.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum InfinityByZero {
    /// Invalid, and the NaN of the processor.
    Default,
    /// Invalid, and the NaN that was added.
    Invalid,
    /// The NaN that was added, and nothing happened.
    Nothing,
}

/// What is done with numbers under the normal ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Small {
    Keep,
    /// Those that go in are zeros. The flag `ZEROED_IN` says it.
    Zero,
}

/// What is done with a result under the normal ones.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SmallOut {
    Keep,
    /// Zero if it is small before it is rounded: only underflow is raised (ARM).
    Before,
    /// Zero if it is small as `tiny` says: underflow and inexact are raised (x86).
    Seen,
    /// The same, and only `ZEROED_OUT` says it: whoever translates knows whether its processor raises something then. Under qemu-user MIPS, Alpha, PA-RISC and SH-4 raise nothing.
    Quiet,
}

/// Which whole number comes out where there is none.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum End {
    Least,
    Greatest,
    Zero,
    /// All its bits: -1, or the greatest one without a sign.
    Ones,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Whole {
    pub nan: End,
    pub above: End,
    pub below: End,
}

/// How many digits a result of 80 bits has. How big it may be does not change.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Digits80 {
    All,
    As64,
    As32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Rules {
    pub tiny: Tiny,
    /// The NaN that this processor makes, as `nan` writes it.
    pub nan: u8,
    /// Every NaN that comes out is that one.
    pub only_that_nan: bool,
    /// The first bit of a NaN says that it is signalling and not that it is quiet: PA-RISC, SH-4 and the old MIPS.
    pub set_is_signalling: bool,
    pub quiet: Quiet,
    pub pick: Pick,
    /// With two, the second one is looked at first.
    pub second_first: bool,
    /// With three, in which order they are looked at. In a * b + c they are 0, 1 and 2.
    pub order: [u8; 3],
    pub infinity_by_zero: InfinityByZero,
    pub small_in: Small,
    pub small_out: SmallOut,
    pub signed: Whole,
    pub unsigned: Whole,
    pub digits_80: Digits80,
    /// The patterns of 80 bits that no processor writes since the 387 are invalid. Else they are read as what they would be.
    pub odd_80_invalid: bool,
    /// In 80 bits the exponent 0 is one less than 1, also for normal numbers, and infinity has no digits: the 68881.
    pub low_80: bool,
    /// When a number does not fit in the whole ones, inexact is raised too: S/390.
    pub no_whole_is_inexact: bool,
}

const fn whole(nan: End, above: End, below: End) -> Whole {
    Whole { nan, above, below }
}

/// The NaN of a processor, for `Rules::nan`: its sign, the first six of its digits, and what the rest are.
pub const fn nan(negative: bool, first: u8, rest: bool) -> u8 {
    (negative as u8) << 7 | (first & 63) << 1 | rest as u8
}

impl Rules {
    /// ARM of 32 and 64 bits.
    pub const ARM: Rules = Rules {
        tiny: Tiny::Before,
        nan: nan(false, 0b10_0000, false),
        only_that_nan: false,
        set_is_signalling: false,
        quiet: Quiet::Set,
        pick: Pick::SignallingFirst,
        second_first: false,
        order: [2, 0, 1],
        infinity_by_zero: InfinityByZero::Default,
        small_in: Small::Keep,
        small_out: SmallOut::Keep,
        signed: whole(End::Zero, End::Greatest, End::Least),
        unsigned: whole(End::Zero, End::Greatest, End::Least),
        digits_80: Digits80::All,
        odd_80_invalid: false,
        low_80: false,
        no_whole_is_inexact: false,
    };
    /// The same with its bits FZ and DN.
    pub const ARM_QUICK: Rules = Rules { only_that_nan: true, small_in: Small::Zero, small_out: SmallOut::Before, ..Self::ARM };
    /// SSE, AVX and FMA.
    pub const SSE: Rules = Rules {
        tiny: Tiny::After,
        nan: nan(true, 0b10_0000, false),
        pick: Pick::First,
        order: [0, 1, 2],
        infinity_by_zero: InfinityByZero::Nothing,
        signed: whole(End::Least, End::Least, End::Least),
        unsigned: whole(End::Greatest, End::Greatest, End::Greatest),
        ..Self::ARM
    };
    /// The same with its bits FTZ and DAZ.
    pub const SSE_QUICK: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Seen, ..Self::SSE };
    pub const X87: Rules = Rules { pick: Pick::Greatest, odd_80_invalid: true, ..Self::SSE };
    pub const RISCV: Rules = Rules { tiny: Tiny::After, only_that_nan: true, signed: whole(End::Greatest, End::Greatest, End::Least), unsigned: whole(End::Greatest, End::Greatest, End::Least), ..Self::ARM };
    pub const POWER: Rules = Rules { pick: Pick::First, order: [0, 2, 1], infinity_by_zero: InfinityByZero::Invalid, signed: whole(End::Least, End::Greatest, End::Least), ..Self::ARM };
    /// Its vectors of the old kind (vaddfp, vmaddfp...) with the bit NJ, that is set from the beginning. They raise nothing and go always to the nearest one. The bit NI of FPSCR changes
    /// nothing under qemu-user, and the manual lets each processor do with it as it likes.
    pub const POWER_VECTOR: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Quiet, signed: whole(End::Zero, End::Greatest, End::Least), ..Self::POWER };
    pub const S390: Rules = Rules { order: [0, 1, 2], no_whole_is_inexact: true, signed: whole(End::Least, End::Greatest, End::Least), ..Self::ARM };
    /// MIPS before release 6, unless its FIR says otherwise.
    pub const MIPS: Rules = Rules {
        tiny: Tiny::After,
        nan: nan(false, 0b01_1111, true),
        only_that_nan: true,
        set_is_signalling: true,
        quiet: Quiet::Default,
        signed: whole(End::Greatest, End::Greatest, End::Greatest),
        unsigned: whole(End::Greatest, End::Greatest, End::Greatest),
        ..Self::ARM
    };
    /// The same with its bit FS. Whether what goes in is taken as zero too is left to each processor: under qemu-user it is not.
    /// And there a result is small before it is rounded.
    pub const MIPS_QUICK: Rules = Rules { tiny: Tiny::Before, small_out: SmallOut::Quiet, ..Self::MIPS };
    /// MIPS of release 6, and those before with NAN2008 and ABS2008.
    pub const MIPS_2008: Rules = Rules { tiny: Tiny::After, infinity_by_zero: InfinityByZero::Invalid, ..Self::ARM };
    pub const MIPS_2008_QUICK: Rules = Rules { tiny: Tiny::Before, small_out: SmallOut::Quiet, ..Self::MIPS_2008 };
    pub const LOONGARCH: Rules = Self::MIPS_2008;
    pub const SPARC: Rules = Rules { tiny: Tiny::After, nan: nan(false, 0b11_1111, true), second_first: true, order: [1, 0, 2], signed: whole(End::Greatest, End::Greatest, End::Least), ..Self::ARM };
    /// To whole numbers it goes with `to_turning`.
    pub const ALPHA: Rules = Rules { tiny: Tiny::After, pick: Pick::Greatest, ..Self::ARM };
    /// With DNZ and UNDZ.
    pub const ALPHA_QUICK: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Quiet, ..Self::ALPHA };
    pub const HPPA: Rules = Rules {
        tiny: Tiny::After,
        nan: nan(false, 0b01_0000, false),
        set_is_signalling: true,
        quiet: Quiet::Next,
        signed: whole(End::Greatest, End::Greatest, End::Least),
        ..Self::ARM
    };
    /// With its bit D.
    pub const HPPA_QUICK: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Quiet, ..Self::HPPA };
    pub const SH4: Rules = Rules { signed: whole(End::Greatest, End::Greatest, End::Least), ..Self::MIPS };
    /// With DN. The manual says that small numbers are zeros also when they go in; under qemu-user they are not.
    pub const SH4_QUICK: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Quiet, ..Self::SH4 };
    /// Its conversions to numbers without a sign look at the sign before they round: -0.25 is 0 and invalid. That is for whoever translates.
    pub const HEXAGON: Rules = Rules { nan: nan(true, 0b11_1111, true), only_that_nan: true, signed: whole(End::Ones, End::Greatest, End::Least), unsigned: whole(End::Ones, End::Greatest, End::Zero), ..Self::ARM };
    /// It does not say inexact.
    pub const MICROBLAZE: Rules = Rules { tiny: Tiny::After, nan: nan(true, 0b10_0000, false), only_that_nan: true, signed: whole(End::Greatest, End::Greatest, End::Least), ..Self::ARM };
    pub const OPENRISC: Rules = Rules { pick: Pick::Greatest, signed: whole(End::Greatest, End::Greatest, End::Least), ..Self::ARM };
    /// The low bits of its NaN say why it is one: whoever translates puts them, by the flags from `SIGNALLING` on. Small numbers are always zeros.
    pub const TRICORE: Rules = Rules { small_in: Small::Zero, small_out: SmallOut::Before, only_that_nan: true, ..Self::ARM };
    /// With its bit DN. Without it a small number is an exception, and there is no result.
    pub const RX: Rules = Rules { nan: nan(false, 0b11_1111, true), small_in: Small::Zero, small_out: SmallOut::Before, ..Self::ARM };
    pub const M68K: Rules = Rules { nan: nan(false, 0b11_1111, true), pick: Pick::First, low_80: true, ..Self::ARM };

    pub(crate) const fn precision_80(&self) -> u32 {
        match self.digits_80 {
            Digits80::All => 64,
            Digits80::As64 => 53,
            Digits80::As32 => 24,
        }
    }
}

/// How the numbers of one processor are worked with now, and what has happened.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Env {
    pub flags: u32,
    pub round: Round,
    pub rules: Rules,
}

impl Env {
    pub const fn new(rules: Rules) -> Env {
        Env { flags: 0, round: Round::Even, rules }
    }
    #[inline(always)]
    pub fn raise(&mut self, flags: u32) {
        self.flags |= flags;
    }
    /// The same rules with another rounding, for one operation: its flags are kept here.
    #[inline]
    pub fn with<T>(&mut self, round: Round, what: impl FnOnce(&mut Env) -> T) -> T {
        let before = std::mem::replace(&mut self.round, round);
        let out = what(self);
        self.round = before;
        out
    }
}
