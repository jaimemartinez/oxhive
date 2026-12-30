// Spec: docs/engine-specs/cpu-models.md
//! From a name and what is changed of it to a processor: with what each machine and each version changes, what a feature leans on, and what this computer cannot give.

use crate::asked::{Asked, Settings, is_of_others, yes};
use crate::caches::{self, Caches};
use crate::data::{COUNT, MODELS, Model, SINCE, Version, WORDS};
use crate::node::{Leaf, Node};
use crate::words::{At, Reg::*, Words, at, bits, known, said};

/// Who has the interrupt controllers.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Chip {
    Kernel,
    /// The kernel that of each processor, and the engine the rest.
    Split,
    Engine,
}

/// How many of each there are in the one that holds it. All of them are one at least.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Places {
    pub threads: u32,
    pub cores: u32,
    pub modules: u32,
    pub dies: u32,
}

/// The bits that hold so many different numbers.
pub(crate) fn width(count: u32) -> u32 {
    count.max(1).next_power_of_two().trailing_zeros()
}
impl Places {
    pub const ONE: Places = Places { threads: 1, cores: 1, modules: 1, dies: 1 };
    fn each(&self) -> [u32; 4] {
        [self.threads, self.cores, self.modules, self.dies]
    }
    /// The threads of the first `n` steps: of a core, of a module, of a die, of a package.
    pub(crate) fn up_to(&self, n: usize) -> u32 {
        self.each()[..n].iter().fold(1u32, |all, n| all.saturating_mul((*n).max(1)))
    }
    /// The bits of an APIC id that say the place inside of one.
    pub(crate) fn shift(&self, n: usize) -> u32 {
        self.each()[..n].iter().map(|n| width(*n)).sum()
    }
    /// The APIC id of the processor `index`, counting threads first and packages last.
    pub fn apic_id(&self, index: u32) -> u32 {
        let (mut left, mut out, mut shift) = (index, 0, 0);
        for n in self.each() {
            out |= (left % n.max(1)) << shift;
            left /= n.max(1);
            shift += width(n);
        }
        out | left << shift
    }
    /// A package of more than 65536 threads does not fit in what says its place.
    fn fits(&self) -> bool {
        self.each().iter().all(|n| (1..=0x1_0000).contains(n)) && self.shift(4) <= 16
    }
}

/// What matters of the machine.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Machine {
    /// That of `pc` and `q35`, as `(10, 0)`: an old one keeps what its guests saw.
    pub version: (u8, u8),
    /// A `microvm`: a name without a version is the last one, and its addresses are those of the computer.
    pub small: bool,
    pub chip: Chip,
    pub places: Places,
    /// `-overcommit cpu-pm=on`.
    pub keeps_waiting: bool,
}

/// A name that a person can give.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Name {
    pub name: String,
    /// The version that it is, if it is not the name of one.
    pub is: Option<String>,
    pub deprecated: bool,
}

