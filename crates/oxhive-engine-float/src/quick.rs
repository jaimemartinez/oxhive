// Public: Knuth, The Art of Computer Programming, volume 2, 4.2.2, theorem B; Handbook of Floating-Point Arithmetic, 4.3 and 5.1
//! The quick ways: `F32` and `F64` are also numbers of the node, whose processor gives the nearest one at once. What it does not give without asking for its
//! flags, which is slow, is worked out here: **what was lost when it rounded**. It is exact, with a few sums or one product of whole numbers.
//!
//! - Nothing lost: exact, and right for any rounding.
//! - Inexact was already raised, and the nearest one is asked for: nobody would notice, so it is not even worked out. Most of the time it is so.
//! - Something lost: inexact. Its side says which is the right one of the two neighbours for the other roundings.
//!
//! All that has something else to say (NaN, infinity, zero, numbers near one of the two ends) goes by the long way, that gives the same bits. So does a tie away from zero.

use crate::format::{Bf16, F16, F16Alt, F32, F64, F80, F128};
use crate::rules::{Env, Round, flag};

/// Each one gives all of the answer, or changes nothing.
pub trait Quick: Sized {
    #[inline(always)]
    fn quick_add(self, _: Self, _: &mut Env) -> Option<Self> {
        None
    }
    #[inline(always)]
    fn quick_mul(self, _: Self, _: &mut Env) -> Option<Self> {
        None
    }
    #[inline(always)]
    fn quick_div(self, _: Self, _: &mut Env) -> Option<Self> {
        None
    }
    #[inline(always)]
    fn quick_sqrt(self, _: &mut Env) -> Option<Self> {
        None
    }
    #[inline(always)]
    fn quick_mul_add(self, _: Self, _: Self, _: &mut Env) -> Option<Self> {
        None
    }
}

impl Quick for F16 {}
impl Quick for F16Alt {}
impl Quick for Bf16 {}
impl Quick for F80 {}
impl Quick for F128 {}

macro_rules! quick {
    ($name:ident, $float:ident, $bits:ident, $signed:ident, $digits:literal, $last:literal, $bias:literal) => {
        impl $name {
            const ONE: $bits = 1 << $digits;

            /// Its exponent, if it is a normal number.
            #[inline(always)]
            fn normal(self) -> Option<i32> {
                let e = (self.0 >> $digits) as i32 & $last;
                (e.wrapping_sub(1) as u32 <= $last - 2).then_some(e)
            }
            #[inline(always)]
            fn whole(self) -> $bits {
                self.0 & (Self::ONE - 1) | Self::ONE
            }
            /// Whether nothing happens but rounding for a result with this exponent, also in its neighbours.
            #[inline(always)]
            fn inside(self) -> Option<i32> {
                let e = (self.0 >> $digits) as i32 & $last;
                (e.wrapping_sub(2) as u32 <= $last - 4).then_some(e)
            }
            /// From the nearest one to the right one. `lost`: more than nothing if the exact one is further from zero than this.
            #[inline(always)]
            fn settle(self, lost: $signed, env: &mut Env) -> Option<Self> {
                if lost == 0 {
                    return Some(self);
                }
                if env.round != Round::Even {
                    return self.other(lost > 0, env);
                }
                env.raise(flag::INEXACT);
                Some(self)
            }
            /// Whether nobody would notice what was lost.
            #[inline(always)]
            fn enough(env: &Env) -> bool {
                env.flags & flag::INEXACT != 0 && env.round == Round::Even
            }
            #[inline]
            fn other(self, further: bool, env: &mut Env) -> Option<Self> {
                let negative = self.0 >> (<$bits>::BITS - 1) != 0;
                let out = match env.round {
                    Round::Away => return None,
                    Round::Even => self.0,
                    Round::Odd | Round::OddInfinite => {
                        if self.0 & 1 == 1 { self.0 } else if further { self.0 + 1 } else { self.0 - 1 }
                    }
                    // Up for a positive one is further from zero, and so is down for a negative one.
                    Round::Up | Round::Down if (env.round == Round::Down) == negative => self.0 + $bits::from(further),
                    _ => self.0 - $bits::from(!further),
                };
                env.raise(flag::INEXACT);
                Some($name(out))
            }
        }

        impl Quick for $name {
            #[inline(always)]
            fn quick_add(self, other: Self, env: &mut Env) -> Option<Self> {
                self.normal()?;
                other.normal()?;
                let (a, b) = ($float::from_bits(self.0), $float::from_bits(other.0));
                let sum = a + b;
                let out = $name(sum.to_bits());
                out.inside()?;
                if Self::enough(env) {
                    return Some(out);
                }
                // What was lost of each one: Knuth proved that this is exact.
                let of_b = sum - a;
                let lost = (a - (sum - of_b)) + (b - of_b);
                if lost == 0.0 {
                    return Some(out);
                }
                out.settle(if (lost > 0.0) == (sum > 0.0) { 1 } else { -1 }, env)
            }
            #[inline(always)]
            fn quick_mul(self, other: Self, env: &mut Env) -> Option<Self> {
                let (e, f) = (self.normal()?, other.normal()?);
                let out = $name(($float::from_bits(self.0) * $float::from_bits(other.0)).to_bits());
                let g = out.inside()?;
                if Self::enough(env) {
                    return Some(out);
                }
                // The exact one has twice the digits, and is less than one unit of the last place away: its last bits say it all.
                let by = (g - e - f + $bias + $digits) as u32;
                let lost = self.whole().wrapping_mul(other.whole()).wrapping_sub(out.whole().wrapping_shl(by));
                out.settle(lost as $signed, env)
            }
            #[inline(always)]
            fn quick_div(self, other: Self, env: &mut Env) -> Option<Self> {
                let (e, f) = (self.normal()?, other.normal()?);
                let out = $name(($float::from_bits(self.0) / $float::from_bits(other.0)).to_bits());
                let g = out.inside()?;
                if Self::enough(env) {
                    return Some(out);
                }
                let by = (e - f - g + $bias + $digits) as u32;
                let lost = self.whole().wrapping_shl(by).wrapping_sub(other.whole().wrapping_mul(out.whole()));
                out.settle(lost as $signed, env)
            }
            #[inline(always)]
            fn quick_sqrt(self, env: &mut Env) -> Option<Self> {
                let e = self.normal()?;
                if self.0 >> (<$bits>::BITS - 1) != 0 {
                    return None;
                }
                let out = $name($float::from_bits(self.0).sqrt().to_bits());
                let g = out.inside()?;
                if Self::enough(env) {
                    return Some(out);
                }
                let by = (e - 2 * g + $bias + $digits) as u32;
                let lost = self.whole().wrapping_shl(by).wrapping_sub(out.whole().wrapping_mul(out.whole()));
                out.settle(lost as $signed, env)
            }
            #[inline(always)]
            fn quick_mul_add(self, b: Self, c: Self, env: &mut Env) -> Option<Self> {
                $name::fused(self, b, c, env)
            }
        }
    };
}
quick!(F32, f32, u32, i32, 23, 255, 127);
quick!(F64, f64, u64, i64, 52, 2047, 1023);

