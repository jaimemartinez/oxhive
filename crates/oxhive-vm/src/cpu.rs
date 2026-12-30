//! The processor that a machine for PC sees, on a node with KVM.
//!
//! With `-cpu max` it sees whatever that QEMU can give of that processor, which is not the same in another node, nor in
//! the same one after QEMU is updated. So a level is a model of QEMU with its version, whose content never changes, plus
//! what every node that counts has besides it, less what some of them lacks, all of it written out. `enforce` makes QEMU
//! refuse to start instead of leaving something out without a word.
//!
//! A model of a real processor and not one of the neutral levels (x86-64-v3 and the like): Linux and Windows choose their
//! protections by the family of the processor, and in one that never existed they would leave some out. The reasons and
//! what the others do are in docs/PROCESSORS.md.

use anyhow::ensure;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// The setting of a machine that has the best that all the nodes have.
pub const SHARED: &str = "shared";
/// The one of a machine that has all that its node has, as they all did before this could be chosen.
pub const NODE: &str = "node";

const INTEL: &str = "Intel";
const AMD: &str = "AMD";

/// The kinds of processor that a machine can have, from the oldest one of each maker.
pub struct Generation {
    /// As it is written in the settings of a machine.
    pub id: &'static str,
    pub maker: &'static str,
    pub text: &'static str,
    model: &'static str,
    /// Without these it is not that generation: the one before is chosen. Anything else of the model may be missing.
    needs: &'static [&'static str],
}

const fn of(id: &'static str, maker: &'static str, text: &'static str, model: &'static str, needs: &'static [&'static str]) -> Generation {
    Generation { id, maker, text, model, needs }
}