/// All of them, as `query-cpu-definitions` says them.
pub fn names(machine: &Machine) -> Vec<Name> {
    let mut out: Vec<Name> = ["max", "host", "base"].map(|n| Name { name: n.into(), is: None, deprecated: false }).into();
    for m in MODELS {
        let mut add = |name: String, is| out.push(Name { name, is, deprecated: m.deprecated });
        let of = |v: u8| Some(format!("{}-v{v}", m.name));
        m.versions.iter().for_each(|v| add(format!("{}-v{}", m.name, v.number), None));
        m.others.iter().for_each(|(name, v)| add(name.to_string(), of(*v)));
        add(m.name.into(), of(own_version(m, machine).number));
    }
    out
}
fn own_version(m: &'static Model, machine: &Machine) -> &'static Version {
    &m.versions[if machine.small { m.versions.len() - 1 } else { 0 }]
}

#[derive(Clone, Copy)]
enum Kind {
    Named(&'static str, &'static Version),
    /// `host` and `max`: all that there is.
    Whole,
    Base,
}
fn look_up(name: &str, machine: &Machine) -> Option<Kind> {
    match name {
        "max" | "host" => return Some(Kind::Whole),
        "base" => return Some(Kind::Base),
        _ => {}
    }
    MODELS.iter().find_map(|m| {
        if m.name == name {
            return Some(Kind::Named(m.name, own_version(m, machine)));
        }
        let other = m.others.iter().find(|o| o.0 == name).map(|o| o.1);
        let version = m.versions.iter().find(|v| other.map_or_else(|| format!("{}-v{}", m.name, v.number) == name, |o| o == v.number));
        version.map(|v| Kind::Named(m.name, v))
    })
}

/// What KVM changes of the named models by itself.
const WITH_KVM: &[(&str, bool)] = &[
    ("kvmclock", true),
    ("kvm-nopiodelay", true),
    ("kvm-asyncpf", true),
    ("kvm-steal-time", true),
    ("kvm-pv-eoi", true),
    ("kvmclock-stable-bit", true),
    ("acpi", false),
    ("monitor", false),
    ("svm", false),
];
/// They are not put in `host` nor in `max` by themselves: they depend on the machine, or promise something of it.
const NEVER: [&str; 4] = ["ht", "topoext", "kvm-hint-dedicated", "kvm-msi-ext-dest-id"];

const ALL: u64 = u64::MAX;
const SECOND: At = At::Msr(0x48b);
const EXIT: At = At::Msr(0x48f);
const ENTRY: At = At::Msr(0x490);
const EPT: At = At::Msr(0x48c);
const FUNCTIONS: At = At::Msr(0x491);
const MORE: At = At::Leaf(7, 1, Eax);
const WIDTHS: At = At::Leaf(0x24, 0, Ebx);
/// Bits of a word.
type Part = (At, u64);
/// Without the first, those bits of the others go off. In this order: one that goes off takes those that lean on it.
const LEANS: &[(&str, &[Part])] = &[
    ("arch-capabilities", &[(At::Msr(0x10a), ALL)]),
    ("core-capability", &[(At::Msr(0xcf), ALL)]),
    ("pdcm", &[(At::Msr(0x345), ALL)]),
    ("vmx", &[(At::Msr(0x48e), ALL), (SECOND, ALL), (At::Msr(0x48d), ALL), (EXIT, ALL), (ENTRY, ALL), (At::Msr(0x485), ALL), (EPT, ALL), (At::Msr(0x480), ALL), (FUNCTIONS, ALL)]),
    ("lm", &[(ENTRY, 1 << 9), (MORE, 1 << 17)]),
    ("vmx-secondary-ctls", &[(SECOND, ALL)]),
    ("xsaves", &[(SECOND, 1 << 20)]),
    ("rdrand", &[(SECOND, 1 << 11)]),
    ("invpcid", &[(SECOND, 1 << 12)]),
    ("rdseed", &[(SECOND, 1 << 16)]),
    ("rdtscp", &[(SECOND, 1 << 3)]),
    ("waitpkg", &[(SECOND, 1 << 26)]),
    ("mpx", &[(EXIT, 1 << 23), (ENTRY, 1 << 16)]),
    ("vmx-ept", &[(EPT, 0xffff_ffff), (SECOND, 1 << 7)]),
    ("vmx-vpid", &[(EPT, 0xffff_ffff << 32)]),
    ("vmx-vmfunc", &[(FUNCTIONS, ALL)]),
    ("svm", &[(At::Leaf(0x8000_000a, 0, Edx), ALL)]),
    ("intel-pt", &[(At::Leaf(0x14, 0, Ecx), ALL)]),
    ("lkgs", &[(MORE, 1 << 17)]),
    ("sgx", &[(At::Leaf(7, 0, Ecx), 1 << 30), (At::Leaf(0x12, 0, Eax), ALL), (At::Leaf(0x12, 0, Ebx), ALL), (At::Leaf(0x12, 1, Eax), ALL)]),
    ("avx10-128", &[(WIDTHS, 1 << 17)]),
    ("avx10-256", &[(WIDTHS, 1 << 18)]),
    ("avx10-128", &[(At::Leaf(7, 1, Edx), 1 << 19)]),
    ("avx10", &[(WIDTHS, ALL)]),
];

/// The components of XSAVE, and the features that have them. The first two are of every one that has XSAVE.
const COMPONENTS: &[(u32, &[&str])] = &[
    (2, &["avx"]),
    (3, &["mpx"]),
    (4, &["mpx"]),
    (5, &["avx512f", "avx10"]),
    (6, &["avx512f", "avx10"]),
    (7, &["avx512f", "avx10"]),
    (9, &["pku"]),
    (15, &["arch-lbr"]),
    (17, &["amx-tile"]),
    (18, &["amx-tile"]),
];

pub(crate) const ONE_EDX: usize = at(At::Leaf(1, 0, Edx));
pub(crate) const EXT_EDX: usize = at(At::Leaf(0x8000_0001, 0, Edx));
const OF_KVM: usize = at(At::Leaf(0x4000_0001, 0, Eax));
/// The bits of 8000_0001 EDX that AMD repeats from leaf 1.
pub(crate) const REPEATED: u64 = 0x0183_f3ff;

/// A processor with everything decided: only its place is of each one.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Processor {
    /// What was asked for that is of who runs the machine: the helps of Hyper-V and of Xen.
    pub others: Vec<String>,
    pub warnings: Vec<String>,
    pub words: Words,
    pub vendor: [u8; 12],
    pub id: String,
    /// Family, model and stepping.
    pub kind: [u32; 3],
    /// The highest leaves: `level`, `xlevel`, `xlevel2` and the subleaf of 7.
    pub levels: [u32; 4],
    pub address_bits: u32,
    pub(crate) guest_address_bits: u32,
    pub microcode: u64,
    /// The frequency of its TSC in hertz, if one was given.
    pub tsc: Option<u64>,
    pub(crate) components: u64,
    /// The memory that the machine has for enclaves of SGX: where each piece is, and its length. Whoever makes the machine puts it before asking for the leaves.
    pub enclaves: Vec<(u64, u64)>,
    /// The features before what the node lacks is taken away.
    pub(crate) wanted: Words,
    /// It is `host` or `max`.
    pub(crate) whole: bool,
    pub(crate) has_own_caches: bool,
    /// Those of leaf 2, those of 4 and those of AMD; nothing if they are those of the computer.
    pub(crate) caches: Option<[Caches; 3]>,
    pub(crate) settings: Settings,
    pub(crate) machine: Machine,
    pub(crate) node: Node,
}

