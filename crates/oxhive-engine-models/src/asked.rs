// Spec: docs/engine-specs/cpu-models.md
//! What a person writes after `-cpu`: a name, and what changes of it.

use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Takes {
    Yes,
    Number,
    /// A size, with letters of 1000.
    Hertz,
    Text,
    /// Twelve letters.
    Vendor,
}
use Takes::*;

/// What is not a feature, and how it is by itself: nothing if it depends on the rest.
pub(crate) const SETTINGS: &[(&str, Takes, &str)] = &[
    ("check", Yes, "on"),
    ("enforce", Yes, "off"),
    ("migratable", Yes, "on"),
    ("kvm", Yes, "on"),
    ("pmu", Yes, "off"),
    ("host-phys-bits", Yes, "off"),
    ("host-phys-bits-limit", Number, "0"),
    ("phys-bits", Number, "0"),
    ("guest-phys-bits", Number, "4294967295"),
    ("l3-cache", Yes, "on"),
    ("legacy-cache", Yes, ""),
    ("host-cache-info", Yes, "off"),
    ("cpuid-0xb", Yes, "on"),
    ("full-cpuid-auto-level", Yes, "on"),
    ("x-intel-pt-auto-level", Yes, "on"),
    ("x-vendor-cpuid-only", Yes, "on"),
    ("x-amd-topoext-features-only", Yes, "on"),
    ("x-l1-cache-per-thread", Yes, "on"),
    ("legacy-multi-node", Yes, "off"),
    ("tcg-cpuid", Yes, "on"),
    ("vmware-cpuid-freq", Yes, "on"),
    ("fill-mtrr-mask", Yes, "on"),
    ("x-migrate-smi-count", Yes, "on"),
    ("lmce", Yes, "off"),
    ("kvm-pv-enforce-cpuid", Yes, "off"),
    ("x-force-features", Yes, "off"),
    ("level", Number, ""),
    ("xlevel", Number, ""),
    ("xlevel2", Number, ""),
    ("level-func7", Number, ""),
    ("min-level", Number, ""),
    ("min-xlevel", Number, ""),
    ("min-xlevel2", Number, ""),
    ("family", Number, ""),
    ("model", Number, ""),
    ("stepping", Number, ""),
    ("avx10-version", Number, "0"),
    ("ucode-rev", Number, "0"),
    ("tsc-frequency", Number, "0"),
    ("tsc-freq", Hertz, "0"),
    ("lbr-fmt", Number, "0xffffffffffffffc0"),
    ("model-id", Text, ""),
    ("vendor", Vendor, ""),
];

/// What is asked for, with everything in the order in which it counts.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Asked {
    pub name: String,
    /// The last one of a name wins.
    pub changes: Vec<(String, String)>,
    pub warnings: Vec<String>,
}

impl Asked {
    pub fn read(text: &str) -> Asked {
        let mut parts = text.split(',');
        let mut out = Asked { name: parts.next().unwrap_or_default().to_string(), ..Asked::default() };
        let (mut more, mut less) = (Vec::new(), Vec::new());
        for part in parts.filter(|p| !p.is_empty()) {
            if let Some(name) = part.strip_prefix('+') {
                more.push(name.replace('_', "-"));
            } else if let Some(name) = part.strip_prefix('-') {
                less.push(name.replace('_', "-"));
            } else {
                let (name, value) = part.split_once('=').unwrap_or((part, "on"));
                out.changes.push((name.replace('_', "-"), value.to_string()));
            }
        }
        for (names, sign, value) in [(more, '+', "on"), (less, '-', "off")] {
            for name in names {
                if let Some((_, old)) = out.changes.iter().find(|c| c.0 == name) {
                    out.warnings.push(format!("Ambiguous CPU model string. Don't mix both \"{sign}{name}\" and \"{name}={old}\""));
                }
                out.changes.push((name, value.into()));
            }
        }
        out
    }
}

/// The settings of a processor: what it is by itself, and over it the machine and the person.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(crate) struct Settings(BTreeMap<&'static str, String>);

