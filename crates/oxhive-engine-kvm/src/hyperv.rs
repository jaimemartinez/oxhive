// Spec: docs/engine-specs/kvm.md
// Public: Hypervisor Top Level Functional Specification, "Feature and Interface Discovery"; Documentation/virt/kvm/api.rst of Linux
//! What Windows is told so that it knows that it is in a machine: leaves of CPUID like those of Hyper-V. What they promise is done by the kernel, and none is given that it does not have.
use crate::cpuid::Leaf;
use oxhive_engine_base::Refused;

/// Where in its leaves something is said.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum At {
    /// Of the leaf 3: what it may use.
    May,
    Calls,
    Has,
    /// Of the leaf 4: what it does best to use.
    Should,
    /// Of the leaf 10: for a machine inside of it.
    Nested,
}
use At::*;

/// One of the things that can be asked for.
struct Help {
    name: &'static str,
    what: &'static str,
    says: &'static [(At, u32)],
    leans: &'static [&'static str],
}

const fn help(name: &'static str, what: &'static str, says: &'static [(At, u32)], leans: &'static [&'static str]) -> Help {
    Help { name, what, says, leans }
}

const ANY_NUMBER: u32 = 1 << 11;
static HELPS: &[Help] = &[
    help("hv-relaxed", "relaxed timing", &[(Should, 1 << 5)], &[]),
    help("hv-vapic", "virtual APIC", &[(May, 1 << 4)], &[]),
    help("hv-time", "clocksources", &[(May, 1 << 1 | 1 << 9)], &[]),
    help("hv-crash", "crash MSRs", &[(Has, 1 << 10)], &[]),
    help("hv-reset", "reset MSR", &[(May, 1 << 7)], &[]),
    help("hv-vpindex", "VP_INDEX MSR", &[(May, 1 << 6)], &[]),
    help("hv-runtime", "VP_RUNTIME MSR", &[(May, 1)], &[]),
    help(SYNIC, "synthetic interrupt controller", &[(May, 1 << 2), (Calls, 1 << 4 | 1 << 5)], &["hv-vpindex"]),
    help("hv-stimer", "synthetic timers", &[(May, 1 << 3)], &[SYNIC, "hv-time"]),
    help("hv-frequencies", "frequency MSRs", &[(May, 1 << 11), (Has, 1 << 8)], &[]),
    help("hv-reenlightenment", "reenlightenment MSRs", &[(May, 1 << 13)], &[]),
    help("hv-tlbflush", "paravirtualized TLB flush", &[(Should, 1 << 2 | ANY_NUMBER)], &["hv-vpindex"]),
    help("hv-ipi", "paravirtualized IPI", &[(Should, 1 << 10 | ANY_NUMBER)], &["hv-vpindex"]),
    help("hv-stimer-direct", "direct mode synthetic timers", &[(Has, 1 << 19)], &["hv-stimer"]),
    help("hv-avic", "AVIC/APICv support", &[(Should, 1 << 9)], &[]),
    help("hv-xmm-input", "XMM fast hypercall input", &[(Has, 1 << 4)], &[]),
    help("hv-tlbflush-ext", "Extended gva ranges for TLB flush hypercalls", &[(Has, 1 << 14)], &["hv-tlbflush"]),
];
const SYNIC: &str = "hv-synic";
/// For a machine inside of this one, or for its debugger: nothing of that is there yet.
const LATER: [&str; 4] = ["hv-evmcs", "hv-emsr-bitmap", "hv-tlbflush-direct", "hv-syndbg"];

const USE_VAPIC: u32 = 1 << 3;
const CORES_APART: u32 = 1 << 18;
/// The page of calls, and that processors may come: Windows takes no more without it.
const ALWAYS: [(At, u32); 2] = [(May, 1 << 5), (Has, 1 << 3)];
const NEVER: u32 = u32::MAX;

const FIRST: u32 = 0x4000_0000;
/// Where those of KVM go when these are there.
const OF_KVM: u32 = 0x4000_0100;

#[derive(Clone, PartialEq, Debug)]
pub struct Hyper {
    on: Vec<&'static str>,
    /// After how many tries for a lock it says so.
    tries: u32,
    /// `None`: that of Microsoft, or what the kernel says if all of it is given.
    vendor: Option<[u8; 12]>,
    /// Build, version (major and minor), pack, and branch and number.
    version: [u32; 4],
    /// That the threads of a core are never apart. `None`: what the kernel says.
    cores: Option<bool>,
    /// All that the kernel has.
    all: bool,
    pub(crate) enforce: bool,
}

impl Default for Hyper {
    fn default() -> Self {
        Hyper { on: Vec::new(), tries: NEVER, vendor: None, version: [0x3839, 10 << 16, 0, 0], cores: Some(false), all: false, enforce: false }
    }
}

impl Hyper {
    /// An option of a processor, with its name and its value (`on` if it has none). `false`: it is not one of these.
    pub fn set(&mut self, name: &str, value: &str) -> Result<bool, Refused> {
        let name = name.replace('_', "-");
        let name = if name == "hv-apicv" { "hv-avic" } else { name.as_str() };
        let yes = || match value {
            "on" | "yes" | "true" | "y" => Ok(true),
            "off" | "no" | "false" | "n" => Ok(false),
            _ => Err(Refused::new(format!("Parameter '{name}' expects 'on' or 'off'"))),
        };
        let number = || value.strip_prefix("0x").map_or_else(|| value.parse(), |h| u32::from_str_radix(h, 16)).map_err(|_| Refused::new(format!("Parameter '{name}' expects uint32_t")));
        if let Some(h) = HELPS.iter().find(|h| h.name == name) {
            self.on.retain(|n| *n != name);
            if yes()? {
                self.on.push(h.name);
            }
            return Ok(true);
        }
        match name {
            "hv-spinlocks" => self.tries = number()?,
            "hv-vendor-id" => {
                if value.len() > 12 {
                    return Err(Refused::new("hv-vendor-id has 12 letters at most"));
                }
                let mut vendor = [0; 12];
                vendor[..value.len()].copy_from_slice(value.as_bytes());
                self.vendor = Some(vendor);
            }
            "hv-no-nonarch-coresharing" => self.cores = if value == "auto" { None } else { Some(yes()?) },
            "hv-passthrough" => self.all = yes()?,
            "hv-enforce-cpuid" => self.enforce = yes()?,
            "hv-version-id-build" => self.version[0] = number()?,
            "hv-version-id-major" => self.version[1] = self.version[1] & 0xffff | number()? << 16,
            "hv-version-id-minor" => self.version[1] = self.version[1] & !0xffff | number()? & 0xffff,
            "hv-version-id-spack" => self.version[2] = number()?,
            "hv-version-id-sbranch" => self.version[3] = self.version[3] & 0xff_ffff | number()? << 24,
            "hv-version-id-snumber" => self.version[3] = self.version[3] & !0xff_ffff | number()? & 0xff_ffff,
            _ if LATER.contains(&name) => {
                if yes()? {
                    return Err(Refused::new(format!("{name} is not there yet")));
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
    /// Whether something of it is given at all.
    pub fn any(&self) -> bool {
        self.all || self.tries != NEVER || !self.on.is_empty()
    }
    /// Each processor has its controller of messages.
    pub(crate) fn synic(&self, kernel: &[Leaf]) -> bool {
        self.on.contains(&SYNIC) || self.all && said(kernel, May) & 1 << 2 != 0
    }

    /// The leaves that go before those of KVM, that are moved. `kernel` is what it says that it can do.
    pub(crate) fn put(&self, leaves: &mut Vec<Leaf>, kernel: &[Leaf]) -> Result<(), Refused> {
        // All of it is all that has a name here: what a kernel of tomorrow has is not given without knowing it.
        let known = |at: At| if at == Nested { u32::MAX } else { HELPS.iter().flat_map(|h| h.says).filter(|s| s.0 == at).fold(0, |all, s| all | s.1) };
        let mut says = [May, Calls, Has, Should, Nested].map(|at| (at, if self.all { said(kernel, at) & known(at) } else { 0 }));
        let mut add = |at: At, bits: u32| says.iter_mut().filter(|s| s.0 == at).for_each(|s| s.1 |= bits);
        for h in HELPS.iter().filter(|h| self.on.contains(&h.name)) {
            if h.says.iter().any(|(at, bits)| said(kernel, *at) & bits != *bits) {
                return Err(Refused::new(format!("Hyper-V {} ({}) is not supported by kernel", h.what, h.name)));
            }
            if let Some(other) = HELPS.iter().find(|o| h.leans.contains(&o.name) && !self.on.contains(&o.name) && !self.all) {
                return Err(Refused::new(format!("Hyper-V {} ({}) requires Hyper-V {} ({})", h.what, h.name, other.what, other.name)));
            }
            h.says.iter().for_each(|(at, bits)| add(*at, *bits));
        }
        if self.on.contains(&"hv-vapic") && !self.on.contains(&"hv-avic") {
            add(Should, USE_VAPIC);
        }
        match self.cores {
            Some(true) => add(Should, CORES_APART),
            Some(false) => {}
            None => add(Should, said(kernel, Should) & CORES_APART),
        }
        ALWAYS.iter().for_each(|(at, bits)| add(*at, *bits));
        let [may, calls, has, should, nested] = says.map(|s| s.1);

        for l in leaves.iter_mut().filter(|l| (FIRST..FIRST + 0x100).contains(&l.function)) {
            l.function += OF_KVM - FIRST;
            if l.function == OF_KVM {
                l.eax = OF_KVM + 1;
            }
        }
        let its = |n: u32| kernel.iter().find(|l| l.function == FIRST + n).filter(|_| self.all);
        let who = match (self.vendor, its(0)) {
            (None, Some(l)) => [l.ebx, l.ecx, l.edx],
            (vendor, _) => {
                let v = vendor.unwrap_or(*b"Microsoft Hv");
                [0, 4, 8].map(|n| u32::from_le_bytes([v[n], v[n + 1], v[n + 2], v[n + 3]]))
            }
        };
        let tries = its(4).filter(|_| self.tries == NEVER).map_or(self.tries, |l| l.ebx);
        let most = its(5).map_or(u32::MAX, |l| l.eax);
        let last = FIRST + if nested != 0 { 10 } else { 5 };
        let all = [
            (0, [last, who[0], who[1], who[2]]),
            (1, [u32::from_le_bytes(*b"Hv#1"), 0, 0, 0]),
            (2, self.version),
            (3, [may, calls, 0, has]),
            (4, [should, tries, 0, 0]),
            (5, [most, 64, 0, 0]),
            (10, [nested, 0, 0, 0]),
        ];
        leaves.extend(all.into_iter().filter(|(n, _)| FIRST + n <= last).map(|(n, [eax, ebx, ecx, edx])| Leaf { function: FIRST + n, eax, ebx, ecx, edx, ..Default::default() }));
        Ok(())
    }
}

fn said(leaves: &[Leaf], at: At) -> u32 {
    let (n, take): (u32, fn(&Leaf) -> u32) = match at {
        May => (3, |l| l.eax),
        Calls => (3, |l| l.ebx),
        Has => (3, |l| l.edx),
        Should => (4, |l| l.eax),
        Nested => (10, |l| l.eax),
    };
    leaves.iter().find(|l| l.function == FIRST + n).map_or(0, take)
}

/// The registers of the model that are of it.
pub(crate) mod register {
    /// Which system is inside. The next one is the page of calls.
    pub const WHO: u32 = 0x4000_0000;
    use std::ops::Range;
    pub const ALL: Range<u32> = 0x4000_0000..0x4000_0200;
    /// Those that say something of another place, and that nobody gives back: the reset, the count and the frequencies, and three of the local APIC.
    pub const OF_OTHERS: [u32; 7] = [0x4000_0003, 0x4000_0020, 0x4000_0022, 0x4000_0023, 0x4000_0070, 0x4000_0071, 0x4000_0072];
    /// Those of the whole machine, that go with its first processor: who is inside, the page of calls, that of the time, and what is said when the machine moves or ends.
    pub fn of_the_machine(n: u32) -> bool {
        matches!(n, 0x4000_0000 | 0x4000_0001 | 0x4000_0021 | 0x4000_0100..=0x4000_0118)
    }
    /// What the system says of its end, one after another.
    pub const CRASH: Range<u32> = 0x4000_0100..0x4000_0105;
}

/// What is answered to a call that the kernel does not do by itself. There is no VMBus, so nobody is at the other end of a message.
pub(crate) fn call(input: u64) -> u64 {
    const NO_SUCH_CALL: u64 = 2;
    const NOBODY_THERE: u64 = 0x12;
    match input & 0xffff {
        0x5c | 0x5d => NOBODY_THERE,
        _ => NO_SUCH_CALL,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf(n: u32, eax: u32, ebx: u32, edx: u32) -> Leaf {
        Leaf { function: FIRST + n, eax, ebx, edx, ..Default::default() }
    }

    #[test]
    fn what_windows_gets() {
        let kernel = [leaf(3, 0x3fff, 0x30, u32::MAX), leaf(4, 0xffff, 0xfff, 0)];
        let mut h = Hyper::default();
        assert!(!h.any() && !h.set("pmu", "on").unwrap());
        for name in ["hv-relaxed", "hv_vapic", "hv-time", "hv-stimer"] {
            assert!(h.set(name, "on").unwrap());
        }
        h.set("hv-spinlocks", "0x1fff").unwrap();
        let mut l = vec![leaf(0, 0x4000_0001, 0, 0), leaf(1, 7, 0, 0)];
        assert_eq!(h.put(&mut l, &kernel).unwrap_err().to_string(), "Hyper-V synthetic timers (hv-stimer) requires Hyper-V synthetic interrupt controller (hv-synic)");
        h.set("hv-synic", "on").unwrap();
        h.set("hv-vpindex", "on").unwrap();
        assert!(h.synic(&kernel));
        h.put(&mut l, &kernel).unwrap();
        let get = |f: u32| *l.iter().find(|l| l.function == f).unwrap();
        assert_eq!((get(OF_KVM).eax, get(OF_KVM + 1).eax, get(FIRST).eax), (OF_KVM + 1, 7, FIRST + 5));
        assert_eq!((get(FIRST).ebx.to_le_bytes(), get(FIRST).edx.to_le_bytes()), (*b"Micr", *b"t Hv"));
        assert_eq!((get(FIRST + 3).eax, get(FIRST + 3).ebx, get(FIRST + 3).edx), (0x27e, 0x30, 8));
        assert_eq!((get(FIRST + 4).eax, get(FIRST + 4).ebx), (0x28, 0x1fff));
        let mut none = Hyper::default();
        none.set("hv-relaxed", "on").unwrap();
        assert_eq!(none.put(&mut Vec::new(), &[]).unwrap_err().to_string(), "Hyper-V relaxed timing (hv-relaxed) is not supported by kernel");
    }
}
