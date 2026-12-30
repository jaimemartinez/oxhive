// Spec: docs/engine-specs/cpu-models.md
//! What is said of the models to who manages the machines: `query-cpu-definitions` and `query-cpu-model-expansion`.

use crate::asked::{OTHERS, SETTINGS, Takes, number, yes};
use crate::data::WORDS;
use crate::node::Node;
use crate::processor::{Machine, Processor, prepared};

/// The value of a property.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Value {
    Yes(bool),
    Number(i128),
    Text(String),
}

/// The features of a model that this node cannot give, with the name that is said: `kvm` if it only is with KVM, and `type` if it cannot be made at all.
pub fn unavailable(name: &str, machine: &Machine, node: &Node) -> Vec<&'static str> {
    if name == "host" && !node.kvm {
        return vec!["kvm"];
    }
    match prepared(name, machine, node) {
        Ok(p) => node.lacks(&p.wanted).names(),
        Err(_) => vec!["type"],
    }
}

/// Where the board puts it: nothing until it does.
const PLACES: [&str; 6] = ["core-id", "die-id", "module-id", "node-id", "socket-id", "thread-id"];
/// What a static expansion says besides its features.
const FIXED: [&str; 8] = ["family", "lmce", "min-level", "min-xlevel", "model", "model-id", "stepping", "vendor"];

/// Every property with its value, as `full` says them: before what the node lacks is taken away. Those of the board (`memory`, `realized`, `start-powered-off`, `hotplugged`) are of who has it.
/// `host` has them without KVM too, and they are those of `max`.
pub fn full(text: &str, machine: &Machine, node: &Node) -> Result<Vec<(&'static str, Value)>, String> {
    let p = prepared(text, machine, node)?;
    let mut out: Vec<(&str, Value)> = WORDS.iter().flat_map(|w| w.names).flat_map(|n| n.1).map(|n| (*n, Value::Yes(p.wanted.has(n)))).collect();
    out.sort_by_key(|p| p.0);
    out.dedup_by_key(|p| p.0);
    let only_whole = |name: &str| matches!(name, "migratable" | "host-cache-info");
    for (name, takes, _) in SETTINGS.iter().filter(|s| s.0 != "tsc-freq" && (p.whole || !only_whole(s.0))) {
        out.push((name, p.setting(name, *takes)));
    }
    out.push(("lbr_fmt", p.setting("lbr-fmt", Takes::Number)));
    for (name, takes, by_itself) in OTHERS {
        let given = p.others.iter().rev().find_map(|o| o.strip_prefix(name)?.strip_prefix('=')).unwrap_or(by_itself);
        out.push((name, value(given, *takes)));
    }
    out.push(("apic-id", Value::Number(0xffff_ffff)));
    out.extend(PLACES.map(|n| (n, Value::Number(-1))));
    Ok(out)
}

/// Those that say the model over `base`, as `static` says them.
pub fn fixed(text: &str, machine: &Machine, node: &Node) -> Result<Vec<(&'static str, Value)>, String> {
    let first = |name: &str| WORDS.iter().flat_map(|w| w.names).any(|n| n.1[0] == name);
    let mut all = full(text, machine, node)?;
    all.retain(|(name, _)| FIXED.contains(name) || first(name));
    Ok(all)
}

fn value(s: &str, takes: Takes) -> Value {
    match takes {
        Takes::Yes => Value::Yes(yes(s).unwrap_or(false)),
        Takes::Number | Takes::Hertz => Value::Number(s.parse().ok().or_else(|| number(s).map(Into::into)).unwrap_or(0)),
        Takes::Text | Takes::Vendor => Value::Text(s.into()),
    }
}

impl Processor {
    fn setting(&self, name: &str, takes: Takes) -> Value {
        let [low, high, last, seven] = self.levels;
        // The model that translates everything has its family later, when it is made.
        let later = self.whole && !self.node.kvm;
        let kind = |n: usize, name| if later && !self.settings.given(name) { 0 } else { self.kind[n].into() };
        Value::Number(match name {
            "level" | "min-level" => low.into(),
            "xlevel" | "min-xlevel" => high.into(),
            "xlevel2" | "min-xlevel2" => last.into(),
            "level-func7" => seven.into(),
            "family" => kind(0, name),
            "model" => kind(1, name),
            "stepping" => kind(2, name),
            "tsc-frequency" => self.tsc.unwrap_or(0).into(),
            "model-id" => return Value::Text(self.id.clone()),
            "vendor" => return Value::Text(String::from_utf8_lossy(&self.vendor).trim_end_matches('\0').into()),
            "legacy-cache" if !self.settings.given(name) => return Value::Yes(!self.has_own_caches),
            _ => return value(self.settings.text(name).unwrap_or(""), takes),
        })
    }
}
