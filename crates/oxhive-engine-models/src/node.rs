// Spec: docs/engine-specs/cpu-models.md
// Spec: docs/engine-specs/kvm.md
// Public: Documentation/virt/kvm/api.rst of Linux, KVM_GET_SUPPORTED_CPUID and KVM_GET_MSRS; Intel SDM volume 3, appendix A
//! What this computer can give to a guest: what the kernel says, and what the engine adds or takes away.

use crate::data::{COUNT, TRANSLATED, WORDS};
use crate::processor::{Chip, EXT_EDX, ONE_EDX, REPEATED};
use crate::words::{At, Reg::*, Words, at};

/// One answer of CPUID.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Leaf {
    pub leaf: u32,
    pub sub: u32,
    /// EAX, EBX, ECX and EDX.
    pub regs: [u32; 4],
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Node {
    /// It is the kernel who runs the guest, and not a translator.
    pub(crate) kvm: bool,
    /// What the kernel offers, as it says it.
    pub(crate) offered: Vec<Leaf>,
    /// What the processor of the computer says of itself.
    pub(crate) own: Vec<Leaf>,
    pub(crate) gives: Words,
    pub(crate) msrs: Vec<(u32, u64)>,
    pub(crate) tsc_khz: Option<u32>,
    pub(crate) lmce: bool,
}

/// What the kernel and the processor of the computer say.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Kernel {
    /// KVM_GET_SUPPORTED_CPUID. It has the tiles of AMX only after asking for them with ARCH_REQ_XCOMP_GUEST_PERM (Documentation/arch/x86/xstate.rst).
    pub offered: Vec<Leaf>,
    /// What CPUID says here to a program.
    pub own: Vec<Leaf>,
    /// Each register of KVM_GET_MSR_FEATURE_INDEX_LIST with its value.
    pub msrs: Vec<(u32, u64)>,
    /// KVM_CAP_TSC_DEADLINE_TIMER.
    pub deadline: bool,
    /// The machine keeps the processor while it waits (`cpu-pm=on`), and KVM_CAP_X86_DISABLE_EXITS lets MWAIT through.
    pub waits: bool,
    /// KVM_GET_TSC_KHZ.
    pub tsc_khz: Option<u32>,
    /// Bit 27 of KVM_X86_GET_MCE_CAP_SUPPORTED: MCG_LMCE_P.
    pub lmce: bool,
}

const IA32_BIOS_SIGN_ID: u32 = 0x8b;
/// IA32_VMX_PROCBASED_CTLS2.
const SECOND_CONTROLS: u32 = 0x48b;
const IA32_ARCH_CAPABILITIES: u32 = 0x10a;

fn find(all: &[Leaf], leaf: u32, sub: u32) -> [u32; 4] {
    all.iter().find(|l| (l.leaf, l.sub) == (leaf, sub)).map_or([0; 4], |l| l.regs)
}

/// The processors of Intel whose memory by transactions does not work.
fn transactions_fail(own: &[Leaf]) -> bool {
    let [_, b, c, d] = find(own, 0, 0);
    let a = find(own, 1, 0)[0];
    let (family, model, stepping) = ((a >> 8 & 15) + (a >> 20 & 0xff), a >> 4 & 15 | a >> 12 & 0xf0, a & 15);
    [b, d, c] == [0x756e_6547, 0x4965_6e69, 0x6c65_746e] && family == 6 && (matches!(model, 60 | 69 | 70) || model == 63 && stepping < 4)
}

