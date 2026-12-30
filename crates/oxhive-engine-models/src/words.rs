// Spec: docs/engine-specs/cpu-models.md
//! Where each feature is: a bit of a register of a leaf of CPUID, or of a register of the processor.

use crate::data::{COUNT, WORDS};
use std::fmt;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reg {
    Eax,
    Ebx,
    Ecx,
    Edx,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum At {
    /// The leaf, its subleaf, and which of the four.
    Leaf(u32, u32, Reg),
    Msr(u32),
}
pub(crate) struct Word {
    pub at: At,
    /// Each bit that has a name; the first is the one that is said.
    pub names: &'static [(u8, &'static [&'static str])],
}

impl fmt::Display for At {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            At::Leaf(leaf, _, reg) => write!(f, "CPUID.{leaf:02X}H:{}", ["EAX", "EBX", "ECX", "EDX"][*reg as usize]),
            At::Msr(n) => write!(f, "MSR({n:X}H)"),
        }
    }
}

/// The place of a word in the table. In a constant, so that one that is not there does not compile.
pub(crate) const fn at(which: At) -> usize {
    let mut n = 0;
    while n < COUNT {
        let same = match (WORDS[n].at, which) {
            (At::Leaf(a, b, c), At::Leaf(x, y, z)) => a == x && b == y && c as u8 == z as u8,
            (At::Msr(a), At::Msr(x)) => a == x,
            _ => false,
        };
        if same {
            return n;
        }
        n += 1;
    }
    panic!("there is no such word")
}

/// The features of a processor, or those that can be given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Words(pub(crate) [u64; COUNT]);

impl Default for Words {
    fn default() -> Words {
        Words([0; COUNT])
    }
}

impl Words {
    pub(crate) fn of(pairs: &[(u8, u64)]) -> Words {
        let mut out = Words::default();
        pairs.iter().for_each(|(n, bits)| out.0[usize::from(*n)] |= bits);
        out
    }
    /// All the features of those names. The names that are none are left out.
    pub fn named(names: &[&str]) -> Words {
        let mut out = Words::default();
        names.iter().flat_map(|n| bits(n)).for_each(|(w, b)| out.0[w] |= b);
        out
    }
    /// What is in a register.
    pub fn get(&self, which: At) -> u64 {
        WORDS.iter().position(|w| w.at == which).map_or(0, |n| self.0[n])
    }
    pub(crate) fn low(&self, n: usize) -> u32 {
        self.0[n] as u32
    }
    pub fn has(&self, name: &str) -> bool {
        bits(name).any(|(w, b)| self.0[w] & b != 0)
    }
    pub(crate) fn set(&mut self, name: &str, on: bool) {
        bits(name).for_each(|(w, b)| if on { self.0[w] |= b } else { self.0[w] &= !b });
    }
    /// The first name of each one that is on, in their order.
    pub fn names(&self) -> Vec<&'static str> {
        let mut out: Vec<&str> = Vec::new();
        for (w, word) in WORDS.iter().enumerate() {
            for (bit, names) in word.names {
                if self.0[w] >> bit & 1 != 0 && !out.contains(&names[0]) {
                    out.push(names[0]);
                }
            }
        }
        out
    }
}

/// Every bit that a name turns on, by its word: two of them have two.
pub(crate) fn bits(name: &str) -> impl Iterator<Item = (usize, u64)> + '_ {
    WORDS.iter().enumerate().flat_map(move |(w, word)| word.names.iter().filter(move |(_, names)| names.contains(&name)).map(move |(bit, _)| (w, 1 << bit)))
}
/// Whether that is the name of a feature.
pub fn is_feature(name: &str) -> bool {
    bits(name).next().is_some()
}
/// The bits of a word that have a name.
pub(crate) fn known(w: usize) -> u64 {
    WORDS[w].names.iter().fold(0, |all, (bit, _)| all | 1 << bit)
}
/// `CPUID.07H:EBX.avx2 [bit 5]`, for each bit that has a name.
pub(crate) fn said(w: usize, bits: u64) -> impl Iterator<Item = String> {
    WORDS[w].names.iter().filter(move |(bit, _)| bits >> bit & 1 != 0).map(move |(bit, names)| format!("{}.{} [bit {bit}]", WORDS[w].at, names[0]))
}
/// Which word it is, if it has names.
pub(crate) fn place(which: At) -> Option<usize> {
    WORDS.iter().position(|w| w.at == which)
}
/// The first name of each of these bits.
pub(crate) fn called(w: usize, bits: u64) -> impl Iterator<Item = &'static str> {
    WORDS[w].names.iter().filter(move |(bit, _)| bits >> bit & 1 != 0).map(|(_, names)| names[0])
}
/// The bits of a register that are a feature.
pub(crate) fn named_in(which: At) -> u64 {
    WORDS.iter().position(|w| w.at == which).map_or(0, known)
}
/// A version of machine, and what it changes: whose, what and how it is.
pub(crate) type Changes = ((u8, u8), &'static [(&'static str, &'static str, &'static str)]);
