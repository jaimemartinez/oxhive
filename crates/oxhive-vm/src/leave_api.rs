//! Taking a node out of the cluster for ever: what it would do, and the order, for which whoever gives
//! it proves again who they are. One that answers is emptied first by `oxhive-ha` and then leaves by itself.

use crate::api::App;
use crate::audit::note;
use crate::error::{Error, Result};
use crate::ha_api;
use crate::passkeys::At;
use crate::users_api::{Address, Proof, me};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{delete, get, post},
};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/cluster/nodes/{id}/removal", get(look))
        .route("/cluster/nodes/{id}", delete(remove))
        .route("/cluster/leave/plan", post(plan))
        .route("/cluster/leave", post(leave))
}

async fn look(State(app): State<App>, Path(id): Path<u64>) -> Result<Json<Value>> {
    seen(&app, id).await.map(Json)
}

/// What removing it would do, by what the cluster and this node know.
async fn seen(app: &App, id: u64) -> Result<Value> {
    let (cluster, ha) = tokio::join!(app.modules.cluster(), ha_api::state(app));
    let name = name_of(&cluster, id)?;
    let mut v = app.modules.ask_cluster("GET", &format!("/v1/nodes/{id}/removal"), None).await?;
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let ha = &ha["data"];
    // Of the ones that high availability protects: this node does not know of the others.
    let (mut there, mut only, mut waiting) = (vec![], vec![], vec![]);
    for m in list(&ha["machines"]) {
        let elsewhere = list(&m["could_start_on"]).iter().any(|n| *n != name.as_str());
        let told = json!({ "id": m["id"], "name": m["name"], "elsewhere": elsewhere });
        if m["target"] == id && m["armed"] == false && m["wanted"] == "running" && m["gave_up"] != true && m["leaving"] != true {
            // Nobody starts it elsewhere without a person.
            waiting.push(told);
        } else if m["target"] == id {
            there.push(told);
        } else if !elsewhere && list(&m["could_start_on"]).iter().any(|n| *n == name.as_str()) {
            only.push(told);
        }
    }
    v["name"] = json!(name);
    v["here"] = json!(cluster["data"]["id"] == id);
    v["seen"] = list(&ha["nodes"]).iter().find(|n| n["id"] == id).map_or(Value::Null, |n| n["text"].clone());
    v["machines"] = json!(there);
    v["waiting"] = json!(waiting);
    v["only_there"] = json!(only);
    v["networks"] = json!(app.manager.shared_with(&name));
    Ok(v)
}

fn name_of(cluster: &Value, id: u64) -> Result<String> {
    if cluster["state"] != "ok" {
        return Err(Error::conflict(cluster["message"].as_str().unwrap_or("This node is not in a cluster")));
    }
    let node = cluster["data"]["nodes"].as_array().into_iter().flatten().find(|n| n["id"] == id);
    let name = node.and_then(|n| n["name"].as_str()).ok_or_else(|| Error::not_found("There is no such node in the cluster"))?;
    Ok(name.into())
}

async fn prove(app: &App, addr: Address, at: At, proof: Proof) -> Result<()> {
    let (auth, me, (password, second)) = (app.auth.clone(), me(), proof.split(at.0));
    tokio::task::spawn_blocking(move || auth.prove_again(addr.0.ip(), &me, &password, &second)).await?
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RemoveNode {
    /// Its name, written by whoever removes it.
    name: String,
    /// Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes.
    #[serde(default)]
    proof: Proof,
}

/// The leader refuses it if too few would be left, or if it still has protected machines and answers.
async fn remove(State(app): State<App>, addr: Address, at: At, Path(id): Path<u64>, Json(r): Json<RemoveNode>) -> Result<StatusCode> {
    let name = name_of(&app.modules.cluster().await, id)?;
    if r.name.trim() != name {
        return Err(Error::bad(format!("Write the name of the node, {name}, to confirm it")));
    }
    note("name", name);
    prove(&app, addr, at, r.proof).await?;
    app.modules.ask_cluster("DELETE", &format!("/v1/nodes/{id}"), Some(json!({ "by": me().user }))).await.map(|_| StatusCode::NO_CONTENT)
}

/// What emptying this node to leave would do, and what its removal would after that.
async fn plan(State(app): State<App>) -> Result<Json<Value>> {
    let id = own(&app).await?;
    let mut v = seen(&app, id).await?;
    let mut plan = ha_api::ask(&app, "POST", "/v1/maintenance/plan?leave=true", None).await?;
    let _ = app.manager.look_at_boxes().await;
    let stay: Vec<_> = app.manager.running_boxes().into_iter().map(|(_, n)| n).collect();
    if let (false, Some(l)) = (stay.is_empty(), plan["warnings"].as_array_mut()) {
        l.push(json!(format!("These containers stay on this node and go on running: {}", stay.join(", "))));
    }
    let (less, left) = ha_api::what_is_lost(&app, &plan).await;
    if let Some(l) = plan["warnings"].as_array_mut() {
        l.extend(left.into_iter().chain(less).map(Value::from));
    }
    v["plan"] = plan;
    Ok(Json(v))
}

async fn own(app: &App) -> Result<u64> {
    let v = app.modules.cluster().await;
    v["data"]["id"].as_u64().ok_or_else(|| Error::conflict(v["message"].as_str().unwrap_or("This node is not in a cluster")))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LeaveCluster {
    /// The `id` of the plan that was shown.
    plan: String,
    /// Needed if the plan has risks.
    #[serde(default)]
    accept_risk: bool,
    /// Needed if the plan shuts machines down, which are those in its `stops`.
    #[serde(default)]
    accept_stops: bool,
    /// The numbers of those whose power is cut if they have not shut down after 90 s. The others go on running then, and the node does not leave.
    #[serde(default)]
    accept_power_cut: Vec<u32>,
    /// The numbers of those in `undecided` that are shut down and started on another node, although it is not known whether they could be moved running.
    #[serde(default)]
    stop: Vec<u32>,
    /// Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes.
    #[serde(default)]
    proof: Proof,
}

async fn leave(State(app): State<App>, addr: Address, at: At, Json(l): Json<LeaveCluster>) -> Result<StatusCode> {
    // Before it is emptied for nothing.
    let after = app.modules.ask_cluster("GET", &format!("/v1/nodes/{}/removal", own(&app).await?), None).await?;
    if let (Some(e), false) = (after["refused"].as_str(), after["busy"] == true) {
        return Err(Error::conflict(e));
    }
    prove(&app, addr, at, l.proof).await?;
    let body = json!({ "plan": l.plan, "accept_risk": l.accept_risk, "accept_stops": l.accept_stops, "accept_power_cut": l.accept_power_cut, "stop": l.stop, "leaves_for": me().user });
    ha_api::ask(&app, "POST", "/v1/maintenance", Some(body)).await.map(|_| StatusCode::NO_CONTENT)
}