impl Settings {
    /// Whether there is one with that name. It fails if its value is not one that it takes.
    pub fn set(&mut self, name: &str, value: &str) -> Result<bool, String> {
        let Some((name, takes, _)) = SETTINGS.iter().find(|s| s.0 == name) else { return Ok(false) };
        let good = match takes {
            Yes => yes(value).is_some(),
            Number => number(value).is_some(),
            Hertz => hertz(value).is_some(),
            Vendor if value.len() != 12 => return Err("value of property 'vendor' must consist of exactly 12 characters".into()),
            Text | Vendor => true,
        };
        if !good {
            return Err(match takes {
                Yes => format!("Parameter '{name}' expects 'on' or 'off'"),
                _ => format!("Parameter '{name}' expects a number"),
            });
        }
        self.0.insert(name, value.into());
        Ok(true)
    }
    pub fn text(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(|s| &s[..]).or_else(|| SETTINGS.iter().find(|s| s.0 == name && !s.2.is_empty()).map(|s| s.2))
    }
    pub fn is(&self, name: &str) -> bool {
        self.text(name).and_then(yes).unwrap_or(false)
    }
    pub fn given(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }
    pub fn number(&self, name: &str) -> Option<u64> {
        self.text(name).and_then(|v| number(v).or_else(|| hertz(v)))
    }
}

pub(crate) fn yes(s: &str) -> Option<bool> {
    match s {
        "on" | "yes" | "true" | "y" => Some(true),
        "off" | "no" | "false" | "n" => Some(false),
        _ => None,
    }
}
pub(crate) fn number(s: &str) -> Option<u64> {
    match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(hex) => u64::from_str_radix(hex, 16).ok(),
        None => s.parse().ok(),
    }
}
/// `2.5G`: with letters of 1000, and at most nine figures after the point.
fn hertz(s: &str) -> Option<u64> {
    let (digits, by) = match s.chars().last()? {
        'k' | 'K' => (&s[..s.len() - 1], 1_000),
        'm' | 'M' => (&s[..s.len() - 1], 1_000_000),
        'g' | 'G' => (&s[..s.len() - 1], 1_000_000_000),
        't' | 'T' => (&s[..s.len() - 1], 1_000_000_000_000),
        _ => (s, 1),
    };
    let (whole, part) = digits.split_once('.').unwrap_or((digits, "0"));
    let mut out = whole.parse::<u64>().ok()?.checked_mul(by)?;
    if part.len() > 9 || !part.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = 10u64.pow(part.len() as u32);
    out = out.checked_add((u128::from(part.parse::<u64>().ok()?) * u128::from(by) / u128::from(scale)) as u64)?;
    Some(out)
}

/// Those of who runs the machine, that are given back as they were asked for.
pub(crate) const OTHERS: &[(&str, Takes, &str)] = &[
    ("hv-apicv", Yes, "off"),
    ("hv-avic", Yes, "off"),
    ("hv-crash", Yes, "off"),
    ("hv-emsr-bitmap", Yes, "off"),
    ("hv-enforce-cpuid", Yes, "off"),
    ("hv-evmcs", Yes, "off"),
    ("hv-frequencies", Yes, "off"),
    ("hv-ipi", Yes, "off"),
    ("hv-no-nonarch-coresharing", Text, "off"),
    ("hv-passthrough", Yes, "off"),
    ("hv-reenlightenment", Yes, "off"),
    ("hv-relaxed", Yes, "off"),
    ("hv-reset", Yes, "off"),
    ("hv-runtime", Yes, "off"),
    ("hv-spinlocks", Number, "4294967295"),
    ("hv-stimer", Yes, "off"),
    ("hv-stimer-direct", Yes, "off"),
    ("hv-syndbg", Yes, "off"),
    ("hv-synic", Yes, "off"),
    ("hv-time", Yes, "off"),
    ("hv-tlbflush", Yes, "off"),
    ("hv-tlbflush-direct", Yes, "off"),
    ("hv-tlbflush-ext", Yes, "off"),
    ("hv-vapic", Yes, "off"),
    ("hv-vendor-id", Text, ""),
    ("hv-version-id-build", Number, "14393"),
    ("hv-version-id-major", Number, "10"),
    ("hv-version-id-minor", Number, "0"),
    ("hv-version-id-sbranch", Number, "0"),
    ("hv-version-id-snumber", Number, "0"),
    ("hv-version-id-spack", Number, "0"),
    ("hv-vpindex", Yes, "off"),
    ("hv-xmm-input", Yes, "off"),
    ("x-hv-max-vps", Number, "-1"),
    ("x-hv-synic-kvm-only", Yes, "off"),
    ("xen-vapic", Yes, "off"),
];
pub(crate) fn is_of_others(name: &str) -> bool {
    OTHERS.iter().any(|o| o.0 == name)
}
