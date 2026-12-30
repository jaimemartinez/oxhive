// Public: Intel SDM volume 2, CPUID; AMD APM volume 3, appendix E; Documentation/virt/kvm/x86/cpuid.rst of Linux
//! The leaves of CPUID of a processor that is like the one of the node. The models that a person can choose are of another part (docs/engine-specs/cpu-models.md): this is what there is until then, and what puts in the leaves
//! the number of each processor.
use crate::refused;
use kvm_bindings::{KVM_CPUID_FLAG_SIGNIFCANT_INDEX, KVM_MAX_CPUID_ENTRIES, Msrs, kvm_cpuid_entry2, kvm_msr_entry};
use kvm_ioctls::{Cap, Kvm};
use oxhive_engine_base::Refused;

pub type Leaf = kvm_cpuid_entry2;

/// The first address that no processor of this node can reach. The kernel takes no memory from there on.
pub fn beyond(kvm: &Kvm) -> Result<u64, Refused> {
    let all = kvm.get_supported_cpuid(KVM_MAX_CPUID_ENTRIES).map_err(refused("what the processors of this node have"))?;
    // One that does not say it has 36 bits, and none has more than 52.
    let bits = all.as_slice().iter().find(|l| l.function == 0x8000_0008).map_or(36, |l| l.eax & 0xff);
    Ok(1 << bits.clamp(32, 52))
}

/// All that this node can give, for the processor `id` of `count`, that are cores of one package.
pub fn like_the_node(kvm: &Kvm, id: u32, count: u32) -> Result<Vec<Leaf>, Refused> {
    let all = kvm.get_supported_cpuid(KVM_MAX_CPUID_ENTRIES).map_err(refused("what the processors of this node have"))?;
    let mut leaves = all.as_slice().to_vec();
    numbered(&mut leaves, id, count, kvm.check_extension(Cap::TscDeadlineTimer));
    Ok(leaves)
}

/// One leaf as the kernel takes it. `indexed`: it has others inside, and this is one of them.
pub fn leaf([function, index, eax, ebx, ecx, edx]: [u32; 6], indexed: bool) -> Leaf {
    Leaf { function, index, flags: if indexed { KVM_CPUID_FLAG_SIGNIFCANT_INDEX } else { 0 }, eax, ebx, ecx, edx, ..Default::default() }
}

/// What this node can give, for whoever makes a model of it.
pub struct Offer {
    /// What the kernel offers: KVM_GET_SUPPORTED_CPUID.
    pub leaves: Vec<Leaf>,
    /// The registers that tell what a processor can do, with what the kernel offers in each one.
    pub registers: Vec<(u32, u64)>,
    pub deadline: bool,
    /// What it can do of machine check, as IA32_MCG_CAP says it.
    pub checks: u64,
}

impl Offer {
    /// With `tiles` it asks first for those of AMX for the whole program, and that is of no use once there is a processor.
    pub(crate) fn of(kvm: &Kvm, tiles: bool) -> Result<Offer, Refused> {
        if tiles && !crate::sys::tiles() {
            // As the original: the model goes on without them, and says so as of any other thing that the node lacks.
            eprintln!("the kernel does not let a guest have the tiles of AMX");
        }
        let names = kvm.get_msr_feature_index_list().map_err(refused("which registers tell what a processor can do"))?;
        let mut registers = Vec::new();
        // One by one: it stops at the first that it cannot read.
        for index in names.as_slice() {
            let mut one = Msrs::from_entries(&[kvm_msr_entry { index: *index, ..Default::default() }]).map_err(|_| Refused::new("KVM: too many registers"))?;
            if kvm.get_msrs(&mut one).is_ok_and(|n| n == 1) {
                registers.extend(one.as_slice().first().map(|m| (m.index, m.data)));
            }
        }
        Ok(Offer {
            leaves: kvm.get_supported_cpuid(KVM_MAX_CPUID_ENTRIES).map_err(refused("what the processors of this node have"))?.as_slice().to_vec(),
            registers,
            deadline: kvm.check_extension(Cap::TscDeadlineTimer),
            checks: crate::sys::checks(kvm).map_err(refused("what it has of machine check"))?,
        })
    }
}

