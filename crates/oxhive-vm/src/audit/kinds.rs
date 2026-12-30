//! What each field of a request may be, as the description of the API says it: a number, one word of a few or any text. What is
//! written in the place of a number or of one of those words may be anything, also a password that somebody pasted there.

use super::actions::{ACTIONS, Action};
use crate::nodes::NOT_KNOWN;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

#[derive(Clone, Debug, Default, PartialEq)]
struct Kind {
    /// Whatever this is, it may be any text.
    text: bool,
    words: BTreeSet<String>,
}

type Key = (&'static str, &'static str, &'static str);
/// Only of the fields that are not of any text.
static KINDS: LazyLock<HashMap<Key, Kind>> = LazyLock::new(|| {
    let all: Value = serde_json::from_str(include_str!("../openapi.json")).unwrap_or_default();
    let of = |a: &'static Action| {
        let body = &all["paths"][a.path][a.method.to_lowercase()]["requestBody"]["content"]["application/json"]["schema"];
        a.body.iter().filter_map(|f| Some(((a.method, a.path, name(f)), kind(&all, body, name(f)))).filter(|(_, k)| !k.text))
    };
    ACTIONS.iter().flat_map(of).collect()
});

/// Without what says how it is kept.
pub fn name(field: &'static str) -> &'static str {
    field.split(['?', '#', '=']).next().unwrap_or(field)
}

/// The types that a schema may be, one by one.
fn each<'a>(all: &'a Value, schema: &'a Value, out: &mut Vec<&'a Value>, depth: u8) {
    if depth > 12 {
        return out.push(&Value::Null);
    }
    if let Some(name) = schema["$ref"].as_str() {
        return each(all, &all["components"]["schemas"][name.rsplit('/').next().unwrap_or(name)], out, depth + 1);
    }
    match ["anyOf", "oneOf", "allOf"].iter().find_map(|k| schema[k].as_array()) {
        Some(l) => l.iter().for_each(|s| each(all, s, out, depth + 1)),
        None => out.push(schema),
    }
}

fn kind(all: &Value, body: &Value, field: &str) -> Kind {
    let mut now = vec![];
    each(all, body, &mut now, 0);
    for part in field.split('.') {
        let mut next = vec![];
        for s in now {
            let inner = if part == "*" { s.get("items") } else { s["properties"].get(part) };
            inner.into_iter().for_each(|i| each(all, i, &mut next, 0));
        }
        now = next;
    }
    let mut k = Kind { text: now.is_empty(), ..Kind::default() };
    now.iter().for_each(|s| add(all, s, &mut k, 0));
    k
}

fn add(all: &Value, s: &Value, k: &mut Kind, depth: u8) {
    let words = s["enum"].as_array().map(Vec::as_slice).or(s.get("const").map(std::slice::from_ref));
    if let Some(words) = words {
        return k.words.extend(words.iter().filter_map(|w| w.as_str().map(String::from)));
    }
    let types: Vec<&str> = s["type"].as_str().into_iter().chain(s["type"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect();
    k.text |= types.is_empty() || depth > 12;
    for t in types {
        match t {
            "integer" | "number" | "boolean" | "null" => {}
            "array" if depth <= 12 => {
                let mut inner = vec![];
                each(all, &s["items"], &mut inner, 0);
                inner.into_iter().for_each(|i| add(all, i, k, depth + 1));
            }
            _ => k.text = true,
        }
    }
}

/// The same, with nothing that such a field cannot be.
pub fn only(action: &'static Action, field: &'static str, v: Value) -> Value {
    if field.ends_with("hardware_address") {
        return address(v);
    }
    match KINDS.get(&(action.method, action.path, field)) {
        Some(k) => cut(k, v),
        None => v,
    }
}

/// Of a card, or empty.
fn address(v: Value) -> Value {
    match v {
        Value::Array(l) => l.into_iter().map(address).collect(),
        Value::String(s) if s.is_empty() => s.into(),
        Value::String(s) => crate::shared::mac_of(&s).unwrap_or(NOT_KNOWN.into()).into(),
        Value::Null => Value::Null,
        _ => NOT_KNOWN.into(),
    }
}

fn cut(k: &Kind, v: Value) -> Value {
    match v {
        Value::String(s) if !k.words.contains(&s) => NOT_KNOWN.into(),
        Value::Array(l) => l.into_iter().map(|v| cut(k, v)).collect(),
        v => v,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn each_field_is_only_what_the_api_says() {
        let of = |method: &str, path: &str| ACTIONS.iter().find(|a| a.method == method && a.path == path).unwrap();
        let machine = of("PUT", "/vms/{id}");
        for (field, good, bad) in [
            ("cores", json!(4), json!("hunter2")),
            ("tpm", json!(true), json!("hunter2")),
            ("firmware", json!("uefi"), json!("hunter2")),
            ("networks.*.mode", json!(["user", null]), json!(["hunter2"])),
            ("resources.importance", json!("critical"), json!("hunter2")),
        ] {
            assert_eq!(only(machine, field, good.clone()), good, "{field}");
            assert!(!only(machine, field, bad).to_string().contains("hunter2"), "{field}");
        }
        assert_eq!(only(machine, "name", json!("web")), "web");
        assert_eq!(only(machine, "networks.*.hardware_address", json!(["00-50-56-AB-00-01", "", null, "hunter2", 7])), json!(["00:50:56:ab:00:01", "", null, NOT_KNOWN, NOT_KNOWN]));
        // Null is every machine, and there is a list for each rule.
        let company = of("PUT", "/oidc");
        assert_eq!(only(company, "rules.*.access.vms", json!([[100, 101], null])), json!([[100, 101], null]));
        assert_eq!(only(company, "rules.*.access.vms", json!([["hunter2", 101]])), json!([[NOT_KNOWN, 101]]));
        assert_eq!(only(of("POST", "/arm/linux"), "system", json!("debian-13")), "debian-13");
        assert_eq!(only(of("PUT", "/vpn/settings"), "on", json!("hunter2")), NOT_KNOWN);
        // A path or a type that changes its place would leave them all as any text.
        assert!(KINDS.len() > 200, "{}", KINDS.len());
    }
}