/// Of each model, a version without TSX, which its maker has been taking away with updates of the processor.
pub const GENERATIONS: [Generation; 19] = [
    of("nehalem", INTEL, "Intel, as those of 2008 (Nehalem)", "Nehalem-v1", &["sse4.2", "popcnt"]),
    of("westmere", INTEL, "Intel, as those of 2010 (Westmere)", "Westmere-v1", &["sse4.2", "popcnt", "aes", "pclmulqdq"]),
    of("sandybridge", INTEL, "Intel, as those of 2011 (Sandy Bridge)", "SandyBridge-v1", &["aes", "pclmulqdq", "avx", "xsave"]),
    of("ivybridge", INTEL, "Intel, as those of 2012 (Ivy Bridge)", "IvyBridge-v1", &["aes", "avx", "xsave", "f16c", "rdrand", "fsgsbase"]),
    of("haswell", INTEL, "Intel, as those of 2013 (Haswell)", "Haswell-v2", &["aes", "avx2", "bmi1", "bmi2", "fma", "f16c", "movbe", "rdrand"]),
    of("broadwell", INTEL, "Intel, as those of 2015 (Broadwell)", "Broadwell-v2", &["aes", "avx2", "bmi1", "bmi2", "fma", "f16c", "movbe", "rdrand", "adx", "rdseed"]),
    of("skylake-client", INTEL, "Intel, as those of 2016 for desktops (Skylake)", "Skylake-Client-v3", &["aes", "avx2", "bmi1", "bmi2", "fma", "f16c", "movbe", "adx", "rdseed", "clflushopt", "xsavec"]),
    of("skylake-server", INTEL, "Intel, as those of 2017 for servers (Skylake)", "Skylake-Server-v5", &["aes", "avx2", "bmi2", "fma", "adx", "xsavec", "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl"]),
    of("cascadelake", INTEL, "Intel, as those of 2019 for servers (Cascade Lake)", "Cascadelake-Server-v5", &["aes", "avx2", "bmi2", "fma", "adx", "xsavec", "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl", "avx512vnni"]),
    of("icelake", INTEL, "Intel, as those of 2021 for servers (Ice Lake)", "Icelake-Server-v6", &["aes", "avx2", "bmi2", "fma", "adx", "xsavec", "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl", "avx512vnni", "avx512vbmi", "avx512vbmi2", "avx512ifma", "avx512bitalg", "avx512-vpopcntdq", "vaes", "vpclmulqdq", "gfni"]),
    of("sapphirerapids", INTEL, "Intel, as those of 2023 for servers (Sapphire Rapids)", "SapphireRapids-v3", &["avx2", "avx512f", "avx512bw", "avx512dq", "avx512vl", "avx512vbmi2", "vaes", "gfni", "avx-vnni", "avx512-bf16", "avx512-fp16", "amx-tile", "amx-int8", "amx-bf16", "xfd"]),
    of("graniterapids", INTEL, "Intel, as those of 2024 for servers (Granite Rapids)", "GraniteRapids-v1", &["avx2", "avx512f", "avx512bw", "avx512dq", "avx512vl", "avx512vbmi2", "vaes", "gfni", "avx-vnni", "avx512-bf16", "avx512-fp16", "amx-tile", "amx-int8", "amx-bf16", "amx-fp16", "prefetchiti", "xfd"]),
    of("opteron-g3", AMD, "AMD, as those of 2009 (Opteron)", "Opteron_G3-v1", &["sse4a", "popcnt", "abm"]),
    of("opteron-g5", AMD, "AMD, as those of 2012 (Opteron)", "Opteron_G5-v1", &["sse4a", "popcnt", "abm", "aes", "pclmulqdq", "avx", "fma", "f16c", "xsave"]),
    of("epyc", AMD, "AMD, as those of 2017 (the first EPYC and Ryzen)", "EPYC-v4", &["aes", "avx2", "bmi1", "bmi2", "fma", "f16c", "movbe", "adx", "rdseed", "sha-ni", "clflushopt", "xsavec"]),
    of("epyc-rome", AMD, "AMD, as those of 2019 (EPYC Rome)", "EPYC-Rome-v4", &["aes", "avx2", "bmi2", "fma", "adx", "sha-ni", "xsavec", "clwb", "rdpid", "umip"]),
    of("epyc-milan", AMD, "AMD, as those of 2021 (EPYC Milan)", "EPYC-Milan-v2", &["aes", "avx2", "bmi2", "fma", "adx", "sha-ni", "xsavec", "clwb", "rdpid", "umip", "vaes", "vpclmulqdq", "erms", "fsrm", "invpcid", "pcid"]),
    of("epyc-genoa", AMD, "AMD, as those of 2022 (EPYC Genoa)", "EPYC-Genoa-v1", &["avx2", "sha-ni", "clwb", "vaes", "vpclmulqdq", "fsrm", "gfni", "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl", "avx512vnni", "avx512vbmi", "avx512vbmi2", "avx512ifma", "avx512bitalg", "avx512-vpopcntdq", "avx512-bf16"]),
    of("epyc-turin", AMD, "AMD, as those of 2024 (EPYC Turin)", "EPYC-Turin-v1", &["avx2", "sha-ni", "clwb", "vaes", "vpclmulqdq", "fsrm", "gfni", "avx512f", "avx512bw", "avx512cd", "avx512dq", "avx512vl", "avx512vnni", "avx512vbmi", "avx512vbmi2", "avx512ifma", "avx512bitalg", "avx512-vpopcntdq", "avx512-bf16", "avx512-vp2intersect", "avx-vnni"]),
];

impl Generation {
    pub fn model(&self) -> &'static str {
        self.model
    }
}

pub fn generation(id: &str) -> Option<&'static Generation> {
    GENERATIONS.iter().find(|g| g.id == id)
}

