// From: hw/ppc/spapr_caps.c
// Spec: docs/engine-specs/pseries-machine.md
//
// Release 10.0.16 of QEMU.
//
// QEMU PowerPC pSeries Logical Partition capabilities handling
//
// Copyright (c) 2017 David Gibson, Red Hat Inc.
//
// Permission is hereby granted, free of charge, to any person obtaining a copy
// of this software and associated documentation files (the "Software"), to deal
// in the Software without restriction, including without limitation the rights
// to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
// copies of the Software, and to permit persons to whom the Software is
// furnished to do so, subject to the following conditions:
//
// The above copyright notice and this permission notice shall be included in
// all copies or substantial portions of the Software.
//
// THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
// IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
// FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL
// THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
// LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
// OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
// THE SOFTWARE.
//! What a `pseries` machine lets its guest use, and what it says of the faults of its processors: the options `cap-...`.
use super::cpus::{Level, Model};
use super::{Version, bad};
use oxhive_engine_base::{Opt, Options, Refused};

/// Of `cfpc` and `sbbc`, and of `ibs`.
const FAULT: &[&str] = &["broken", "workaround", "fixed"];
const BRANCH: &[&str] = &["broken", "workaround", "fixed-ibs", "fixed-ccd", "fixed-na"];

/// Each one by its number in [`ALL`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cap {
    Htm,
    Vsx,
    Dfp,
    Cfpc,
    Sbbc,
    Ibs,
    HptMaxPageSize,
    NestedHv,
    LargeDecr,
    CcfAssist,
    Fwnmi,
    RptInvalidate,
    AilMode3,
    NestedPapr,
    Dawr1,
}

enum Is {
    Yes,
    Word(&'static [&'static str]),
    /// A power of two, by its exponent.
    Size,
}

