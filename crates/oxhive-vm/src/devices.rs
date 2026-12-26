//! The devices of the node that machines can have. What touches the node is done by `oxhive-devices`,
//! and what touches the machine, in `manager/devices.rs`. The design is in docs/DEVICES.md.

use crate::access::{Permission::DevicesUse, What};
use crate::api::{Accepted, App};
use crate::error::{Error, Result};
use crate::manager::Manager;
use crate::model::Vm;
use crate::users_api::me;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router, extract::{Path, State}};
use oxhive_devices::proto::{Bus, Fault, Id, SOCKET};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::RwLock;

/// One that a machine has, also while it is not plugged in.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Held {
    /// The port of the machine where it is. Cards of the node have those from 11.
    pub slot: u8,
    pub device: Id,
    /// What they were when it was given: nobody can ask them while they are not here.
    pub name: String,
    pub what: String,
    /// The machine also starts without it.
    #[serde(default)]
    pub optional: bool,
}

impl Held {
    /// Whether a system can be in it. The rest is only tried when nothing else starts.
    pub fn may_start(&self) -> bool {
        ["Drive", "NVMe drive", "Drive controller"].contains(&self.what.as_str())
    }

    /// To be read inside a sentence.
    pub fn said(&self) -> String {
        format!("{} ({})", self.name, if self.what == "Other" { if self.device.bus == Bus::Pci { "card".into() } else { "USB device".into() } } else { self.what.to_lowercase() })
    }
}

impl Vm {
    /// For what cannot be done with them. `why` begins the sentence.
    pub fn require_no_devices(&self, why: &str) -> Result<()> {
        if self.devices.is_empty() {
            return Ok(());
        }
        let list: Vec<_> = self.devices.iter().map(Held::said).collect();
        Err(Error::conflict(format!("{why}, and this machine has devices of this node: {}. Take them away from it first", list.join(", "))))
    }

    /// For what writes its memory down, or gives it the memory of before. That memory goes on with each device as it
    /// left it, and nobody can put a real one back as it was, nor take out one that the memory still has.
    pub fn require_memory_without_devices(&self) -> Result<()> {
        self.require_no_devices("Its memory cannot be kept or brought back together with a device")
    }
}

pub struct Service(pub(crate) RwLock<PathBuf>);

impl Default for Service {
    fn default() -> Self {
        Self(RwLock::new(SOCKET.into()))
    }
}

impl Manager {
    pub fn use_devices_service(&self, socket: PathBuf) {
        *self.devices.0.write().unwrap() = socket;
    }

    /// `state` is `ok`, `absent` (the service is not there) or `error`.
    pub async fn node_devices(&self) -> Value {
        match self.all_devices().await {
            Ok(list) => {
                let of = self.holders();
                let list: Vec<_> = list.iter().map(|d| {
                    let vm = of.iter().find(|(_, id)| *id == d.port || Some(id) == d.serial.as_ref()).map(|(vm, _)| vm);
                    json!({ "bus": d.bus, "serial": d.serial, "port": d.port, "twins": d.twins, "name": d.name, "what": d.what, "place": d.place, "why": d.why, "notes": d.notes, "vm": vm })
                }).collect();
                json!({ "state": "ok", "data": list })
            }
            Err(Fault::Absent(m)) => json!({ "state": "absent", "message": m }),
            Err(e) => json!({ "state": "error", "message": e.to_string() }),
        }
    }
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/devices", get(list))
        .route("/vms/{id}/devices", post(give))
        .route("/vms/{id}/devices/{slot}", put(change).delete(take))
}

async fn list(State(app): State<App>) -> Json<Value> {
    Json(app.manager.node_devices().await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GivenDevice {
    /// The `serial` of `GET /devices`, to know it in any port, or the `port`, to know it by where it is.
    device: String,
    /// Start the machine also when it is not there. Otherwise the start says that it is missing.
    #[serde(default)]
    optional: bool,
}

async fn give(State(app): State<App>, Path(id): Path<u32>, Json(d): Json<GivenDevice>) -> Result<Accepted> {
    app.manager.view(id)?;
    if !me().access.may(DevicesUse, What::Node) {
        return Err(Error { status: StatusCode::FORBIDDEN, message: "You may not give devices of the node to machines".into() });
    }
    let device: Id = d.device.parse().map_err(|_| Error::bad("That is not one of the devices of the list"))?;
    Ok(app.run("give a device", Some(id), move |m| async move { m.give_device(id, device, d.optional).await }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceChange {
    /// Start the machine also when it is not there.
    optional: bool,
}

async fn change(State(app): State<App>, Path((id, slot)): Path<(u32, u8)>, Json(d): Json<DeviceChange>) -> Result<StatusCode> {
    app.manager.change_device(id, slot, d.optional).await.map(|_| StatusCode::NO_CONTENT)
}

async fn take(State(app): State<App>, Path((id, slot)): Path<(u32, u8)>) -> Result<Accepted> {
    app.manager.device_of(id, slot)?;
    Ok(app.run("take a device away", Some(id), move |m| async move { m.take_device(id, slot).await }))
}

/// For what cannot be done with one.
#[cfg(test)]
pub(crate) fn with_a_device(vm: &Vm) -> Vm {
    let held = Held { slot: 2, device: "usb:0951:1666:serial:60A44C".parse().unwrap(), name: "DataTraveler".into(), what: "Drive".into(), optional: true };
    Vm { devices: vec![held], ..vm.clone() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn its_memory_is_not_kept_with_a_device() {
        let vm: Vm = serde_json::from_value(json!({ "id": 7, "settings": { "name": "a", "cores": 1, "memory_mib": 64 }, "disks": [] })).unwrap();
        vm.require_memory_without_devices().unwrap();
        // Also one that it does not need to start.
        let e = with_a_device(&vm).require_memory_without_devices().unwrap_err();
        assert_eq!((e.status.as_u16(), e.message.contains("DataTraveler (drive)")), (409, true));
    }
}