/// What the processor of the node says of itself to a program: the leaf, the one inside of it, and EAX, EBX, ECX and EDX. Without those that are all zeros.
pub fn own() -> Vec<[u32; 6]> {
    let ask = |leaf, sub| {
        let r = std::arch::x86_64::__cpuid_count(leaf, sub);
        [leaf, sub, r.eax, r.ebx, r.ecx, r.edx]
    };
    let mut out = Vec::new();
    for first in [0u32, 0x8000_0000] {
        let last = ask(first, 0)[2].clamp(first, first + 0x40);
        for leaf in first..=last {
            let subs = match leaf {
                4 | 0x8000_001d => 8,
                7 => 3,
                0xb => 4,
                0xd => 64,
                // As many pieces of memory for enclaves as this computer may have.
                0x12 => 10,
                _ => 1,
            };
            out.extend((0..subs).map(|sub| ask(leaf, sub)).filter(|r| r[2..] != [0; 4]));
        }
    }
    out
}

fn numbered(leaves: &mut Vec<Leaf>, id: u32, count: u32, deadline: bool) {
    let count = count.max(1);
    let bits = count.next_power_of_two().trailing_zeros();
    // The places of the node are not those of the guest.
    leaves.retain(|l| !matches!(l.function, 0xb | 0x1f));
    for l in leaves.iter_mut() {
        match l.function {
            1 => {
                l.ebx = l.ebx & 0xffff | count.min(255) << 16 | id << 24;
                // A machine inside of the machine is of the models; that the system uses XSAVE is said by CR4.
                l.ecx = l.ecx & !(1 << 5 | 1 << 27) | 1 << 31;
                if deadline {
                    l.ecx |= 1 << 24;
                }
                l.edx = l.edx & !(1 << 28) | u32::from(count > 1) << 28;
            }
            4 if l.eax & 0x1f != 0 => {
                // The first two levels are of each core, and the third one is of all.
                let shared = if l.eax >> 5 & 7 >= 3 { count.next_power_of_two() - 1 } else { 0 };
                l.eax = l.eax & 0x3fff | (shared & 0xfff) << 14 | ((count.next_power_of_two() - 1) & 0x3f) << 26;
            }
            // SVM and the extended places.
            0x8000_0001 => l.ecx &= !(1 << 2 | 1 << 22),
            // That its TSC never stops: it is not true of a machine that is stopped or moved, and a system that believes it does not use the clock of KVM.
            0x8000_0007 => l.edx &= !(1 << 8),
            0x8000_0008 => l.ecx = l.ecx & !0xf0ff | bits << 12 | (count - 1).min(255),
            0x8000_001e => (l.eax, l.ebx, l.ecx) = (0, 0, 0),
            _ => {}
        }
    }
    let place = |index, eax, ebx, ecx| Leaf { function: 0xb, index, flags: KVM_CPUID_FLAG_SIGNIFCANT_INDEX, eax, ebx, ecx, edx: id, ..Default::default() };
    if leaves.iter().any(|l| l.function == 0 && l.eax >= 0xb) {
        // One thread in each core, and then all the cores.
        leaves.extend([place(0, 0, 1, 1 << 8), place(1, bits, count, 1 | 2 << 8), place(2, 0, 0, 2)]);
    }
    // Those that are all zeros say the same if they are not there.
    leaves.retain(|l| (l.eax, l.ebx, l.ecx, l.edx) != (0, 0, 0, 0) || l.flags != 0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_one_has_its_number() {
        let leaf = |function, index, eax, ecx| Leaf { function, index, eax, ecx, ..Default::default() };
        let mut l = vec![leaf(0, 0, 0x1f, 0), leaf(1, 0, 0x806f8, 1 << 5 | 1 << 27), leaf(4, 0, 0xfc01_c121, 0), leaf(4, 3, 0xfc1f_c163, 0), leaf(0x1f, 0, 1, 1), leaf(0x15, 0, 0, 0)];
        numbered(&mut l, 2, 3, true);
        let get = |f, i| *l.iter().find(|l| (l.function, l.index) == (f, i)).unwrap();
        let one = get(1, 0);
        assert_eq!((one.ebx, one.ecx, one.edx), (2 << 24 | 3 << 16, 1 << 31 | 1 << 24, 1 << 28));
        assert_eq!((get(4, 0).eax >> 14 & 0xfff, get(4, 3).eax >> 14 & 0xfff, get(4, 0).eax >> 26), (0, 3, 3));
        assert_eq!((get(0xb, 1).eax, get(0xb, 1).ebx, get(0xb, 0).edx), (2, 3, 2));
        assert!(!l.iter().any(|l| l.function == 0x1f || l.function == 0x15));
    }
}