/// Given over the model if every node has it. None of them changes how a machine is made, only what its programs can use.
const EXTRAS: [&str; 46] = [
    "aes", "pclmulqdq", "movbe", "rdrand", "pcid", "invpcid", "erms", "fsgsbase", "smep", "smap", "umip", "rdseed", "adx", "clflushopt", "clwb", "rdpid", "sha-ni", "gfni", "vaes", "vpclmulqdq", "avx-vnni", "fsrm", "fzrm", "fsrs", "fsrc",
    "movdiri", "movdir64b", "serialize", "cldemote", "pdpe1gb", "abm", "3dnowprefetch", "lahf-lm", "xsaveopt", "clzero", "xsaveerptr", "tsc-deadline", "tsc-adjust", "arat", "x2apic",
    // How it waits and tells its processors something with less work for the node.
    "kvm-pv-unhalt", "kvm-pv-tlb-flush", "kvm-pv-ipi", "kvm-pv-sched-yield", "kvm-asyncpf-int", "kvm-poll-control",
];

/// The same, if the model has AVX-512 at all.
const EXTRAS_512: [&str; 9] = ["avx512vnni", "avx512vbmi", "avx512vbmi2", "avx512ifma", "avx512bitalg", "avx512-vpopcntdq", "avx512-bf16", "avx512-fp16", "avx512-vp2intersect"];

/// Never given although all of them have it. TSX has been taken away by updates of the processor, and a machine that had it could not go
/// on. The fifth level of the memory is for more than any machine has, and holds back the nodes without it.
const NEVER: [&str; 5] = ["hle", "rtm", "tsx-ldtrk", "taa-no", "la57"];

/// Against the faults of speculative execution: what the system inside can order, and what the processor says that it does
/// not suffer. That is only told if it is so in every node: a machine that believed it in one that suffers it would not protect itself.
const PROTECTIONS: [(&str, &[&str]); 2] = [
    (INTEL, &["spec-ctrl", "stibp", "ssbd", "md-clear", "flush-l1d", "intel-psfd", "ipred-ctrl", "rrsba-ctrl", "bhi-ctrl", "mcdt-no", "arch-capabilities", "rdctl-no", "ibrs-all", "rsba", "skip-l1dfl-vmentry", "mds-no", "ssb-no",
        "pschange-mc-no", "sbdr-ssdp-no", "fbsdp-no", "psdp-no", "fb-clear", "gds-no", "rfds-no", "rfds-clear", "pbrsb-no", "bhi-no", "its-no"]),
    // Not `arch-capabilities`, which is of Intel: QEMU gave it to those of AMD until 10.0, and some Windows did not start with it.
    (AMD, &["ibpb", "ibrs", "amd-stibp", "stibp-always-on", "amd-ssbd", "virt-ssbd", "amd-no-ssb", "amd-psfd", "auto-ibrs", "null-sel-clr-base", "no-nested-data-bp", "lfence-always-serializing", "sbpb", "ibpb-brtype", "srso-no",
        "srso-user-kernel-no", "verw-clear", "tsa-sq-no", "tsa-l1-no"]),
];

/// Those without which a system inside cannot protect itself. Any of each group is enough. No node takes them from the machines of another.
type Essential = (&'static [&'static str], &'static str);
const ESSENTIAL: [(&str, &[Essential]); 2] = [
    (INTEL, &[(&["spec-ctrl"], "Spectre (IBRS and IBPB)"), (&["stibp"], "Spectre between threads (STIBP)"), (&["ssbd", "ssb-no"], "Speculative Store Bypass (SSBD)"), (&["md-clear", "mds-no"], "MDS (MD_CLEAR)")]),
    (AMD, &[(&["ibpb"], "Spectre (IBPB)"), (&["amd-ssbd", "virt-ssbd", "amd-no-ssb"], "Speculative Store Bypass (SSBD)")]),
];

/// The faults against which Linux protects its programs only if it knows the processor by its name, with the kinds in which it looks for
/// each one. No feature tells it. So with the level of an older one, a system does not see those that came later, and that is said.
const BY_NAME: [(&str, &str, &[&str]); 3] = [
    ("tsa", "TSA", &["epyc-milan", "epyc-genoa", "epyc-turin"]),
    ("retbleed", "Retbleed", &["opteron-g5", "epyc", "epyc-rome", "skylake-client", "skylake-server", "cascadelake"]),
    ("spec_rstack_overflow", "Inception (SRSO)", &["epyc", "epyc-rome", "epyc-milan", "epyc-genoa", "epyc-turin"]),
];