impl F32 {
    /// In 64 bits the product is exact. The sum is rounded there to the one that ends in 1, and that one rounds as the exact one would.
    #[inline(always)]
    fn fused(a: F32, b: F32, c: F32, env: &mut Env) -> Option<F32> {
        a.normal()?;
        b.normal()?;
        c.normal()?;
        let wide = |x: F32| f64::from(f32::from_bits(x.0));
        let (product, c) = (wide(a) * wide(b), wide(c));
        let mut sum = product + c;
        let of_c = sum - product;
        let lost = (product - (sum - of_c)) + (c - of_c);
        if lost != 0.0 && sum.to_bits() & 1 == 0 {
            sum = f64::from_bits(if (lost > 0.0) == (sum > 0.0) { sum.to_bits() + 1 } else { sum.to_bits() - 1 });
        }
        let out = sum as f32;
        let near = f64::from(out);
        let out = F32(out.to_bits());
        out.inside()?;
        if near == sum {
            return Some(out);
        }
        out.settle(if sum.abs() > near.abs() { 1 } else { -1 }, env)
    }
}

/// Whether the node adds a product in one step. If it does not the answer would be the same, but slower than ours.
#[inline(always)]
fn in_one_step() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::arch::is_x86_feature_detected!("fma");
    #[cfg(not(target_arch = "x86_64"))]
    return cfg!(target_arch = "aarch64");
}

impl F64 {
    /// What is lost of a product that is added cannot be known in a few steps, but if inexact was already raised nobody asks: most of the time it was.
    #[inline(always)]
    fn fused(a: F64, b: F64, c: F64, env: &mut Env) -> Option<F64> {
        if !Self::enough(env) || !in_one_step() {
            return None;
        }
        a.normal()?;
        b.normal()?;
        c.normal()?;
        let out = F64(f64::from_bits(a.0).mul_add(f64::from_bits(b.0), f64::from_bits(c.0)).to_bits());
        out.inside()?;
        Some(out)
    }
}
