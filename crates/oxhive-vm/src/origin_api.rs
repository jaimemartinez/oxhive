//! Machines that are in Proxmox VE, ESXi or vCenter. See `manager/origin.rs`. Only for administrators of
//! everything: whoever writes an address here makes this node connect to it.

use crate::api::{Accepted, App};
use crate::audit::note;
use crate::error::Result;
use crate::manager::{Asked, NewBring, NewOrigin, NewSession};
use crate::users_api::me;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    routing::{get, post},
};
use serde_json::Value;

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/origins", post(open))
        .route("/origins/{origin}", get(look).delete(close))
        .route("/origins/{origin}/room", post(room))
        .route("/vms/{id}/arriving/session", post(session))
        .route("/origins/{origin}/machines/{machine}", get(machine).post(bring))
        .route("/origins/{origin}/machines/{machine}/cancel", post(cancel))
}

async fn open(State(app): State<App>, Json(new): Json<NewOrigin>) -> Result<Json<Value>> {
    Ok(Json(app.manager.open_origin(new, &me().user, false).await?))
}

async fn look(State(app): State<App>, Path(origin): Path<String>) -> Result<Json<Value>> {
    Ok(Json(app.manager.origin_view(&origin, &me().user).await?))
}

async fn close(State(app): State<App>, Path(origin): Path<String>) -> Result<StatusCode> {
    app.manager.close_origin(&origin, &me().user).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn machine(State(app): State<App>, Path((origin, machine)): Path<(String, String)>) -> Result<Json<Value>> {
    Ok(Json(app.manager.origin_machine(&origin, &machine, &me().user).await?))
}

async fn bring(State(app): State<App>, Path((origin, machine)): Path<(String, String)>, Json(new): Json<NewBring>) -> Result<Accepted> {
    let user = me().user.clone();
    Ok(app.run("bring a machine", None, move |m| async move { m.bring(&origin, &machine, &user, new).await.map(|id| note("new", id)) }))
}

async fn cancel(State(app): State<App>, Path((origin, machine)): Path<(String, String)>) -> Result<StatusCode> {
    app.manager.cancel_bring(&origin, &machine, &me().user)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn room(State(app): State<App>, Path(origin): Path<String>, Json(asked): Json<Asked>) -> Result<Json<Value>> {
    Ok(Json(app.manager.origin_room(&origin, &me().user, asked).await?))
}

async fn session(State(app): State<App>, Path(id): Path<u32>, Json(new): Json<NewSession>) -> Result<Json<Value>> {
    Ok(Json(app.manager.reopen_arrival(id, new).await?))
}
