//! The routes of the rules of the snapshots and of the memory of suspended machines. The snapshots
//! themselves are in `api.rs`.

use crate::api::{Accepted, App};
use crate::error::Result;
use crate::manager::SnapshotRule;
use crate::users_api::me;
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::{get, post},
};
use serde::Deserialize;
use serde_json::Value;

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/snapshot-rule", get(rules).put(set_rule))
        .route("/snapshot-rule/preview", post(preview))
        .route("/vms/{id}/snapshot-rule", get(rule_of).put(set_rule_of))
        .route("/vms/{id}/snapshot-rule/preview", post(preview_of))
        .route("/vms/{id}/memory", get(memory).delete(forget_memory))
}

/// Of the machines, only those that whoever asks can see.
async fn rules(State(app): State<App>) -> Result<Json<Value>> {
    let (mut v, access) = (app.manager.snapshot_rules_view()?, &me().access);
    for of in ["own", "waiting", "kept"] {
        if let Some(all) = v[of].as_object_mut() {
            all.retain(|id, _| id.parse().is_ok_and(|id| access.sees(id)));
        }
    }
    Ok(Json(v))
}

async fn set_rule(State(app): State<App>, Json(r): Json<SnapshotRule>) -> Accepted {
    app.run("change automatic snapshots", None, |m| async move { m.set_snapshot_rule(r) })
}

async fn preview(State(app): State<App>, Json(r): Json<SnapshotRule>) -> Result<Json<Value>> {
    Ok(Json(app.manager.preview_snapshot_rule(None, r).await?))
}

async fn rule_of(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(app.manager.snapshot_rule_view(id).await?))
}

/// Its own rule, or null to follow the general one.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OwnSnapshotRule {
    rule: Option<SnapshotRule>,
}

async fn set_rule_of(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<OwnSnapshotRule>) -> Accepted {
    app.run("change its automatic snapshots", Some(id), move |m| async move { m.set_own_snapshot_rule(id, b.rule) })
}

async fn preview_of(State(app): State<App>, Path(id): Path<u32>, Json(r): Json<SnapshotRule>) -> Result<Json<Value>> {
    Ok(Json(app.manager.preview_snapshot_rule(Some(id), r).await?))
}

async fn memory(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(app.manager.memory_check(id).await?))
}

async fn forget_memory(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("forget its memory", Some(id), move |m| async move { m.forget_memory(id).await }))
}
