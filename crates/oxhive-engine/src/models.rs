// Own
// Spec: docs/engine-specs/command-line.md
// Spec: docs/engine-specs/cpu-models.md
//! The names of the models of processor of each architecture (`models.txt`), and what is told of those of x86, which are in oxhive-engine-models.
use crate::engine::Engine;
use crate::orders::architecture;
use oxhive_blocks::options::number::signed;
use oxhive_engine_models::{Chip, Machine, Node, Places, Value, fixed, full, is_model, names, unavailable};
use oxhive_engine_talk::json::{Json, Object, object, text};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::OnceLock;

struct Model {
    name: &'static str,
    /// The one that it is another name of.
    of: Option<&'static str>,
    old: bool,
    /// Nothing of this computer nor of the version changes it.
    fixed: bool,
}
struct Models {
    ending: &'static str,
    told: bool,
    all: Vec<Model>,
}

impl Models {
    /// By its name, or by that of its type.
    fn knows(&self, name: &str) -> bool {
        // Some of these are written in capitals, and with blanks, by those who know them from their makers.
        let plain = |t: &str| t.replace(' ', "-").to_ascii_lowercase();
        let name = plain(name);
        let short = name.strip_suffix(self.ending);
        self.all.iter().map(|one| plain(one.name)).any(|one| one == name || Some(&*one) == short)
    }
}

fn read(text: &'static str, architecture: &str) -> Option<Models> {
    let mut lines = text.lines().filter(|l| !l.starts_with('#'));
    let mut head = lines.by_ref().filter(|l| !l.starts_with(' ')).find_map(|l| {
        let mut parts = l.split('|').map(str::trim);
        parts.next()?.split(' ').any(|a| a == architecture).then_some(parts)
    })?;
    let (ending, told) = (head.next()?, head.next() == Some("told"));
    let one = |word: &'static str| {
        let (word, fixed) = word.strip_suffix('*').map_or((word, false), |w| (w, true));
        let (word, old) = word.strip_suffix('!').map_or((word, false), |w| (w, true));
        let (name, of) = word.split_once('=').map_or((word, None), |(n, of)| (n, Some(of)));
        Model { name, of, old, fixed }
    };
    Some(Models { ending, told, all: lines.take_while(|l| l.starts_with(' ')).flat_map(str::split_whitespace).map(one).collect() })
}

fn here() -> Option<&'static Models> {
    static HERE: OnceLock<Option<Models>> = OnceLock::new();
    HERE.get_or_init(|| read(include_str!("models.txt"), architecture())).as_ref()
}

/// A machine of now: only those of old versions change what a model is.
const NOW: Machine = Machine { version: (255, 255), small: false, chip: Chip::Kernel, places: Places::ONE, keeps_waiting: false };
fn is_x86() -> bool {
    matches!(architecture(), "x86_64" | "i386")
}
/// What would run them. With KVM it is what the kernel says, and nobody gives it here yet.
fn node(e: &Engine) -> Result<Node, Fault> {
    if e.has_kvm() { Err("what the kernel gives to the processors is not told yet".into()) } else { Ok(Node::translated(None)) }
}
/// Whether what `-cpu` says can be, where nothing runs.
pub fn look(text: &str) -> Result<(), String> {
    if !is_x86() {
        return Ok(());
    }
    full(&without_places(text)?, &NOW, &Node::translated(None)).map(drop)
}
/// Where a processor is are properties of it too, and nothing of its model. A machine that has processors says them itself.
fn without_places(text: &str) -> Result<String, String> {
    let name = text.split(',').next().unwrap_or_default();
    let mut left = Vec::new();
    for part in text.split(',') {
        let Some((key, value)) = part.split_once('=').filter(|(k, _)| matches!(*k, "apic-id" | "core-id" | "die-id" | "module-id" | "node-id" | "socket-id" | "thread-id")) else {
            left.push(part);
            continue;
        };
        // -1 in the others is that nobody has said it.
        let range = if key == "apic-id" { 0..=i64::from(u32::MAX) } else { -1..=i64::from(i32::MAX) };
        if signed(value).ok().is_none_or(|n| !range.contains(&n)) {
            return Err(format!("can't apply global {name}-{}-cpu.{part}: Parameter '{key}' expects a number that fits in 32 bits", architecture()));
        }
    }
    Ok(left.join(","))
}

/// Whether there is one with the name that `-cpu` begins with. `None` in an architecture whose names are not of here.
pub fn has(name: &str) -> Option<bool> {
    if is_x86() {
        return Some(is_model(name, &NOW));
    }
    here().map(|m| m.knows(name))
}

fn of_x86(e: &Engine) -> Result<Json, Fault> {
    let node = node(e)?;
    let one = |m: oxhive_engine_models::Name| {
        let lacks = unavailable(&m.name, &NOW, &node).into_iter().map(Json::from).collect();
        let out = object([
            ("name", m.name.as_str().into()),
            ("typename", format!("{}-{}-cpu", m.name, architecture()).into()),
            ("static", (m.name == "base").into()),
            ("migration-safe", (!matches!(&*m.name, "max" | "host")).into()),
            ("deprecated", m.deprecated.into()),
            ("unavailable-features", Json::List(lacks)),
        ]);
        match (out, m.is) {
            (Json::Object(o), Some(is)) => o.with("alias-of", is).into(),
            (out, _) => out,
        }
    };
    Ok(Json::List(names(&NOW).into_iter().map(one).collect()))
}

