// Spec: docs/engine-specs/objects.md
// Spec: docs/engine-specs/qmp.md
//! The orders that read and write what a machine has, by its path.
use crate::engine::Engine;
use oxhive_engine_talk::json::{Json, nothing, text};
use oxhive_engine_talk::objects::Object;
use oxhive_engine_talk::qmp::{Order, orders};

/// `/machine`, once there is one. Its type is the name of the board and `-machine`.
pub struct Machine(pub String);
impl Object for Machine {
    fn kind(&self) -> &str {
        &self.0
    }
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
