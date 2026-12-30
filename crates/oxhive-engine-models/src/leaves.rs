// Spec: docs/engine-specs/cpu-models.md
// Public: Intel SDM volume 2, CPUID; AMD APM volume 3, appendix E; Documentation/virt/kvm/x86/cpuid.rst of Linux
//! Each leaf of CPUID, as a processor answers it.

use crate::caches::{self, Cache, Caches};
use crate::node::Leaf;
use crate::processor::{Processor, counts_like_intel, width};
use crate::words::{At, Reg::*, at, named_in};

/// What of the state of a processor can be seen in CPUID. With KVM it is the kernel that looks at it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Now {
    /// CR4: OSXSAVE and PKE.
    pub uses_xsave: bool,
    pub uses_keys: bool,
    /// It runs code of 64 bits.
    pub long: bool,
    pub xcr0: u64,
}
impl Now {
    /// As it is turned on.
    pub const FRESH: Now = Now { uses_xsave: false, uses_keys: false, long: false, xcr0: 1 };
}

/// One of the leaves that are given to the kernel.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub leaf: Leaf,
    /// Its subleaf matters: KVM_CPUID_FLAG_SIGNIFCANT_INDEX.
    pub indexed: bool,
}

/// `TCGTCGTCGTCG` and `KVMKVMKVM`.
const TCG: [u32; 3] = [0x5447_4354, 0x4354_4743, 0x4743_5447];
const KVM: [u32; 3] = [0x4b4d_564b, 0x564b_4d56, 0x4d];
/// Where the first two components end, with their header.
const FIRST_PLACE: u32 = 576;
/// Each component when it translates, with its place and its size: those of the SDM.
const PLACES: [(u32, u32, u32); 9] = [(2, 0x240, 0x100), (3, 0x3c0, 0x40), (4, 0x400, 0x40), (5, 0x440, 0x40), (6, 0x480, 0x200), (7, 0x680, 0x400), (9, 0xa80, 8), (17, 0xac0, 0x40), (18, 0xb00, 0x2000)];
/// Those that only the system uses.
const OF_SYSTEM: u64 = 1 << 8 | 1 << 10 | 1 << 11 | 1 << 12 | 1 << 15;

macro_rules! word {
    ($self:ident, $leaf:expr, $sub:expr, $reg:expr) => {{
        const N: usize = at(At::Leaf($leaf, $sub, $reg));
        $self.words.low(N)
    }};
}

impl Processor {
    /// The three registers that name the maker: EBX, ECX and EDX.
    fn maker(&self) -> [u32; 3] {
        [0, 8, 4].map(|n| number(&self.vendor[n..n + 4]))
    }
    fn is(&self, name: &str) -> bool {
        self.settings.is(name)
    }
    fn signature(&self) -> u32 {
        let [family, model, stepping] = self.kind;
        let family = if family > 0xf { 0xf00 | (family - 0xf) << 20 } else { family << 8 };
        family | (model & 0xf) << 4 | (model >> 4) << 16 | stepping & 0xf
    }

    /// What the processor `id` answers. A leaf that it does not have gives what the highest one gives.
    pub fn answer(&self, id: u32, now: &Now, leaf: u32, sub: u32) -> [u32; 4] {
        let [level, xlevel, xlevel2, _] = self.levels;
        let limit = match leaf {
            0xc000_0000.. => xlevel2,
            0x8000_0000.. => xlevel,
            0x4000_0000.. => 0x4000_0001,
            _ => level,
        };
        self.leaf(id, now, if leaf > limit { level } else { leaf }, sub)
    }

