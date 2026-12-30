// Spec: docs/engine-specs/objects.md
// Spec: docs/engine-specs/qmp.md
//! The orders that read and write what a machine has, by its path.
use crate::engine::Engine;
use oxhive_engine_base::{self as base, Opt, Options, Slot};
use oxhive_engine_boards::board::{BY_NAME, Thing, Value};
use oxhive_engine_talk::json::{Json, nothing, text};
use oxhive_engine_talk::objects::{Object, Property, Tree};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;

/// `/machine`, once there is one. Its type is the name of the board and `-machine`.
pub struct Machine(pub String);
impl Object for Machine {
    fn kind(&self) -> &str {
        &self.0
    }
}

/// Something of a board, or a device that was asked for: what it says of itself does not change, but for what is `Live`.
struct Shown {
    kind: String,
    values: Vec<(String, Value)>,
    /// If something is.
    machine: Option<Arc<base::Machine>>,
}

/// From where to where a type of whole number goes.
fn limits(kind: &str) -> (i128, i128) {
    let bits = kind.trim_start_matches(|c: char| !c.is_ascii_digit()).parse().ok().filter(|b| (1..=64).contains(b)).unwrap_or(if kind == "bool" { 1 } else { 64 });
    if kind.starts_with("int") { (-(1 << (bits - 1)), (1 << (bits - 1)) - 1) } else { (0, (1 << bits) - 1) }
}
impl Object for Shown {
    fn kind(&self) -> &str {
        &self.kind
    }
    fn properties(&self) -> Vec<Property> {
        let kind = |v: &Value| match v {
            Value::Yes(_) => "bool".to_string(),
            Value::Number(kind, _) | Value::Text(kind, _) | Value::Live(kind, _) => kind.to_string(),
            Value::Link(of, _) => format!("link<{of}>"),
        };
        self.values.iter().map(|(name, v)| Property::new(name.as_str(), kind(v))).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        match self.values.iter().find(|(n, _)| n == name) {
            Some((_, Value::Yes(on))) => Ok((*on).into()),
            Some((_, Value::Number(_, n))) => Ok((*n).into()),
            Some((_, Value::Text(_, t) | Value::Link(_, t))) => Ok(t.as_str().into()),
            Some((_, Value::Live(kind, at))) => {
                let mut b = [0; 8];
                self.machine.as_ref().ok_or("it has no machine")?.door().read(BY_NAME, *at, &mut b);
                Ok(match (*kind, u64::from_le_bytes(b)) {
                    ("bool", n) => (n != 0).into(),
                    (kind, n) if kind.starts_with("int") => n.cast_signed().into(),
                    (_, n) => n.into(),
                })
            }
            None => Err(format!("Property '{}.{name}' not found", self.kind).into()),
        }
    }
    fn set(&self, name: &str, value: &Json) -> Result<(), Fault> {
        let live = self.values.iter().find_map(|(n, v)| if let Value::Live(kind, at) = v { (n == name).then_some((*kind, *at)) } else { None });
        let (Some((kind, at)), Some(machine)) = (live, &self.machine) else {
            return Err(format!("Property '{}.{name}' is not writable", self.kind).into());
        };
        let n = match value {
            Json::Bool(b) if kind == "bool" => i128::from(*b),
            Json::Int(n) if kind != "bool" => i128::from(*n),
            Json::Uint(n) if kind != "bool" => i128::from(*n),
            _ => return Err(format!("Invalid parameter type for '{name}', expected: {}", if kind == "bool" { "boolean" } else { "integer" }).into()),
        };
        let (least, most) = limits(kind);
        if !(least..=most).contains(&n) {
            return Err(format!("Parameter '{name}' expects {kind}").into());
        }
        machine.door().write(BY_NAME, at, &(n as u64).to_le_bytes());
        Ok(())
    }
}

/// Puts what a machine has in the tree, and gives the whole path of each device.
pub fn fill(tree: &Tree, machine: &Arc<base::Machine>, all: impl Iterator<Item = Thing>) -> Result<Vec<(String, Arc<Slot>)>, Fault> {
    let mut paths = Vec::new();
    for Thing { path, kind, values, slot } in all {
        let (under, name) = path.rsplit_once('/').ok_or_else(|| Fault::from(format!("'{path}' is no whole path")))?;
        let path = tree.add(if under.is_empty() { "/" } else { under }, name, Arc::new(Shown { kind, machine: values.iter().any(|(_, v)| matches!(v, Value::Live(..))).then(|| machine.clone()), values }))?;
        paths.extend(slot.map(|s| (path, s)));
    }
    Ok(paths)
}

/// What a device that was asked for says of itself: what all have, and what was said of it.
pub fn of_device(said: &Options, known: &[Opt]) -> Vec<(String, Value)> {
    let mut all = vec![("realized".to_string(), Value::Yes(true)), ("hotplugged".to_string(), Value::Yes(false))];
    for o in known {
        let value = match o.kind {
            "yes" => said.yes(o.name).ok().flatten().map(Value::Yes),
            "number" => said.number(o.name).ok().flatten().map(|n| Value::Number("uint64", n)),
            _ => said.text(o.name).map(|t| Value::Text("str", t.into())),
        };
        all.extend(value.map(|v| (o.name.to_string(), v)));
    }
    all
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new(orders::QOM_LIST, |e, a| e.tree.list(text(a, "path"))),
    Order::new(orders::QOM_GET, |e, a| e.tree.get(text(a, "path"), text(a, "property"))),
    Order::new(orders::QOM_SET, |e, a| {
        // The devices are not in the tree yet, and this one of theirs can change while the machine goes on.
        if text(a, "property") == "drive"
            && let Some(drive) = e.drive_of(text(a, "path"))
        {
            let to = a.get("value").and_then(Json::text).ok_or("Invalid parameter type for 'drive', expected: string")?;
            e.drives.change(drive, to)?;
            return Ok(nothing());
        }
        e.tree.set(text(a, "path"), text(a, "property"), a.get("value").unwrap_or(&Json::Null))?;
        Ok(nothing())
    }),
];
