// Spec: docs/engine-specs/objects.md
// Spec: docs/engine-specs/qmp.md
//! The orders that read and write what a machine has, by its path.
use crate::clock::Battery;
use crate::engine::Engine;
use oxhive_engine_talk::json::{Json, nothing, text};
use oxhive_engine_talk::objects::{Object, Property};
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