/// Those of `BY_NAME` that the processor of this node has, as its Linux says it.
pub fn faults_here() -> BTreeSet<String> {
    let has = |f: &str| std::fs::read_to_string(format!("/sys/devices/system/cpu/vulnerabilities/{f}")).is_ok_and(|t| !t.trim().is_empty() && t.trim() != "Not affected");
    BY_NAME.iter().filter(|(f, ..)| has(f)).map(|(f, ..)| f.to_string()).collect()
}

/// The faults of those nodes that a system with that level does not see, so it does not protect its programs from each other there.
pub fn unseen<'a>(level: &Level, faults: impl IntoIterator<Item = &'a BTreeSet<String>>) -> Vec<&'static str> {
    let all: BTreeSet<&str> = faults.into_iter().flatten().map(String::as_str).collect();
    // Intel has a way to say this one without the name.
    let told = |f: &str| f == "retbleed" && level.with.iter().any(|w| w == "rsba=on");
    BY_NAME.iter().filter(|(f, _, seen)| all.contains(f) && !seen.contains(&level.id.as_str()) && !told(f)).map(|(_, text, _)| *text).collect()
}

fn essential(maker: &str) -> &'static [Essential] {
    ESSENTIAL.iter().find(|(m, _)| *m == maker).map_or(&[], |(_, l)| l)
}

fn protections(maker: &str) -> &'static [&'static str] {
    PROTECTIONS.iter().find(|(m, _)| *m == maker).map_or(&[], |(_, l)| l)
}

/// What came later to the wide calculations. Without them these go on being there, and go slower in some programs.
const LATER_WIDE: [&str; 10] = ["avx512vnni", "avx512vbmi", "avx512vbmi2", "avx512ifma", "avx512bitalg", "avx512-vpopcntdq", "avx512-bf16", "avx512-fp16", "avx512-vp2intersect", "avx-vnni"];
const LATER: &str = "the latest additions to the wide calculations, which some programs of video, databases and neural networks use";

/// What is lost without some of them, for whoever does not know the names.
const WORDS: [(&[&str], &str); 8] = [
    (&["amx-tile", "amx-int8", "amx-bf16", "amx-fp16"], "calculations with matrices (AMX)"),
    (&["avx512f", "avx512bw", "avx512dq", "avx512vl", "avx512cd"], "the widest calculations (AVX-512), which some programs of science, video and databases use"),
    (&["avx", "avx2", "fma", "f16c", "bmi1", "bmi2", "movbe"], "wide calculations (AVX and AVX2), which video, databases and many programs of today use"),
    (&LATER_WIDE, LATER),
    (&["aes", "pclmulqdq", "vaes", "vpclmulqdq", "gfni", "sha-ni"], "part of the help of the processor to encrypt"),
    (&["erms", "fsrm", "fzrm", "fsrs", "fsrc", "movdiri", "movdir64b", "clwb", "clflushopt", "pdpe1gb"], "quicker ways to copy and to reach the memory"),
    (&["perfctr-core", "pmu", "full-width-write", "pdcm"], "the counters that tools such as perf and VTune read"),
    (&["hle", "rtm"], "transactions in memory (TSX), which few programs use and which processors have been losing"),
];

/// In plain words, what some of these are for. The rest are in `others`.
fn words(names: &BTreeSet<String>) -> (Vec<&'static str>, Vec<String>) {
    // Whoever loses all of the widest ones is not told of their additions too.
    let all = names.contains("avx512f") || names.contains("avx2");
    let said = WORDS.iter().filter(|(l, t)| l.iter().any(|n| names.contains(*n)) && !(all && *t == LATER)).map(|(_, t)| *t).collect();
    let known = |n: &String| WORDS.iter().any(|(l, _)| l.contains(&n.as_str()));
    (said, names.iter().filter(|n| !known(n)).cloned().collect())
}