    fn leaf(&self, id: u32, now: &Now, leaf: u32, sub: u32) -> [u32; 4] {
        let places = &self.machine.places;
        let package = places.up_to(4);
        let [b, c, d] = self.maker();
        match leaf {
            0 => [self.levels[0], b, c, d],
            1 => {
                let mut ecx = word!(self, 1, 0, Ecx);
                if now.uses_xsave {
                    ecx |= 1 << 27;
                }
                if !self.is("pmu") {
                    ecx &= !(1 << 15);
                }
                let many = match package {
                    1 => 0,
                    _ if counts_like_intel(&self.vendor) => 1 << places.shift(4),
                    n => n,
                };
                [self.signature(), (id & 0xff) << 24 | many.min(255) << 16 | 8 << 8, ecx, word!(self, 1, 0, Edx)]
            }
            2 | 4 if self.caches.is_some() && self.is("x-vendor-cpuid-only") && &self.vendor == b"AuthenticAMD" => [0; 4],
            2 => self.caches.as_ref().map_or_else(|| self.node.says(2, 0), |c| caches::bytes(&c[0], self.is("l3-cache"))),
            4 => self.caches_of_intel(sub),
            5 => {
                let [a, b, c, d] = if self.machine.keeps_waiting { self.node.says(5, 0) } else { [0; 4] };
                [a, b, c | 3, d]
            }
            6 => [word!(self, 6, 0, Eax), 0, 0, 0],
            7 => match sub {
                0 => {
                    let keys = if now.uses_keys && self.words.has("pku") { 1 << 4 } else { 0 };
                    [self.levels[3], word!(self, 7, 0, Ebx), word!(self, 7, 0, Ecx) | keys, word!(self, 7, 0, Edx)]
                }
                1 => [word!(self, 7, 1, Eax), 0, 0, word!(self, 7, 1, Edx)],
                2 => [0, 0, 0, word!(self, 7, 2, Edx)],
                _ => [0; 4],
            },
            // What counts events is as the kernel gives it.
            0xa | 0x1c if self.node.kvm && self.is("pmu") => self.node.offers(leaf, 0),
            0x8000_0022 if self.node.kvm && self.is("pmu") && self.words.has("perfmon-v2") => self.node.offers(leaf, 0),
            0xb if self.is("cpuid-0xb") => match sub {
                0 => [places.shift(1), places.up_to(1), 1 << 8, id],
                1 => [places.shift(4), package, 2 << 8 | 1, id],
                n => [0, 0, n & 0xff, id],
            },
            0xd => self.areas(now, sub),
            0x12 if self.words.has("sgx") => match (sub, self.node.offers(0x12, sub)) {
                (0, [_, _, c, d]) => [word!(self, 0x12, 0, Eax), word!(self, 0x12, 0, Ebx), c, d],
                (1, [_, b, _, _]) => [word!(self, 0x12, 1, Eax), b, self.components as u32 & !0x18, (self.components >> 32) as u32],
                // Where its memory is, and how it is guarded, as in this computer (SDM, volume 3D, 37.7.2). Not tried on hardware.
                (n, _) => self.enclaves.get(n as usize - 2).map_or([0; 4], |(at, len)| {
                    let guarded = self.node.offers(0x12, 2)[2] & 0xf;
                    [*at as u32 & !0xfff | 1, (at >> 32) as u32 & 0xf_ffff, *len as u32 & !0xfff | guarded, (len >> 32) as u32 & 0xf_ffff]
                }),
            },
            0x14 if self.words.has("intel-pt") => match sub {
                0 => [1, 0xf, 7 | word!(self, 0x14, 0, Ecx), 0],
                1 => [0x0249_0002, 0x003f_1fff, 0, 0],
                _ => [0; 4],
            },
            0x1d if self.words.has("amx-tile") => match sub {
                0 => [1, 0, 0, 0],
                1 => [0x0400_2000, 0x0008_0040, 16, 0],
                _ => [0; 4],
            },
            0x1e if self.words.has("amx-tile") && sub == 0 => [0, 0x4010, 0, 0],
            0x1f if places.dies > 1 || places.modules > 1 => {
                // The number of each step, how it is written, and whether this machine has it.
                let steps = [(1, 1, true), (2, 2, true), (3, 3, places.modules > 1), (4, 5, places.dies > 1)];
                match steps.iter().filter(|s| s.2).nth(sub as usize) {
                    Some((n, kind, _)) => [places.shift(*n), places.up_to(*n), sub | kind << 8, id],
                    None => [0, 0, sub & 0xff, id],
                }
            }
            0x24 if self.words.has("avx10") && sub == 0 => [0, word!(self, 0x24, 0, Ebx) | self.settings.number("avx10-version").unwrap_or(0) as u32 & 0xff, 0, 0],
            0x4000_0000 if self.node.kvm && self.is("kvm") => [if self.frequency().is_some() { 0x4000_0010 } else { 0x4000_0001 }, KVM[0], KVM[1], KVM[2]],
            0x4000_0000 if !self.node.kvm && self.is("tcg-cpuid") => [0x4000_0001, TCG[0], TCG[1], TCG[2]],
            0x4000_0001 if self.node.kvm && self.is("kvm") => [word!(self, 0x4000_0001, 0, Eax), 0, 0, word!(self, 0x4000_0001, 0, Edx)],
            0x4000_0010 => self.frequency().map_or([0; 4], |khz| [khz, 1_000_000, 0, 0]),
            0x8000_0000 => [self.levels[1], b, c, d],
            0x8000_0001 => {
                // Those of Intel have SYSCALL only in 64 bits.
                let hidden = if !self.node.kvm && !now.long && &self.vendor == b"GenuineIntel" { 1 << 11 } else { 0 };
                [self.signature(), 0, word!(self, 0x8000_0001, 0, Ecx), word!(self, 0x8000_0001, 0, Edx) & !hidden]
            }
            0x8000_0002..=0x8000_0004 => {
                let mut name = [0; 48];
                name.iter_mut().zip(self.id.bytes()).for_each(|(n, b)| *n = b);
                let from = (leaf - 0x8000_0002) as usize * 16;
                [0, 4, 8, 12].map(|n| number(&name[from + n..from + n + 4]))
            }
            0x8000_0005 => self.caches.as_ref().map_or_else(|| self.node.says(leaf, 0), |c| caches::first_level(&c[2])),
            0x8000_0006 => self.caches.as_ref().map_or_else(|| self.node.says(leaf, 0), |c| caches::others(&c[2], self.is("l3-cache"))),
            0x8000_0007 => [0, word!(self, 0x8000_0007, 0, Ebx), 0, word!(self, 0x8000_0007, 0, Edx)],
            0x8000_0008 => {
                let virt = if self.words.has("la57") { 57 } else { 48 };
                let eax = if self.words.has("lm") { self.address_bits | virt << 8 | self.guest_address_bits << 16 } else { self.address_bits };
                let ecx = if package > 1 { places.shift(4) << 12 | (package - 1).min(255) } else { 0 };
                [eax, word!(self, 0x8000_0008, 0, Ebx), ecx, 0]
            }
            0x8000_000a if self.words.has("svm") => [1, 16, 0, word!(self, 0x8000_000a, 0, Edx)],
            // This one and the next are told without looking at `topoext`.
            0x8000_001d => match &self.caches {
                Some(all) => {
                    // The third level is told also with `l3-cache=off`.
                    let [a, b, c, d] = self.any_cache(&all[2], sub);
                    [a, b, c, if self.is("x-amd-topoext-features-only") { d & !4 } else { d }]
                }
                None => self.node.says(leaf, sub),
            },
            0x8000_001e => self.place(id),
            0x8000_0021 => [word!(self, 0x8000_0021, 0, Eax), word!(self, 0x8000_0021, 0, Ebx), 0, 0],
            0xc000_0000 => [self.levels[2], 0, 0, 0],
            0xc000_0001 => [self.signature(), 0, 0, word!(self, 0xc000_0001, 0, Edx)],
            _ => [0; 4],
        }
    }

