// Spec: docs/engine-specs/cpu-models.md
// Spec: docs/engine-specs/kvm.md
//! What a move between two computers asks of a processor: that the guest sees the same in both. The one where it runs says what it shows; the other makes its own from the same text and looks at each bit.
//!
//! The registers of features are not only what the guest reads. The kernel obeys them (IA32_ARCH_CAPABILITIES, those of VMX), and a value that the other kernel does not take ends the move when the machine is already stopped. So it is
//! known before anything is sent.
use crate::node::Leaf;
use crate::words::{At, Reg};
use crate::{Processor, words};
use std::collections::BTreeMap;

/// What a guest sees of its processors: the answers of CPUID of the first one, and its registers of features.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Shown {
    pub leaves: Vec<Leaf>,
    pub registers: Vec<(u32, u64)>,
}

/// What is not the same.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Differs {
    /// The guest would lose something that it saw, or that it uses.
    pub stops: Vec<String>,
    /// It may see it, and nothing depends on it.
    pub seen: Vec<String>,
}

/// The number of its microcode, which guests only read to know which faults they have.
const MICROCODE: u32 = 0x8b;

impl Processor {
    pub fn shown(&self) -> Shown {
        Shown { leaves: self.entries(0).iter().map(|e| e.leaf).collect(), registers: self.registers() }
    }
}

/// The bits that are in one and not in the other, by their names if they have them, and if not by their place.
fn names(at: At, there: u64, here: u64, out: &mut Vec<String>) {
    let bits = here ^ there;
    let named = bits & words::named_in(at);
    if let Some(w) = words::place(at) {
        out.extend(words::called(w, named & there).map(|name| format!("{name} is not here")));
        out.extend(words::called(w, named & here).map(|name| format!("{name} is here and not there")));
    }
    if bits != named {
        out.push(format!("{at} is {there:#x} there and {here:#x} here"));
    }
}

impl Shown {
    /// What `here`, the one that would go on with the guest, does not show as this one does.
    pub fn differs(&self, here: &Shown) -> Differs {
        let mut out = Differs::default();
        let all = |s: &Shown| s.leaves.iter().map(|l| ((l.leaf, l.sub), l.regs)).collect::<BTreeMap<_, _>>();
        let (a, b) = (all(self), all(here));
        let mut both: Vec<_> = a.keys().chain(b.keys()).copied().collect();
        both.sort_unstable();
        both.dedup();
        for (leaf, sub) in both {
            // A leaf that is all zeros is not given, and it is the same.
            let of = |m: &BTreeMap<_, [u32; 4]>| m.get(&(leaf, sub)).copied().unwrap_or_default();
            for ((reg, x), y) in [Reg::Eax, Reg::Ebx, Reg::Ecx, Reg::Edx].into_iter().zip(of(&a)).zip(of(&b)) {
                if x != y {
                    names(At::Leaf(leaf, sub, reg), x.into(), y.into(), &mut out.stops);
                }
            }
        }
        let all = |s: &Shown| s.registers.iter().copied().collect::<BTreeMap<_, _>>();
        let (a, b) = (all(self), all(here));
        for (m, x) in &a {
            match b.get(m) {
                Some(y) if x == y => {}
                Some(y) if *m == MICROCODE => out.seen.push(format!("the microcode says {x:#x} there and {y:#x} here")),
                Some(y) => names(At::Msr(*m), *x, *y, &mut out.stops),
                None => out.stops.push(format!("the register {m:#x} is not here")),
            }
        }
        out.stops.extend(b.keys().filter(|m| !a.contains_key(m)).map(|m| format!("the register {m:#x} is here and not there")));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::*;

    const MACHINE: Machine = Machine { version: (10, 0), small: false, chip: Chip::Kernel, places: Places::ONE, keeps_waiting: false };

    /// A computer with KVM, whose processor has or lacks something.
    fn node(seven: [u32; 4], capabilities: u64, microcode: u64) -> Node {
        let leaf = |leaf, regs| Leaf { leaf, sub: 0, regs };
        let own = vec![leaf(0, [0x16, 0x756e_6547, 0x6c65_746e, 0x4965_6e69]), leaf(1, [0x0005_0657, 0, 0, 0]), leaf(0x8000_0008, [0x302e, 0, 0, 0])];
        let offered = vec![own[0], leaf(1, [0x0005_0657, 0, 0xfffa_3203, 0x1f8b_fbff]), leaf(7, seven), leaf(0x8000_0000, [0x8000_0008, 0, 0, 0]), leaf(0x8000_0001, [0, 0, 0x121, 0x2c10_0800])];
        Node::kvm(Kernel { offered, own, msrs: vec![(0x8b, microcode), (0x10a, capabilities)], deadline: true, ..Kernel::default() }, Chip::Kernel)
    }
    fn shown(text: &str, node: &Node) -> Shown {
        processor(text, &MACHINE, node).unwrap().shown()
    }

    #[test]
    fn two_that_are_the_same_and_two_that_are_not() {
        // Bit 28 is AVX512CD, which needs no other: 5 of the capabilities is MDS_NO.
        let all = [0, 0xd19f_4fbb, 0, 0xac00_0400];
        let new = node(all, 0x2b, 0x1_0000_0000);
        let old = node([0, all[1] & !(1 << 19), 0, all[3]], 0x0b, 0x2_0000_0000);
        for text in ["qemu64", "Nehalem", "host"] {
            assert_eq!(shown(text, &new).differs(&shown(text, &new)), Differs::default());
        }
        // A model that both can give is the same in both; one that is of each computer is not.
        assert_eq!(shown("Nehalem", &new).differs(&shown("Nehalem", &old)).stops, Vec::<String>::new());
        let d = shown("host", &new).differs(&shown("host", &old));
        assert!(d.stops.contains(&"adx is not here".to_string()) && d.stops.contains(&"mds-no is not here".to_string()), "{d:?}");
        assert!(d.seen.len() == 1 && d.seen[0].contains("microcode"), "{d:?}");
        let back = shown("host", &old).differs(&shown("host", &new));
        assert!(back.stops.contains(&"adx is here and not there".to_string()), "{back:?}");
    }

    #[test]
    fn what_has_no_name_and_what_is_missing() {
        let one = Shown { leaves: vec![Leaf { leaf: 0x15, sub: 0, regs: [2, 0, 0, 0] }], registers: vec![(0x345, 0x2000), (0x8b, 1)] };
        let d = one.differs(&Shown { registers: vec![(0x8b, 1), (0xcf, 1)], ..Shown::default() });
        assert_eq!(d.stops.len(), 3);
        assert!(d.stops[1] == "the register 0x345 is not here" && d.stops[2] == "the register 0xcf is here and not there", "{d:?}");
    }
}