/// What a node can give to its machines, as its QEMU says it. The nodes tell it to each other.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Offered {
    /// `Intel`, `AMD` or what the processor says of itself.
    pub maker: String,
    pub name: String,
    pub qemu: (u64, u64),
    /// Bits of the addresses of its memory.
    pub bits: u32,
    /// Whether a machine that comes from a processor with another rhythm goes on counting at its own.
    pub scales: bool,
    pub has: BTreeSet<String>,
    /// What it lacks of each model that its QEMU knows.
    pub models: BTreeMap<String, BTreeSet<String>>,
    /// Of `BY_NAME`, those that it has.
    pub faults: BTreeSet<String>,
    /// Whether the node is itself a virtual machine. An earlier version does not say it.
    pub inside: bool,
}

/// The bits that a machine never has more of: room for 64 TiB, and every firmware and system knows what to do with them.
const MOST_BITS: u32 = 46;

/// What a node told may be of anybody.
fn is_name(s: &str) -> bool {
    (1..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._".contains(&b))
}

impl Offered {
    /// Nothing if it cannot be of a node.
    pub fn heard(v: &Value) -> Option<Self> {
        let o: Self = serde_json::from_value(v.clone()).ok()?;
        let names = |l: &BTreeSet<String>| l.len() <= 600 && l.iter().all(|n| is_name(n));
        let text = |t: &str| (1..=100).contains(&t.len()) && !t.chars().any(char::is_control);
        (text(&o.maker) && text(&o.name) && o.bits <= 64 && names(&o.has) && names(&o.faults) && o.models.len() <= 100 && o.models.iter().all(|(m, l)| is_name(m) && names(l))).then_some(o)
    }

    /// `definitions` is what `query-cpu-definitions` answers, `most` the properties of `max`, and `info` the text of /proc/cpuinfo.
    /// `of` are the properties of each model, for what QEMU does not say that is missing.
    pub fn read(info: &str, qemu: (u64, u64), definitions: &Value, most: &Value, of: &BTreeMap<String, Value>) -> Self {
        let find = |key: &str| info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_once(':')).map_or("", |(_, v)| v.trim());
        let maker = match find("vendor_id") { "GenuineIntel" => INTEL, "AuthenticAMD" => AMD, other => other };
        let has = on(most);
        let models = definitions.as_array().into_iter().flatten().filter_map(|d| {
            let name = d["name"].as_str().filter(|n| GENERATIONS.iter().any(|g| g.model == *n))?;
            // Those of the virtual machines inside are only said by comparing them.
            let inside = of.get(name).map(on).unwrap_or_default().into_iter().filter(|f| f.starts_with("vmx-") && !has.contains(f));
            let lacks = d["unavailable-features"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| *f != "type").map(String::from);
            Some((name.to_string(), lacks.chain(inside).collect()))
        }).collect();
        let bits = find("address sizes").split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
        let scales = find("flags").split_whitespace().chain(find("vmx flags").split_whitespace()).any(|f| ["tsc_scale", "tsc_scaling"].contains(&f));
        let inside = find("flags").split_whitespace().any(|f| f == "hypervisor");
        Self { maker: maker.into(), name: find("model name").into(), qemu, bits, scales, has, models, faults: BTreeSet::new(), inside }
    }

    /// The faults against which its machines cannot protect themselves, because it does not give them what they need.
    pub fn unprotected(&self) -> Vec<&'static str> {
        essential(&self.maker).iter().filter(|(any, _)| !any.iter().any(|f| self.has.contains(*f))).map(|(_, text)| *text).collect()
    }

    /// The best one that it can give by itself.
    pub fn generation(&self) -> Option<&'static Generation> {
        best(&[self])
    }
}

/// The names of what is on, each only once: QEMU knows some by two.
pub fn on(props: &Value) -> BTreeSet<String> {
    props.as_object().into_iter().flatten().filter(|(k, v)| **v == Value::Bool(true) && is_name(k) && !k.contains('_') && !k.starts_with("x-")).map(|(k, _)| k.clone()).collect()
}