impl Processor {
    /// What it says of its machine check, for the kernel: ten banks, a control for all, recovery, and errors for one processor only if it has them. Nothing if it has none.
    pub fn checks(&self) -> Option<u64> {
        let lmce = u64::from(self.settings.is("lmce")) << 27;
        (self.kind[0] >= 6 && self.words.has("mce") && self.words.has("mca")).then_some(10 | 1 << 8 | 1 << 24 | lmce)
    }
    /// What its firmware has to put in the register 0x3A (IA32_FEATURE_CONTROL). Nothing if it would only lock it.
    pub fn control(&self) -> Option<u64> {
        let of = |on: bool, bit: u32| u64::from(on) << bit;
        let w = &self.words;
        let all = of(w.has("vmx"), 2) | of(self.checks().is_some() && self.settings.is("lmce"), 20) | of(w.has("sgx"), 18) | of(w.has("sgx") && w.has("sgxlc"), 17);
        (all != 0).then_some(all | 1)
    }
}

pub(crate) fn counts_like_intel(vendor: &[u8; 12]) -> bool {
    matches!(vendor, b"GenuineIntel" | b"CentaurHauls" | b"  Shanghai  ")
}

/// Whether there is a model with that name, whoever runs it.
pub fn is_model(name: &str, machine: &Machine) -> bool {
    look_up(name, machine).is_some()
}