    /// In kHz, that of a TSC that does not change: it is said as other hypervisors do, so that the guest does not have to measure it.
    fn frequency(&self) -> Option<u32> {
        let known = self.tsc.map(|hz| (hz / 1000) as u32);
        let own = self.node.tsc_khz.filter(|_| self.words.has("invtsc"));
        known.or(own).filter(|_| self.node.kvm && self.is("vmware-cpuid-freq"))
    }
    /// One of the caches, as leaf 4 says it: the first two levels are of a core, and the third one of a die.
    fn cache(&self, all: &Caches, sub: u32) -> [u32; 4] {
        if all.get(sub as usize).is_some_and(|c| c.level >= 3) && !self.is("l3-cache") { [0; 4] } else { self.any_cache(all, sub) }
    }
    fn any_cache(&self, all: &Caches, sub: u32) -> [u32; 4] {
        let places = &self.machine.places;
        let shared = |c: &Cache| match c.level {
            1 if !self.is("x-l1-cache-per-thread") => 1,
            1 | 2 => 1 << places.shift(1),
            _ => 1 << places.shift(3),
        };
        all.get(sub as usize).map_or([0; 4], |c| c.leaf(shared(c)))
    }
    fn caches_of_intel(&self, sub: u32) -> [u32; 4] {
        let places = &self.machine.places;
        let mut out = match &self.caches {
            Some(all) => self.cache(&all[1], sub),
            None => {
                // Those of the computer, with the sharing of the machine.
                let [a, b, c, d] = self.node.says(4, sub);
                let threads = 1u32 << places.shift(if a >> 5 & 7 >= 3 { 3 } else { 1 });
                [a & 0x3fff | (threads - 1).min(0xfff) << 14, b, c, d]
            }
        };
        if out[0] & 0x1f == 0 {
            return [0; 4];
        }
        let cores = 1u32 << (places.shift(4) - places.shift(1));
        out[0] |= (cores - 1).min(63) << 26;
        out
    }
    /// 8000_001E: where the processor is.
    fn place(&self, id: u32) -> [u32; 4] {
        let places = &self.machine.places;
        let core = id >> places.shift(1) & ((1 << (places.shift(3) - places.shift(1))) - 1);
        if core > 255 {
            return [0; 4];
        }
        let package = id >> places.shift(4);
        let node = if self.is("legacy-multi-node") {
            let die = id >> places.shift(3) & ((1 << width(places.dies)) - 1);
            (places.dies - 1) << 8 | package.wrapping_mul(places.dies).wrapping_add(die) & 0xff
        } else {
            package & 0xff
        };
        [id, (places.threads - 1) << 8 | core, node, 0]
    }