pub const HOW_MANY: usize = 15;
macro_rules! caps {
    ($($cap:ident $name:literal $is:expr, $kind:literal, $about:literal;)*) => {
        const ALL: [(Cap, &str, Is); HOW_MANY] = [$((Cap::$cap, concat!("cap-", $name), $is)),*];
        pub const OPTIONS: [Opt; HOW_MANY] = [$(Opt { name: concat!("cap-", $name), kind: $kind, about: $about }),*];
    };
}
caps! {
    Htm "htm" Is::Yes, "yes", "Allow Hardware Transactional Memory (HTM)";
    Vsx "vsx" Is::Yes, "yes", "Allow Vector Scalar Extensions (VSX)";
    Dfp "dfp" Is::Yes, "yes", "Allow Decimal Floating Point (DFP)";
    Cfpc "cfpc" Is::Word(FAULT), "text", "Cache Flush on Privilege Change (broken, workaround, fixed)";
    Sbbc "sbbc" Is::Word(FAULT), "text", "Speculation Barrier Bounds Checking (broken, workaround, fixed)";
    Ibs "ibs" Is::Word(BRANCH), "text", "Indirect Branch Speculation (broken, workaround, fixed-ibs, fixed-ccd, fixed-na)";
    HptMaxPageSize "hpt-max-page-size" Is::Size, "size", "Maximum page size for Hash Page Table guests";
    NestedHv "nested-hv" Is::Yes, "yes", "Allow Nested KVM-HV";
    LargeDecr "large-decr" Is::Yes, "yes", "Allow Large Decrementer";
    CcfAssist "ccf-assist" Is::Yes, "yes", "Count Cache Flush Assist via HW Instruction";
    Fwnmi "fwnmi" Is::Yes, "yes", "Implements PAPR FWNMI option";
    RptInvalidate "rpt-invalidate" Is::Yes, "yes", "Allow H_RPT_INVALIDATE";
    AilMode3 "ail-mode-3" Is::Yes, "yes", "Alternate Interrupt Location (AIL) mode 3 support";
    NestedPapr "nested-papr" Is::Yes, "yes", "Allow Nested HV (PAPR API)";
    Dawr1 "dawr1" Is::Yes, "yes", "Allow 2nd Data Address Watchpoint Register (DAWR1)";
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Caps([u8; HOW_MANY]);

impl Caps {
    pub fn get(&self, cap: Cap) -> u8 {
        self.0[cap as usize]
    }
    pub fn has(&self, cap: Cap) -> bool {
        self.get(cap) != 0
    }
    /// What a machine of that version has with that processor, if nobody says anything.
    pub fn of(version: Version, model: &Model) -> Caps {
        let after = |v: Version| u8::from(version > v);
        let fault = after(Version(3, 1));
        let mut c = Caps([0, 1, 1, fault, fault, fault, 16, 0, after(Version(3, 1)), after(Version(4, 2)), after(Version(4, 2)), 0, 1, 0, 1]);
        let mut off = |all: &[Cap]| all.iter().for_each(|cap| c.0[*cap as usize] = 0);
        if model.level < Level::V3_1 {
            off(&[Cap::Dawr1]);
        }
        if model.level < Level::V3_0 {
            off(&[Cap::LargeDecr]);
        }
        if model.level < Level::V2_07 {
            off(&[Cap::Htm, Cap::Cfpc, Cap::AilMode3]);
        }
        if model.level < Level::V2_06Plus {
            off(&[Cap::Sbbc]);
        }
        if model.level < Level::V2_06 {
            off(&[Cap::Vsx, Cap::Dfp, Cap::Ibs]);
        }
        c
    }
    /// Those, with what a person asks for.
    pub fn with(mut self, o: &Options, model: &Model) -> Result<Caps, Refused> {
        for (cap, name, is) in &ALL {
            let short = name.trim_start_matches("cap-");
            let value = match is {
                Is::Yes => o.yes(name)?.map(u8::from),
                Is::Word(all) => match o.text(name) {
                    None => None,
                    Some("?") => return bad(format!("{short}: {}", all.join(", "))),
                    Some(t) => Some(all.iter().position(|w| w.eq_ignore_ascii_case(t)).ok_or_else(|| Refused::new(format!("Invalid capability mode \"{t}\" for cap-{short}")))? as u8),
                },
                Is::Size => match o.text(name).map(|t| size(t).ok_or_else(|| Refused::new(format!("Parameter '{name}' expects a size")))).transpose()? {
                    None => None,
                    Some(n) if n.is_power_of_two() => Some(n.trailing_zeros() as u8),
                    Some(_) => return bad(format!("cap-{short} must be a power of 2")),
                },
            };
            if let Some(v) = value {
                self.0[*cap as usize] = v;
            }
        }
        if self.get(Cap::HptMaxPageSize) < 12 {
            return bad("Require at least 4kiB hpt-max-page-size");
        }
        let lacks = |cap: Cap, least: Level| self.has(cap) && model.level < least;
        if lacks(Cap::Vsx, Level::V2_06) {
            return bad("VSX support not available\nTry appending -machine cap-vsx=off");
        }
        if lacks(Cap::Dfp, Level::V2_06) {
            return bad("DFP support not available\nTry appending -machine cap-dfp=off");
        }
        if lacks(Cap::NestedHv, Level::V3_0) {
            return bad("Nested-HV only supported on POWER9 and later\nTry appending -machine cap-nested-hv=off");
        }
        if lacks(Cap::Dawr1, Level::V3_1) {
            return bad("DAWR1 supported only on POWER10 and later CPUs\nTry appending -machine cap-dawr1=off");
        }
        Ok(self)
    }
}

/// A number, and perhaps the letter of its unit.
fn size(text: &str) -> Option<u64> {
    let units = ["b", "k", "m", "g", "t"];
    let (digits, shift) = match text.char_indices().next_back()? {
        (at, letter) if !letter.is_ascii_digit() => (&text[..at], units.iter().position(|u| u.eq_ignore_ascii_case(&letter.to_string()))? * 10),
        _ => (text, 0),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}