pub fn processor(text: &str, machine: &Machine, node: &Node) -> Result<Processor, String> {
    match text.split(',').next() {
        Some("host") if !node.kvm => Err("CPU model 'host' requires KVM or HVF".into()),
        _ => prepared(text, machine, node),
    }
}
/// What has to be known of a model before there is a machine in the kernel.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Early {
    /// As in [`Processor`].
    pub others: Vec<String>,
    /// It has the tiles of AMX, and this computer too: the kernel offers them only to a program that has asked for them, and that is done before the first processor is made.
    pub tiles: bool,
}
/// `own` is what CPUID says here to a program.
pub fn early(text: &str, machine: &Machine, own: &[Leaf]) -> Result<Early, String> {
    let mut node = Node::translated(Some(Words([u64::MAX; COUNT]))).knowing(own.to_vec());
    node.kvm = true;
    let p = prepared(text, machine, &node)?;
    Ok(Early { tiles: node.says(7, 0)[3] & 1 << 24 != 0 && p.words.has("amx-tile"), others: p.others })
}
/// The same without looking at whether it can run here.
pub(crate) fn prepared(text: &str, machine: &Machine, node: &Node) -> Result<Processor, String> {
    let asked = Asked::read(text);
    let name = &asked.name[..];
    if !machine.places.fits() {
        return Err("a package has too many processors".into());
    }
    let kind = look_up(name, machine).ok_or_else(|| format!("unable to find CPU model '{name}'"))?;
    let whole = matches!(kind, Kind::Whole);
    let mut warnings = asked.warnings.clone();
    let mut set = Settings::default();
    let mut words = Words::default();
    let (mut number, mut levels, mut vendor) = ([0; 3], [0; 3], [0; 12]);
    let mut id = String::new();
    let mut own_caches = None;
    match kind {
        Kind::Named(model, v) => {
            words = Words::of(v.has);
            (number, levels, vendor, id) = ([v.family, v.model, v.stepping], v.levels, letters(v.vendor), v.id.into());
            own_caches = if v.caches { caches::of_model(model, v.number) } else { None };
            set.set("avx10-version", &v.avx10.to_string())?;
            if node.kvm {
                WITH_KVM.iter().for_each(|(f, on)| words.set(f, *on));
                words.set("kvm-msi-ext-dest-id", machine.chip == Chip::Split);
                words.set("x2apic", machine.chip != Chip::Engine);
                // SYSCALL and others are not the same in each maker, and the kernel does what this computer does.
                vendor = node.vendor();
            } else {
                // It was never translated, and it is not said of each model that it is missing.
                words.set("vme", false);
            }
        }
        Kind::Whole => {
            set.set("pmu", "on")?;
            if node.kvm {
                set.set("host-phys-bits", "on")?;
                set.set("lmce", if node.lmce { "on" } else { "off" })?;
                set.set("avx10-version", &(node.offers(0x24, 0)[1] & 0xff).to_string())?;
                (number, vendor, id) = (node.kind(), node.vendor(), crate::node::brand(&node.own));
                levels = [0, 0x8000_0000, 0xc000_0000].map(|l| node.offers(l, 0)[0]);
            } else {
                (number, vendor, id) = ([6, 6, 3], *b"AuthenticAMD", "QEMU TCG CPU version 2.5+".into());
            }
        }
        Kind::Base => {}
    }
    if machine.small {
        set.set("host-phys-bits", "on")?;
    }

    // What the machine changes, and over it the person. What anybody has touched is not put again in `host`.
    let mut touched = Words::default();
    let mut others = Vec::new();
    let mut change = |what: &str, value: &str| -> Result<(), String> {
        if bits(what).next().is_some() {
            let on = yes(value).ok_or_else(|| format!("Parameter '{what}' expects 'on' or 'off'"))?;
            words.set(what, on);
            touched.set(what, true);
        } else if is_of_others(what) {
            others.push(format!("{what}={value}"));
        } else if !whole && matches!(what, "migratable" | "host-cache-info") || !set.set(what, value)? {
            return Err(format!("Property '{name}-x86_64-cpu.{what}' not found"));
        }
        Ok(())
    };
    for (_, rows) in SINCE.iter().filter(|s| !machine.small && machine.version <= s.0) {
        for (_, what, value) in rows.iter().filter(|r| r.0.is_empty() || r.0 == name) {
            change(what, value)?;
        }
    }
    for (what, value) in &asked.changes {
        change(what, value).map_err(|e| format!("can't apply global {name}-x86_64-cpu.{what}={value}: {e}"))?;
    }
    if let Some(v) = set.text("vendor") {
        vendor = letters(v);
    }
    for (n, field) in ["family", "model", "stepping"].into_iter().enumerate() {
        number[n] = set.number(field).map_or(number[n], |v| v as u32 & 0xff);
    }
    if let Some(v) = set.text("model-id") {
        id = v.into();
    }

    let tsc = ["tsc-frequency", "tsc-freq"].iter().find_map(|n| set.number(n).filter(|n| *n != 0));
    if whole {
        let movable = set.is("migratable");
        let mut never = Words::named(&NEVER);
        if node.kvm && &vendor != b"AuthenticAMD" {
            ["overflow-recov", "succor"].iter().for_each(|f| never.set(f, true));
        }
        let clock = words.has("invtsc");
        for n in 0..COUNT {
            let may = if movable { known(n) } else { ALL };
            words.0[n] |= node.gives.0[n] & may & !touched.0[n] & !never.0[n];
        }
        if movable && tsc.is_none() {
            words.set("invtsc", clock);
        }
    }
    let wanted = words;
    if machine.places.up_to(4) > 1 {
        words.set("ht", true);
        if !counts_like_intel(&vendor) {
            words.set("cmp-legacy", true);
        }
    }

    let tell = set.is("check") || set.is("enforce");
    let mut missing = false;
    for (on, leaning) in LEANS {
        if words.has(on) {
            continue;
        }
        for (which, mask) in *leaning {
            let Some(n) = WORDS.iter().position(|w| w.at == *which) else { continue };
            let asked_for = words.0[n] & mask & touched.0[n] & wanted.0[n];
            words.0[n] &= !mask;
            missing |= asked_for != 0;
            if tell {
                warnings.extend(said(n, asked_for).map(|s| format!("This feature depends on other features that were not requested: {s}")));
            }
        }
    }
    if !node.kvm || !set.is("kvm") {
        words.0[OF_KVM] = 0;
    }
    let levels = highest(&words, levels, &set, &machine.places, &vendor);

    // What this computer cannot give.
    let before = words;
    let lacks = node.lacks(&words);
    for n in (0..COUNT).filter(|n| lacks.0[*n] != 0) {
        missing = true;
        words.0[n] &= !lacks.0[n];
        if tell {
            let who = if node.kvm { "host" } else { "TCG" };
            warnings.extend(said(n, lacks.0[n]).map(|s| format!("{who} doesn't support requested feature: {s}")));
        }
    }
    // What was warned of goes after the error, each one in its line.
    let end = |error: String, warnings: &[String]| [&[error], warnings].concat().join("\n");
    if missing && set.is("enforce") {
        let who = if node.kvm { "Host" } else { "TCG" };
        // The original does not say which ones; here a person has them without looking for them.
        return Err(end(format!("{who} doesn't support requested features"), &warnings));
    }
    if &vendor == b"AuthenticAMD" {
        words.0[EXT_EDX] = words.0[EXT_EDX] & !REPEATED | words.0[ONE_EDX] & REPEATED;
    }

    let mut components = 0;
    if words.has("xsave") {
        components = COMPONENTS.iter().filter(|c| c.1.iter().any(|f| words.has(f))).fold(3, |all, c| all | 1 << c.0);
        if node.kvm {
            components &= node.components();
        }
    }
    let (address_bits, guest_address_bits) = match addresses(&words, &set, node, &mut warnings) {
        Ok(bits) => bits,
        Err(e) => return Err(end(e, &warnings)),
    };
    let caches = if set.is("host-cache-info") {
        None
    } else {
        match (own_caches, set.given("legacy-cache").then(|| set.is("legacy-cache"))) {
            (None, Some(false)) => return Err(format!("CPU model '{name}' doesn't support legacy-cache=off")),
            (Some(own), None | Some(false)) => Some([own; 3]),
            _ => Some([caches::SAME_2, caches::SAME_4, caches::SAME_AMD]),
        }
    };
    let given = set.number("ucode-rev").filter(|n| *n != 0);
    let of_node = if whole && node.kvm { node.microcode() } else { None };
    let microcode = given.or(of_node).unwrap_or(if &vendor == b"AuthenticAMD" { 0x0100_0065 } else { 1 << 32 });
    Ok(Processor { others, warnings, words, vendor, id, kind: number, levels, address_bits, guest_address_bits, microcode, tsc, components, enclaves: Vec::new(), wanted: before, whole, has_own_caches: own_caches.is_some(), caches, settings: set, machine: *machine, node: node.clone() })
}