    /// Leaf 0xd: how much each component takes and where it goes.
    fn areas(&self, now: &Now, sub: u32) -> [u32; 4] {
        if !self.words.has("xsave") {
            return [0; 4];
        }
        let has = |mask: u64| (2..63u32).filter(move |n| mask >> n & 1 != 0);
        let of_user = self.components & !OF_SYSTEM;
        let of_system = self.components & OF_SYSTEM;
        let area = |n: u32| match PLACES.iter().find(|p| p.0 == n) {
            _ if self.node.kvm => self.node.offers(0xd, n),
            Some((n, place, size)) => [*size, *place, if *n == 18 { 2 } else { 0 }, 0],
            None => [0; 4],
        };
        // Up to where those of a mask go, each one in its place.
        let whole = |mask: u64| has(mask).map(area).map(|a| a[0].saturating_add(a[1])).fold(FIRST_PLACE, u32::max);
        match sub {
            0 => {
                let all = whole(of_user);
                [of_user as u32, if self.node.kvm { all } else { whole(of_user & now.xcr0) }, all, (of_user >> 32) as u32]
            }
            1 => {
                // One after another, and those that ask for it at a multiple of 64.
                let size = has(self.components).map(area).fold(FIRST_PLACE, |at, a| {
                    let at = if a[2] & 2 != 0 { at.checked_next_multiple_of(64).unwrap_or(at) } else { at };
                    at.saturating_add(a[0])
                });
                [word!(self, 0xd, 1, Eax), size, of_system as u32, (of_system >> 32) as u32]
            }
            n if n < 63 && self.components >> n & 1 != 0 => area(n),
            _ => [0; 4],
        }
    }

    /// All that is given to the kernel for the processor `id`. Those that are all zeros are left out: to the guest they say the same.
    pub fn entries(&self, id: u32) -> Vec<Entry> {
        let now = Now { long: true, ..Now::FRESH };
        let mut out = Vec::new();
        let [level, xlevel, xlevel2, seven] = self.levels;
        // Where each one ends, however much a person has asked for: the kernel takes 256 in all.
        let low = 0..=level.min(0x3f);
        let high = 0x8000_0000..=xlevel.clamp(0x7fff_ffff, 0x8000_003f);
        let last = 0xc000_0000..=xlevel2.clamp(0xbfff_ffff, 0xc000_000f);
        let kernel = [0x4000_0000, 0x4000_0001, 0x4000_0010].into_iter().filter(|_| self.is("kvm"));
        for leaf in low.chain(kernel).chain(high).chain(last) {
            let subs = match leaf {
                7 => seven.min(2) + 1,
                4 | 0x8000_001d => 8,
                0xb | 0x1f => 6,
                0xd => 63,
                0x12 => 2 + self.enclaves.len().min(62) as u32,
                0x14 | 0x1d => 2,
                0x1e | 0x24 => 1,
                _ => 0,
            };
            for sub in 0..subs.max(1) {
                let regs = self.leaf(id, &now, leaf, sub);
                // Nor is a component given that has no size.
                if regs != [0; 4] && (leaf != 0xd || regs[0] != 0) {
                    out.push(Entry { leaf: Leaf { leaf, sub, regs }, indexed: subs != 0 });
                }
                // The kernel answers by itself for the steps after the last one.
                if matches!(leaf, 0xb | 0x1f) && regs[..2] == [0, 0] {
                    break;
                }
            }
        }
        out
    }

    /// The registers of the processor that say what it can do, with their values: they are given before it runs.
    pub fn registers(&self) -> Vec<(u32, u64)> {
        let mut out = vec![(0x8b, self.microcode)];
        for (m, name) in [(0x10a, "arch-capabilities"), (0xcf, "core-capability"), (0x345, "pdcm")] {
            if self.words.has(name) {
                out.push((m, self.words.get(At::Msr(m))));
            }
        }
        if self.words.has("vmx") {
            for (m, given) in self.node.msrs.iter().filter(|m| matches!(m.0, 0x480 | 0x485 | 0x48b..=0x491)) {
                let wanted = self.words.get(At::Msr(*m));
                let value = match m {
                    // Low half, what has to be on; high half, what can be: what has to be, always can.
                    0x48b | 0x48d..=0x490 => given & 0xffff_ffff | (given & 0xffff_ffff | wanted) << 32,
                    // Besides its features, they have sizes and kinds of memory, that are those of the computer.
                    _ => given & !named_in(At::Msr(*m)) | wanted,
                };
                out.push((*m, value));
            }
        }
        out
    }
}

fn number(b: &[u8]) -> u32 {
    b.iter().rev().fold(0, |all, b| all << 8 | u32::from(*b))
}