fn gives(g: &Generation, all: &[&Offered]) -> bool {
    all.iter().all(|o| o.maker == g.maker && o.models.contains_key(g.model) && g.needs.iter().all(|n| o.has.contains(*n)))
}

/// Whether that node can give it.
pub fn best_is(g: &Generation, o: &Offered) -> bool {
    gives(g, &[o])
}

/// Why that node cannot give it.
pub fn lacking(g: &Generation, o: &Offered) -> String {
    if o.maker != g.maker {
        return format!("its processor is of {}", o.maker);
    }
    let missing: Vec<&str> = g.needs.iter().copied().filter(|n| !o.has.contains(*n)).collect();
    if missing.is_empty() { "its QEMU is older and does not know it".into() } else { format!("its processor lacks {}", missing.join(", ")) }
}

/// The name of the processor of this node.
pub fn name_here() -> Option<String> {
    let info = std::fs::read_to_string("/proc/cpuinfo").ok()?;
    info.lines().find(|l| l.starts_with("model name")).and_then(|l| l.split_once(':')).map(|(_, v)| v.trim().to_string())
}

/// The best one that all of them have.
pub fn best(all: &[&Offered]) -> Option<&'static Generation> {
    GENERATIONS.iter().rev().find(|g| gives(g, all))
}

/// The processor with which a QEMU was started.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Level {
    pub id: String,
    pub model: String,
    /// What it has and what it has not beside the model, as QEMU is told.
    pub with: Vec<String>,
}

impl Level {
    /// That generation as all of them can give it, the same in each one.
    pub fn new(g: &Generation, all: &[&Offered], nests: bool) -> Option<Self> {
        let first = all.first().filter(|_| gives(g, all))?;
        let everywhere = |f: &str| all.iter().all(|o| o.has.contains(f));
        let lacking: BTreeSet<&str> = all.iter().flat_map(|o| &o.models[g.model]).map(String::as_str).chain(NEVER).filter(|f| nests || !f.starts_with("vmx-")).collect();
        let wide: &[&str] = if g.needs.contains(&"avx512f") { &EXTRAS_512 } else { &[] };
        let more = EXTRAS.iter().chain(wide).chain(protections(g.maker)).filter(|f| everywhere(f) && !lacking.contains(*f));
        let mut with: Vec<String> = more.map(|f| format!("{f}=on")).collect();
        with.extend(lacking.iter().map(|f| format!("{f}=off")));
        if nests {
            with.push(if first.maker == AMD { "svm=on" } else { "vmx=on" }.into());
        }
        // Without this a machine would believe that its addresses have 40 bits: less than its firmware could use, or more than there are.
        if let Some(bits) = all.iter().map(|o| o.bits).min().filter(|b| *b >= 32) {
            with.push(format!("phys-bits={}", bits.min(MOST_BITS)));
        }
        Some(Self { id: g.id.into(), model: g.model.into(), with })
    }

    /// As QEMU is told.
    pub fn option(&self) -> String {
        option(&self.model, &self.with)
    }
}

/// Puts it in the place of all that the node has, in what `build_args` says.
pub fn apply(args: &mut [String], level: &Level) {
    if let Some(i) = args.iter().position(|a| a == "-cpu")
        && let Some(rest) = args.get(i + 1).and_then(|a| a.strip_prefix("max")).map(String::from)
    {
        args[i + 1] = level.option() + &rest;
    }
}

/// Whether `model` is whatever that QEMU offers on that processor.
pub fn is_all(model: &str) -> bool {
    ["max", "host"].contains(&model)
}

pub fn option(model: &str, with: &[String]) -> String {
    if with.is_empty() { model.into() } else { format!("{model},{},enforce", with.join(",")) }
}