fn letters(s: &str) -> [u8; 12] {
    let mut out = [0; 12];
    out.iter_mut().zip(s.bytes()).for_each(|(o, b)| *o = b);
    out
}

/// The highest leaves: those of the model, and as much as each feature that is on needs.
fn highest(words: &Words, by_itself: [u32; 3], set: &Settings, places: &Places, vendor: &[u8; 12]) -> [u32; 4] {
    let least = |n: usize, name| set.number(name).map_or(by_itself[n], |v| v as u32);
    let (mut low, mut high, mut last) = (least(0, "min-level"), least(1, "min-xlevel"), least(2, "min-xlevel2"));
    let auto = set.is("full-cpuid-auto-level");
    let mut seven = 0;
    let mut need = |leaf: u32| match leaf >> 28 {
        0 => low = low.max(leaf),
        8 => high = high.max(leaf),
        0xc => last = last.max(leaf),
        _ => {}
    };
    for (n, w) in WORDS.iter().enumerate() {
        match w.at {
            At::Leaf(leaf, sub, _) if words.0[n] != 0 => {
                if auto || leaf == 7 {
                    need(leaf);
                }
                if leaf == 7 {
                    seven = seven.max(sub);
                }
            }
            _ => {}
        }
    }
    if auto {
        let if_on = [("xsave", 0xd), ("avx10", 0x24), ("sgx", 0x12), ("svm", 0x8000_000a)];
        if_on.iter().filter(|(f, _)| words.has(f)).for_each(|(_, leaf)| need(*leaf));
        if words.has("intel-pt") && set.is("x-intel-pt-auto-level") {
            need(0x14);
        }
        if (places.dies > 1 || places.modules > 1) && vendor == b"GenuineIntel" {
            need(0x1f);
        }
    }
    let or = |name, by_itself: u32| set.number(name).map_or(by_itself, |v| v as u32);
    [or("level", low), or("xlevel", high), or("xlevel2", last), or("level-func7", seven)]
}