impl Node {
    /// One where the kernel runs the guests.
    pub fn kvm(kernel: Kernel, chip: Chip) -> Node {
        let Kernel { offered, own, msrs, deadline, waits, tsc_khz, lmce } = kernel;
        let mut gives = Words::default();
        for (n, w) in WORDS.iter().enumerate() {
            gives.0[n] = match w.at {
                At::Leaf(leaf, sub, reg) => find(&offered, leaf, sub)[reg as usize].into(),
                At::Msr(m) => {
                    let value = msrs.iter().find(|x| x.0 == m).map_or(0, |x| x.1);
                    // Those of controls have in their high half which ones can be on (A.3).
                    if matches!(m, 0x48b | 0x48d..=0x490) { value >> 32 } else { value }
                }
            };
        }
        // The kernel of Intel does not say the marks of leaf 1 that AMD repeats. They have no name, so only a processor with all that there is, moved or not, has them.
        gives.0[EXT_EDX] |= gives.0[ONE_EDX] & REPEATED;
        // What the engine does by itself, or needs nothing here.
        ["hypervisor", "arat", "topoext", "ht", "mtrr", "pat", "mce", "mca", "kvm-hint-dedicated"].iter().for_each(|f| gives.set(f, true));
        // An error of memory goes to a guest of AMD with them, and it is the engine who sends it.
        gives.set("overflow-recov", true);
        gives.set("succor", true);
        gives.set("tsc-deadline", deadline && chip != Chip::Engine);
        // They only say that something is fast, or is not a fault: true if it is so here, though the kernel does not know them.
        for f in ["erms", "fsrm", "fzrm", "fsrs", "fsrc", "mcdt-no"] {
            let here = crate::words::bits(f).any(|(w, b)| match WORDS[w].at {
                At::Leaf(leaf, sub, reg) => u64::from(find(&own, leaf, sub)[reg as usize]) & b != 0,
                At::Msr(_) => false,
            });
            if here {
                gives.set(f, true);
            }
        }
        if waits {
            gives.set("monitor", true);
        }
        // If nothing of these can be got out of its buffers, there is nothing to clear, and a guest that comes from another computer can be told that it is cleared.
        if ["mds-no", "taa-no", "sbdr-ssdp-no", "fbsdp-no", "psdp-no"].iter().all(|f| gives.has(f)) {
            gives.set("fb-clear", true);
        }
        // A kernel that does not say what VMX has of these.
        if !msrs.iter().any(|m| m.0 == SECOND_CONTROLS) {
            for (of, control) in [("xsaves", "vmx-xsaves"), ("rdrand", "vmx-rdrand-exit"), ("invpcid", "vmx-invpcid-exit"), ("rdseed", "vmx-rdseed-exit"), ("rdtscp", "vmx-rdtscp-exit")] {
                if gives.has(of) {
                    gives.set(control, true);
                }
            }
        }
        if transactions_fail(&own) {
            gives.set("hle", false);
            gives.set("rtm", false);
        }
        if chip == Chip::Engine {
            gives.set("x2apic", false);
            gives.set("kvm-pv-unhalt", false);
        }
        gives.set("kvm-msi-ext-dest-id", chip == Chip::Split);
        if !msrs.iter().any(|m| m.0 == IA32_ARCH_CAPABILITIES) {
            gives.set("arch-capabilities", false);
        }
        Node { kvm: true, offered, own, gives, msrs, tsc_khz, lmce }
    }
    /// One that translates, with what its translator knows: that of the program that is taken as the model, without another.
    pub fn translated(gives: Option<Words>) -> Node {
        Node { kvm: false, offered: Vec::new(), own: Vec::new(), gives: gives.unwrap_or_else(|| Words::of(TRANSLATED)), msrs: Vec::new(), tsc_khz: None, lmce: false }
    }
    /// The same node, with what the processor of the computer says of itself: one that translates needs it only for `host-cache-info`.
    pub fn knowing(mut self, own: Vec<Leaf>) -> Node {
        self.own = own;
        self
    }
    /// All that it can give.
    pub fn gives(&self) -> &Words {
        &self.gives
    }
    pub(crate) fn offers(&self, leaf: u32, sub: u32) -> [u32; 4] {
        find(&self.offered, leaf, sub)
    }
    pub(crate) fn says(&self, leaf: u32, sub: u32) -> [u32; 4] {
        find(&self.own, leaf, sub)
    }
    /// The bits of its physical addresses.
    pub(crate) fn address_bits(&self) -> u32 {
        match self.says(0x8000_0008, 0)[0] & 0xff {
            0 => 36,
            n => n,
        }
    }
    pub(crate) fn microcode(&self) -> Option<u64> {
        self.msrs.iter().find(|m| m.0 == IA32_BIOS_SIGN_ID).map(|m| m.1)
    }
    pub(crate) fn vendor(&self) -> [u8; 12] {
        let [_, b, c, d] = self.says(0, 0);
        letters(&[b, d, c]).try_into().unwrap_or_default()
    }
    /// Its family, its model and its stepping.
    pub(crate) fn kind(&self) -> [u32; 3] {
        let a = self.says(1, 0)[0];
        [(a >> 8 & 0xf) + (a >> 20 & 0xff), a >> 4 & 0xf | a >> 12 & 0xf0, a & 0xf]
    }
    /// The bits of the words that are of a feature that it gives, for every word.
    pub(crate) fn lacks(&self, wanted: &Words) -> Words {
        let mut out = Words::default();
        (0..COUNT).for_each(|n| out.0[n] = wanted.0[n] & !self.gives.0[n]);
        out
    }
    /// The components of XSAVE that it gives.
    pub(crate) fn components(&self) -> u64 {
        const LOW: usize = at(At::Leaf(0xd, 0, Eax));
        const HIGH: usize = at(At::Leaf(0xd, 0, Edx));
        const OWN: usize = at(At::Leaf(0xd, 1, Ecx));
        self.gives.0[LOW] | self.gives.0[HIGH] << 32 | self.gives.0[OWN]
    }
}

fn letters(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_le_bytes()).collect()
}
/// The name that a processor gives to itself, from leaves 8000_0002 to 8000_0004.
pub fn brand(own: &[Leaf]) -> String {
    let all: Vec<u32> = (0x8000_0002..=0x8000_0004).flat_map(|l| find(own, l, 0)).collect();
    String::from_utf8_lossy(&letters(&all)).trim_end_matches('\0').to_string()
}
