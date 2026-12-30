// Own
// Spec: docs/engine-specs/command-line.md
//! The names of the models of processor of the architectures that are not x86, as `oxhive_engine_models::others` has them. Those of x86 are in the rest of that crate.
use crate::cpu;
use crate::engine::Engine;
use crate::orders::architecture;
use oxhive_engine_models::others::{Has, How, Others, others};
use oxhive_engine_models::{Machine, Node, Value, fixed, full, is_model, names, unavailable};
use oxhive_engine_talk::json::{Json, Object, object};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::OnceLock;

fn here() -> Option<&'static Others> {
    static HERE: OnceLock<Option<Others>> = OnceLock::new();
    HERE.get_or_init(|| others(architecture())).as_ref()
}

/// Whether there is one with the name that `-cpu` begins with. `None` in an architecture whose names are not of here.
pub fn has(name: &str) -> Option<bool> {
    // Some of these are written in capitals, and with blanks, by those who know them from their makers.
    let plain = |t: &str| t.replace(' ', "-").to_ascii_lowercase();
    let name = plain(name);
    // By its name, or by that of its type.
    here().map(|m| {
        let short = name.strip_suffix(m.ending);
        m.models.iter().map(|one| plain(one.name)).any(|one| one == name || Some(&*one) == short)
    })
}

/// Those of x86, as this node can give them.
fn ours(e: &Engine) -> (Machine, Node) {
    let node = e.processors.get().map_or_else(|| Node::translated(None), |p| p.node().clone());
    (cpu::machine(e.wanted.shape.places, e.board.is_small()), node)
}
fn is_x86() -> bool {
    matches!(architecture(), "x86_64" | "i386")
}
fn definitions(e: &Engine) -> Vec<Json> {
    let (machine, node) = ours(e);
    let all = names(&machine).into_iter().map(|one| {
        let lacks: Vec<Json> = unavailable(&one.name, &machine, &node).into_iter().map(Json::from).collect();
        let mut out = vec![
            ("name", one.name.as_str().into()),
            ("typename", format!("{}-{}-cpu", one.name, architecture()).into()),
            ("unavailable-features", Json::List(lacks)),
            // `max` and `host` are what each computer has.
            ("migration-safe", (!matches!(&one.name[..], "max" | "host")).into()),
            ("static", (one.name == "base").into()),
            ("deprecated", one.deprecated.into()),
        ];
        out.extend(one.is.map(|of| ("alias-of", of.into())));
        object(out)
    });
    all.collect()
}

/// What is given with the name, as `-cpu` has it.
fn written(name: &str, given: Option<&Json>) -> Result<String, String> {
    let mut text = name.to_string();
    let Some(given) = given else { return Ok(text) };
    let Json::Object(given) = given else { return Err("Invalid parameter type for 'model.props', expected: object".into()) };
    for (name, value) in given.iter() {
        let value = match value {
            Json::Bool(on) => if *on { "on" } else { "off" }.to_string(),
            Json::Int(n) => n.to_string(),
            Json::Uint(n) => n.to_string(),
            Json::Text(t) => t.clone(),
            _ => return Err(format!("Invalid parameter type for '{name}', expected: string")),
        };
        // They are divided by commas.
        if [name, &value].iter().any(|t| t.contains(',')) || name.contains('=') {
            return Err(format!("Property '{name}' cannot have a comma"));
        }
        text += &format!(",{name}={value}");
    }
    Ok(text)
}

