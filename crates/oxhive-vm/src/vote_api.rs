//! The third vote of a cluster of two nodes: where it could be, choosing it and taking it away. `oxhive-cluster` does it; from here it is told
//! which locations there are.

use crate::api::App;
use crate::audit::note;
use crate::error::Result;
use crate::manager::Manager;
use crate::modules::Modules;
use crate::users_api::me;
use axum::{Json, Router, extract::State, http::StatusCode, routing::get};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

/// Both nodes begin a process, write in the drive and look at it.
const LIMIT: Duration = Duration::from_secs(75);

pub fn bridge() -> Router<App> {
    Router::new().route("/cluster/vote", get(look).put(choose).delete(take_away))
}

async fn look(State(app): State<App>) -> Result<Json<Value>> {
    tell(&app.manager, &app.modules).await?;
    app.modules.ask_cluster("GET", "/v1/third", None).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "lowercase")]
enum Vote {
    /// The `mark` of a location that both nodes have.
    Drive(String),
    Witness(Witness),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Witness {
    /// The one that the witness gave. It is used once.
    code: String,
    /// How it is called in the pages.
    name: String,
}

async fn choose(State(app): State<App>, Json(v): Json<Vote>) -> Result<StatusCode> {
    tell(&app.manager, &app.modules).await?;
    let (kind, wanted) = match v {
        Vote::Drive(mark) => ("drive", json!({ "drive": mark })),
        Vote::Witness(w) => ("witness", json!({ "witness": { "code": w.code.trim(), "name": w.name.trim() } })),
    };
    note("kind", kind);
    app.modules.ask_cluster_for("PUT", "/v1/third", Some(json!({ "wanted": wanted, "by": me().user })), LIMIT).await.map(|_| StatusCode::NO_CONTENT)
}

async fn take_away(State(app): State<App>) -> Result<StatusCode> {
    app.modules.ask_cluster_for("DELETE", "/v1/third", None, LIMIT).await.map(|_| StatusCode::NO_CONTENT)
}

async fn tell(manager: &Manager, modules: &Modules) -> Result<()> {
    let all = serde_json::to_value(manager.vote_places().await)?;
    modules.ask_cluster("PUT", "/v1/places", Some(all)).await.map(|_| ())
}

/// The cluster module writes it down, so it also knows it when it starts before this one.
pub async fn keep_telling(manager: Arc<Manager>, modules: Arc<Modules>) {
    loop {
        if modules.in_cluster() {
            // One of an earlier version does not know what this is, and one that is stopped is told later.
            let _ = tell(&manager, &modules).await;
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}
