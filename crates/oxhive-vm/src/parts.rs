//! Turning on and off what comes off: networks of one's own and containers. Another service does it, which only knows how to do these
//! two (`oxhive-keeper`): this server cannot start anything, and what a request says never becomes the name of a service.

use crate::api::App;
use crate::error::{Error, Result};
use crate::manager::Manager;
use crate::model::{Network, Vm};
use crate::passkeys::At;
use crate::setup::{proved, said};
use crate::users_api::{Proof, me};
use axum::{Json, Router, extract::State, routing::get};
use oxhive_keeper::proto::{Ask, Part, PartSeen};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const TO_LOOK: Duration = Duration::from_secs(40);
/// It starts it, waits until it answers and, if it does not, puts it back.
const TO_TURN: Duration = Duration::from_secs(110);

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/setup/parts", get(view).post(turn))
}

#[derive(Debug, Serialize)]
struct NodePart {
    /// `networks` or `containers`.
    part: String,
    /// It runs now.
    on: bool,
    /// It starts with the node.
    starts: bool,
    /// The packages of the system without which it cannot be turned on.
    missing: Vec<String>,
    /// What uses it. While there is something, it cannot be turned off.
    used: Vec<String>,
}

fn name(part: Part) -> &'static str {
    match part {
        Part::Networks => "networks",
        Part::Containers => "containers",
    }
}

/// A card on a bridge of the node is made by the same service as those of the networks.
fn needs_networks(vm: &Vm) -> bool {
    let next = vm.next.iter().flat_map(|s| &s.networks);
    vm.settings.networks.iter().chain(next).chain(vm.isolated.iter().flatten()).any(|c| matches!(c.network, Network::Named { .. } | Network::Bridge { .. }))
}

fn shown(app: &App, p: PartSeen) -> NodePart {
    let machines = if p.part == Part::Networks { app.manager.on_networks() } else { vec![] };
    NodePart { part: name(p.part).into(), on: p.active, starts: p.enabled, missing: p.missing, used: p.used.into_iter().chain(machines).collect() }
}

async fn view(State(app): State<App>) -> Result<Json<Vec<NodePart>>> {
    let seen: Vec<PartSeen> = app.manager.ask_keeper(Ask::Parts {}, TO_LOOK).await.map_err(said)?;
    Ok(Json(seen.into_iter().map(|p| shown(&app, p)).collect()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodePartChange {
    /// `networks` or `containers`.
    part: String,
    /// `on` or `off`.
    to: String,
    /// The code or the passkey of whoever has a second factor.
    #[serde(default)]
    proof: Proof,
}

async fn turn(State(app): State<App>, At(at): At, Json(b): Json<NodePartChange>) -> Result<Json<NodePart>> {
    let part = match b.part.as_str() {
        "networks" => Part::Networks,
        "containers" => Part::Containers,
        _ => return Err(Error::bad("Only the networks and the containers are turned on and off")),
    };
    let on = match b.to.as_str() {
        "on" => true,
        "off" => false,
        _ => return Err(Error::bad("It can only be turned on or off")),
    };
    // Before the second factor: a code is only good once. The networks and the containers are looked at by whoever stops it.
    let machines = app.manager.on_networks();
    if !on && part == Part::Networks && !machines.is_empty() {
        return Err(Error::conflict(format!("It is in use: {}. Change their network cards to NAT first, or delete them", machines.join(", "))));
    }
    let who = me();
    let by = who.user.clone();
    proved(&app, who, b.proof.split(at).1).await?;
    let seen = app.manager.ask_keeper::<PartSeen>(Ask::Turn { part, on, by }, TO_TURN).await.map_err(said);
    // So that the next question of the page is already answered with what there is.
    match part {
        Part::Networks => app.manager.networks_changed(),
        Part::Containers => drop(app.manager.look_at_boxes().await),
    }
    Ok(Json(shown(&app, seen?)))
}

impl Manager {
    fn on_networks(&self) -> Vec<String> {
        self.entries().iter().map(|e| e.vm()).filter(needs_networks).map(|vm| format!("machine {}", vm.settings.name)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn a_machine_uses_the_networks_by_any_of_its_cards() {
        let card = |network: Value| json!({ "model": "virtio", "network": network });
        let (nat, office, bridge) = (card(json!({ "mode": "user" })), card(json!({ "mode": "named", "network": "office" })), card(json!({ "mode": "bridge", "bridge": "br0" })));
        let vm = |now: Vec<&Value>, next: Option<Vec<&Value>>, taken: Option<Vec<&Value>>| {
            let settings = |cards: &[&Value]| json!({ "name": "web", "cores": 1, "memory_mib": 512, "networks": cards });
            let v = json!({ "id": 100, "settings": settings(&now), "next": next.map(|n| settings(&n)), "disks": [], "isolated": taken });
            needs_networks(&serde_json::from_value(v).unwrap())
        };
        assert!(!vm(vec![&nat], None, None) && !vm(vec![], None, None));
        assert!(vm(vec![&nat, &office], None, None) && vm(vec![&bridge], None, None));
        assert!(vm(vec![&nat], Some(vec![&office]), None), "it is what it will have from its next start");
        assert!(vm(vec![], None, Some(vec![&bridge])), "somebody may give it its cards back");
    }
}