fn expanded(e: &Engine, asked: &Object) -> Result<Json, Fault> {
    let Some(Json::Object(model)) = asked.get("model") else { return Err("Parameter 'model' is missing".into()) };
    let name = model.get("name").and_then(Json::text).unwrap_or_default();
    let fixed_only = asked.get("type").and_then(Json::text) == Some("static");
    if !is_x86() {
        return of_others(name, model.get("props"), if fixed_only { How::Static } else { How::Full });
    }
    let (machine, node) = ours(e);
    if !is_model(name, &machine) {
        return Err(format!("CPU model '{name}' not found").into());
    }
    let text = written(name, model.get("props"))?;
    let said = if fixed_only { fixed(&text, &machine, &node)? } else { full(&text, &machine, &node)? };
    let mut props = Object::new();
    for (name, value) in said {
        props.set(name, json(value));
    }
    if !fixed_only {
        // One that is made only to be looked at is in no machine.
        props.set("realized", false.into());
        props.set("hotplugged", false.into());
        props.set("start-powered-off", false.into());
        props.set("memory", "/machine/unattached/system[0]".into());
    }
    let name = if fixed_only { "base" } else { name };
    Ok(object([("model", object([("name", name.into()), ("props", Json::Object(props))]))]))
}
fn json(value: Value) -> Json {
    match value {
        Value::Yes(on) => on.into(),
        Value::Number(n) => i64::try_from(n).map(Json::Int).or_else(|_| u64::try_from(n).map(Json::Uint)).unwrap_or(Json::Null),
        Value::Text(t) => t.into(),
    }
}

/// Those that nobody changes. What changes with what is given is of the translator of each one.
fn of_others(name: &str, given: Option<&Json>, how: How) -> Result<Json, Fault> {
    let m = here().ok_or("the models of this architecture are not told yet")?;
    let Some(model) = m.model(name) else { return Err(format!("CPU model '{name}' not found").into()) };
    if let Some(Json::Object(given)) = given {
        if let Some(wrong) = given.iter().find_map(|(p, _)| m.wrong(model, p)) {
            return Err(wrong.into());
        }
        if !given.is_empty() {
            return Err("what a model has with other properties is not told yet in this architecture".into());
        }
    }
    let said = m.said(how, name).ok_or("this way of saying a model is not there in this architecture")?;
    let props = said.has.iter().map(|(name, has)| {
        let has = match has {
            Has::Yes(on) => (*on).into(),
            Has::Text(t) => t.parse().map(Json::Int).unwrap_or_else(|_| (*t).into()),
        };
        (*name, has)
    });
    let mut out = vec![("name", said.name.unwrap_or(name).into())];
    let props: Object = props.collect();
    if !props.is_empty() {
        out.push(("props", Json::Object(props)));
    }
    let mut all = vec![("model", object(out))];
    if architecture() == "s390x" {
        all.push(("deprecated-props", Json::List(Vec::new())));
    }
    Ok(object(all))
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::lacking(orders::QUERY_CPU_DEFINITIONS, "s390x does not say what it cannot give", |e, _| {
        if is_x86() {
            return Ok(Json::List(definitions(e)));
        }
        let m = here().filter(|m| m.told).ok_or("the models of this architecture are not told yet")?;
        let all = m.models.iter().map(|one| {
            let kind = format!("{}{}", one.of.unwrap_or(one.name), m.ending);
            object([("name", one.name.into()), ("typename", kind.into()), ("static", one.fixed.into()), ("deprecated", one.old.into())])
        });
        Ok(Json::List(all.collect()))
    }),
    Order::lacking(orders::QUERY_CPU_MODEL_EXPANSION, "outside of x86 it refuses other properties than those that the model has", expanded),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_given_is_written_as_in_the_line() {
        let given = object([("avx", true.into()), ("stepping", Json::Int(3)), ("vendor", "GenuineIntel".into())]);
        assert_eq!(written("qemu64", Some(&given)).unwrap(), "qemu64,avx=on,stepping=3,vendor=GenuineIntel");
        assert_eq!(written("qemu64", None).unwrap(), "qemu64");
        // Nobody puts another property inside of one.
        assert!(written("qemu64", Some(&object([("model-id", "a,vmx=on".into())]))).is_err());
        assert!(written("qemu64", Some(&object([("a", object([]))]))).is_err());
    }
}
