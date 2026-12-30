// Spec: docs/engine-specs/objects.md
// Spec: docs/engine-specs/qmp.md
//! The orders that read and write what a machine has, by its path.
use crate::engine::Engine;
use oxhive_engine_talk::json::Json;
use oxhive_engine_talk::objects::Object;
use oxhive_engine_talk::qmp::{Fault, Kind, Member, Order, may, must};

/// `/machine`, once there is one. Its type is the name of the board and `-machine`.
pub struct Machine(pub String);
impl Object for Machine {
    fn kind(&self) -> &str {
        &self.0
    }
}

const PATH: Member = must("path", Kind::Text);
const PROPERTY: Member = must("property", Kind::Text);
const INFO: Kind = Kind::Object(&[must("name", Kind::Text), must("type", Kind::Text), may("description", Kind::Text), may("default-value", Kind::Any)]);

fn text<'a>(all: &'a Json, name: &str) -> &'a str {
    all.get(name).and_then(Json::text).unwrap_or_default()
}

pub const ORDERS: &[Order<Engine>] = &[
    Order::new("qom-list", &[PATH], Kind::List(&INFO), |e: &Engine, a: &Json| e.tree.list(text(a, "path"))).early(),
    Order::new("qom-get", &[PATH, PROPERTY], Kind::Any, |e: &Engine, a: &Json| e.tree.get(text(a, "path"), text(a, "property"))).early(),
    Order::new("qom-set", &[PATH, PROPERTY, must("value", Kind::Any)], Kind::NOTHING, |e: &Engine, a: &Json| -> Result<Json, Fault> {
        e.tree.set(text(a, "path"), text(a, "property"), a.get("value").unwrap_or(&Json::Null))?;
        Ok(Json::Object(Vec::new()))
    })
    .early(),
];
