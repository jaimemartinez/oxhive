// Public: Intel SDM volume 2, CPUID; AMD APM volume 3, appendix E; Documentation/virt/kvm/x86/cpuid.rst of Linux
//! The leaves of CPUID of a processor that is like the one of the node. The models that a person can choose are of another part (docs/engine-specs/cpu-models.md): this is what there is until then, and what puts in the leaves
//! the number of each processor.
use crate::refused;
use kvm_bindings::{KVM_CPUID_FLAG_SIGNIFCANT_INDEX, KVM_MAX_CPUID_ENTRIES, kvm_cpuid_entry2};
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