/// The bits of a physical address, and those that a guest inside of the guest may use.
fn addresses(words: &Words, set: &Settings, node: &Node, warnings: &mut Vec<String>) -> Result<(u32, u32), String> {
    let given = set.number("phys-bits").unwrap_or(0);
    if !words.has("lm") {
        if given != 0 {
            return Err("phys-bits is not user-configurable in 32 bit".into());
        }
        return Ok((if words.has("pae") || words.has("pse36") { 36 } else { 32 }, 0));
    }
    let of_host = node.kvm && set.is("host-phys-bits");
    let bits = if of_host {
        let limit = set.number("host-phys-bits-limit").filter(|n| *n != 0).unwrap_or(u64::MAX);
        limit.min(node.address_bits().into())
    } else if given != 0 {
        if node.kvm && given != u64::from(node.address_bits()) {
            warnings.push(format!("Host physical bits ({}) does not match phys-bits property ({given})", node.address_bits()));
        }
        given
    } else {
        40
    };
    if !(32..=52).contains(&bits) {
        return Err(format!("phys-bits should be between 32 and 52  (but is {bits})"));
    }
    let guest = match set.number("guest-phys-bits") {
        Some(n) if n != 0xffff_ffff => n as u32 & 0xff,
        _ if of_host || given != 0 => (node.offers(0x8000_0008, 0)[0] >> 16 & 0xff).min(bits as u32),
        _ => 0,
    };
    Ok((bits as u32, guest))
}