/// A model as `-cpu` says it.
fn as_option(model: &Object) -> Result<String, Fault> {
    let mut out = text(model, "name").to_string();
    for (key, value) in model.get("props").and_then(Json::object).into_iter().flat_map(Object::iter) {
        let value = match value {
            Json::Bool(b) => if *b { "on" } else { "off" }.to_string(),
            Json::Text(t) if !t.contains(',') => t.clone(),
            Json::Int(n) => n.to_string(),
            Json::Uint(n) => n.to_string(),
            _ => return Err(format!("the value of '{key}' cannot be of a processor").into()),
        };
        out.push_str(&format!(",{key}={value}"));
    }
    Ok(out)
}

fn expansion(e: &Engine, a: &Object) -> Result<Json, Fault> {
    if !is_x86() {
        return Err("the models of this architecture are not told yet".into());
    }
    let model = a.get("model").and_then(Json::object).ok_or("Parameter 'model' is missing")?;
    let name = text(model, "name");
    if !is_model(name, &NOW) {
        return Err(format!("CPU model '{name}' not found").into());
    }
    let (asked, node) = (as_option(model)?, node(e)?);
    let one = |(name, value)| (name, match value {
        Value::Yes(b) => Json::from(b),
        Value::Number(n) => i64::try_from(n).map(Json::from).or_else(|_| u64::try_from(n).map(Json::from)).unwrap_or(Json::Null),
        Value::Text(t) => t.into(),
    });
    // Those of who has the processor: nobody has this one.
    let of_nobody = [("memory", "".into()), ("realized", false.into()), ("start-powered-off", false.into()), ("hotplugged", false.into())];
    let (name, props) = match text(a, "type") {
        "static" => ("base", object(fixed(&asked, &NOW, &node)?.into_iter().map(one))),
        _ => (name, object(full(&asked, &NOW, &node)?.into_iter().map(one).chain(of_nobody))),
    };
    Ok(object([("model", object([("name", name.into()), ("props", props)]))]))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::QUERY_CPU_DEFINITIONS, "x86 with KVM refuses it, and s390x does not say what it cannot give", |e, _| {
        if is_x86() {
            return of_x86(e);
        }
        let m = here().filter(|m| m.told).ok_or("the models of this architecture are not told yet")?;
        let one = |one: &Model| {
            let kind = format!("{}{}", one.of.unwrap_or(one.name), m.ending);
            object([("name", one.name.into()), ("typename", kind.into()), ("static", one.fixed.into()), ("deprecated", one.old.into())])
        };
        Ok(Json::List(m.all.iter().map(one).collect()))
    }),
    Order::lacking(orders::QUERY_CPU_MODEL_EXPANSION, "only x86 tells it, and not with KVM", expansion),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_is_not_of_the_model() {
        assert_eq!(without_places("qemu64,apic-id=0,sse3=on,socket-id=0x1"), Ok("qemu64,sse3=on".into()));
        for bad in ["qemu64,apic-id=x", "qemu64,apic-id=0x100000000", "qemu64,core-id=-2"] {
            assert!(without_places(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn the_table_is_read() {
        let of = |a: &str| read(include_str!("models.txt"), a);
        assert!(of("x86_64").is_none());
        let ppc = of("ppc").unwrap();
        let g4 = ppc.all.iter().find(|m| m.name == "7400").unwrap();
        assert_eq!((ppc.ending, ppc.told, g4.of, g4.old), ("-powerpc-cpu", true, Some("7400_v2.9"), false));
        assert!(of("s390x").unwrap().all.iter().any(|m| m.name == "z14-base" && m.fixed));
        let last = of("xtensaeb").unwrap();
        assert_eq!((last.told, last.all.len()), (false, 2));
        let avr = of("avr").unwrap();
        assert!(avr.knows("avr6") && avr.knows("avr6-avr-cpu") && avr.knows("AVR6") && !avr.knows("avr6-cpu") && !avr.knows("-avr-cpu"));
        // Every name is there once, and one that is of another is of one that is there.
        for a in ["aarch64", "alpha", "arm", "avr", "hppa", "loongarch64", "m68k", "microblazeel", "mips", "mips64el", "or1k", "ppc", "ppc64", "riscv32", "riscv64", "rx", "s390x", "sh4eb", "sparc", "sparc64", "tricore", "xtensa"] {
            let m = of(a).unwrap();
            for one in &m.all {
                assert_eq!(m.all.iter().filter(|o| o.name == one.name).count(), 1, "{a} {}", one.name);
                assert!(one.of.is_none_or(|of| m.all.iter().any(|o| o.name == of)), "{a} {}", one.name);
            }
        }
    }
}
