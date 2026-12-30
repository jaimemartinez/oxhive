// Spec: docs/engine-specs/objects.md
// Spec: docs/engine-specs/qmp.md
//! The orders that read and write what a machine has, by its path.
use crate::clock::Battery;
use crate::engine::Engine;
use oxhive_engine_base::{Opt, Options, Slot};
use oxhive_engine_boards::board::{Thing, Value};
use oxhive_engine_talk::json::{Json, nothing, text};
use oxhive_engine_talk::objects::{Object, Property, Tree};
use oxhive_engine_talk::qmp::{Fault, Order, orders};
use std::sync::Arc;

/// `/machine`, once there is one. Its type is the name of the board and `-machine`.
pub struct Machine {
    pub kind: String,
    /// The clock that says the time of the guest.
    pub battery: Option<Arc<Battery>>,
}
impl Object for Machine {
    fn kind(&self) -> &str {
        &self.kind
    }
    fn properties(&self) -> Vec<Property> {
        self.battery.iter().map(|_| Property::new("rtc-time", "struct tm")).collect()
    }
    fn get(&self, _: &str) -> Result<Json, Fault> {
        self.battery.as_ref().ok_or_else(|| Fault::from("this machine has no clock"))?.date()
    }
}

/// Something of a board, or a device that was asked for: what it says of itself does not change.
struct Shown {
    kind: String,
    values: Vec<(String, Value)>,
}
impl Object for Shown {
    fn kind(&self) -> &str {
        &self.kind
    }
    fn properties(&self) -> Vec<Property> {
        let kind = |v: &Value| match v {
            Value::Yes(_) => "bool".to_string(),
            Value::Number(kind, _) | Value::Text(kind, _) => kind.to_string(),
            Value::Link(of, _) => format!("link<{of}>"),
        };
        self.values.iter().map(|(name, v)| Property::new(name.as_str(), kind(v))).collect()
    }
    fn get(&self, name: &str) -> Result<Json, Fault> {
        match self.values.iter().find(|(n, _)| n == name) {
            Some((_, Value::Yes(on))) => Ok((*on).into()),
            Some((_, Value::Number(_, n))) => Ok((*n).into()),
            Some((_, Value::Text(_, t) | Value::Link(_, t))) => Ok(t.as_str().into()),
            None => Err(format!("Property '{}.{name}' not found", self.kind).into()),
        }
    }
}

/// Puts what a machine has in the tree, and gives the whole path of each device.
pub fn fill(tree: &Tree, all: impl Iterator<Item = Thing>) -> Result<Vec<(String, Arc<Slot>)>, Fault> {
    let mut paths = Vec::new();
    for Thing { path, kind, values, slot } in all {
        let (under, name) = path.rsplit_once('/').ok_or_else(|| Fault::from(format!("'{path}' is no whole path")))?;
        let path = tree.add(if under.is_empty() { "/" } else { under }, name, Arc::new(Shown { kind, values }))?;
        paths.extend(slot.map(|s| (path, s)));
    }
    Ok(paths)
}

/// What a device that was asked for says of itself: what all have, and what was said of it.
pub fn of_device(said: &Options, known: &[Opt], later: bool) -> Vec<(String, Value)> {
    let mut all = vec![("realized".to_string(), Value::Yes(true)), ("hotplugged".to_string(), Value::Yes(later))];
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
            e.drives.change(&drive, to)?;
            return Ok(nothing());
        }
        e.tree.set(text(a, "path"), text(a, "property"), a.get("value").unwrap_or(&Json::Null))?;
        Ok(nothing())
    }),
];