/// Values from another node, or from a file: nothing else goes in with them.
pub fn check(with: &[String], nests: bool) -> anyhow::Result<()> {
    let good = |w: &String| w.split_once('=').is_some_and(|(k, v)| match k {
        "phys-bits" => v.parse::<u32>().is_ok_and(|n| (32..=57).contains(&n)),
        "vmx" | "svm" => v == "on" && nests,
        // What only changes how QEMU looks at the rest, or hides where it runs.
        "migratable" | "enforce" | "check" | "kvm" | "hypervisor" | "host-phys-bits" => false,
        _ => is_name(k) && ["on", "off"].contains(&v),
    });
    ensure!(with.len() <= 600 && with.iter().all(good), "invalid processor from the source");
    Ok(())
}

/// Why a machine with that processor cannot go on in that node. `now`: what it has.
pub fn misfit(model: &str, with: &[String], now: &Offered) -> Option<String> {
    let off: BTreeSet<&str> = with.iter().filter_map(|w| w.strip_suffix("=off")).collect();
    let Some(lacks) = now.models.get(model) else {
        return Some(match GENERATIONS.iter().find(|g| g.model == model).filter(|g| g.maker != now.maker) {
            Some(g) => other_maker(g.maker, &now.maker),
            None => format!("Its QEMU, or its Oxhive, is older and does not know the processor of the machine ({model}): update it"),
        });
    };
    if GENERATIONS.iter().any(|g| g.model == model && g.maker != now.maker) {
        return Some(other_maker(if now.maker == AMD { INTEL } else { AMD }, &now.maker));
    }
    let nests = with.iter().any(|w| w == "vmx=on");
    let mut missing: BTreeSet<String> = lacks.iter().filter(|f| !off.contains(f.as_str()) && (nests || !f.starts_with("vmx-"))).cloned().collect();
    missing.extend(with.iter().filter_map(|w| w.strip_suffix("=on")).filter(|f| !now.has.contains(*f)).map(String::from));
    let bits = with.iter().find_map(|w| w.strip_prefix("phys-bits=")?.parse::<u32>().ok()).filter(|b| *b > now.bits);
    if missing.is_empty() && bits.is_none() {
        return None;
    }
    let all = missing.iter().cloned().chain(bits.map(|b| format!("addresses of {b} bits"))).collect::<Vec<_>>().join(", ");
    let given = |f: &&str| with.iter().any(|w| w.strip_suffix("=on") == Some(*f));
    let open: Vec<&str> = essential(&now.maker).iter().filter(|(any, _)| any.iter().any(given) && !any.iter().any(|f| now.has.contains(*f))).map(|(_, text)| *text).collect();
    Some(if !open.is_empty() {
        let all = open.join(", ");
        format!("Its processor does not give the machine protections against faults of processors that it has now ({all}): update its BIOS and its microcode. It can move switched off, and there it would start without them")
    } else {
        format!("Its processor lacks something that the machine has had since it started ({all}). Switch the machine off and start it again with the level that all the nodes share, and it can go there while it runs")
    })
}

fn other_maker(source: &str, here: &str) -> String {
    format!("Its processor is of {here} and the machine runs on one of {source}: no running machine can go from one to the other. Move it switched off")
}

/// The faults against which a machine with that level cannot protect itself, and one switched on in that node could.
pub fn bare(level: &Level, there: &Offered) -> Vec<&'static str> {
    let given = |f: &&str| level.with.iter().any(|w| w.strip_suffix("=on") == Some(*f));
    essential(&there.maker).iter().filter(|(any, _)| any.iter().any(|f| there.has.contains(*f)) && !any.iter().any(given)).map(|(_, text)| *text).collect()
}

/// What a node is for the level that this one gives.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    /// It counts.
    Counts,
    /// Of another maker: no running machine goes from one to the other.
    Maker,
    /// It lacks protections that the machines of this node have, which do not lose them because of it.
    Unprotected,
    /// It has not said it: its Oxhive is older, or it has never been heard.
    Unknown,
}

/// The nodes whose processors count, beginning with this one, and what each of the others is.
pub fn together<'a>(own: &'a Offered, others: &[Option<&'a Offered>]) -> (Vec<&'a Offered>, Vec<Part>) {
    let (mut all, mut parts) = (vec![own], vec![]);
    for o in others {
        parts.push(match o {
            None => Part::Unknown,
            Some(o) if o.maker != own.maker => Part::Maker,
            Some(o) => {
                let kept = |all: &[&Offered], any: &[&str]| any.iter().any(|f| all.iter().all(|x| x.has.contains(*f)));
                let mut with = all.clone();
                with.push(o);
                if essential(&own.maker).iter().any(|(any, _)| kept(&all, any) && !kept(&with, any)) {
                    Part::Unprotected
                } else {
                    all = with;
                    Part::Counts
                }
            }
        });
    }
    (all, parts)
}

/// What a machine with that level lacks of what all this node has, in words and by their names, and which of them protected it.
pub struct Loss {
    pub words: Vec<&'static str>,
    pub names: Vec<String>,
    pub protections: Vec<String>,
}

pub fn loss(own: &Offered, level: &Level, content: Option<&BTreeSet<String>>) -> Loss {
    let given: BTreeSet<&str> = level.with.iter().filter_map(|w| w.strip_suffix("=on")).collect();
    let needs = generation(&level.id).map_or(&[] as &[&str], |g| g.needs);
    // Without a virtual machine that counts for itself, a level has none of these, and nobody misses the rest by their names.
    let aside = |f: &str| f.starts_with("vmx") || f.starts_with("kvm") || ["svm", "migratable", "check", "host-phys-bits", "full-cpuid-auto-level", "fill-mtrr-mask", "legacy-cache", "l3-cache", "tcg-cpuid", "cpuid-0xb", "vmware-cpuid-freq", "hypervisor", "ss", "lmce",
        "npt", "nrip-save", "svme-addr-chk", "tsc-scale", "v-vmsave-vmload", "vmcb-clean", "flushbyasid", "pause-filter", "pfthreshold", "vgif", "avic", "vnmi", "svm-lock"].contains(&f)
        // The QEMU of Debian 13 says of an AMD what only an Intel can lack.
        || PROTECTIONS.iter().any(|(m, l)| *m != own.maker && l.contains(&f));
    let has = |f: &str| given.contains(f) || needs.contains(&f) || content.is_some_and(|c| c.contains(f)) && !level.with.iter().any(|w| w.strip_suffix("=off") == Some(f));
    let lost: BTreeSet<String> = own.has.iter().filter(|f| !aside(f) && !has(f)).cloned().collect();
    let guards: Vec<String> = lost.iter().filter(|f| protections(&own.maker).contains(&f.as_str())).cloned().collect();
    let rest = lost.into_iter().filter(|f| !guards.contains(f) && *f != "arch-capabilities").collect();
    let (words, names) = words(&rest);
    Loss { words, names, protections: guards }
}

/// Which of the others holds back what the machines have, and what they would have besides without it: a generation, or things of one.
pub fn holds(all: &[&Offered], who: usize) -> Option<String> {
    if who == 0 || all.len() < 2 {
        return None;
    }
    let mut without = all.to_vec();
    without.remove(who);
    let (now, then) = (best(all)?, best(&without)?);
    let (a, b) = (Level::new(now, all, false)?, Level::new(then, &without, false)?);
    if now.id != then.id {
        return Some(format!("Without it, the machines would have a processor of {}", then.text));
    }
    let on = |l: &Level| l.with.iter().filter_map(|w| w.strip_suffix("=on")).map(String::from).collect::<BTreeSet<_>>();
    let off = |l: &Level| l.with.iter().filter_map(|w| w.strip_suffix("=off")).map(String::from).collect::<BTreeSet<_>>();
    let more: BTreeSet<String> = on(&b).difference(&on(&a)).cloned().chain(off(&a).difference(&off(&b)).cloned()).collect();
    if more.is_empty() {
        return None;
    }
    let (said, names) = words(&more);
    let all: Vec<_> = said.into_iter().map(String::from).chain((!names.is_empty()).then(|| names.join(", "))).collect();
    Some(format!("Without it, the machines would also have {}", all.join("; ")))
}

#[cfg(test)]
mod tests;
