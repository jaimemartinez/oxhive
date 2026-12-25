//! The routes about containers. `oxhive-box` decides what is valid; here only who may ask.

use crate::api::{Accepted, App};
use crate::access::{Permission::*, What};
use crate::audit::note;
use crate::error::{Error, Result};
use crate::manager::boxes::written;
use crate::users_api::me;
use axum::{Json, Router, extract::{Path, Query, State}, http::StatusCode, routing::{delete, get, post}};
use oxhive_box::proto::{Ask, BoxNetwork, Image, Piece, Settings as BoxSettings, Status, System, Volume, is_box};
use serde::Deserialize;
use serde_json::{Value, json};

pub fn router() -> Router<App> {
    Router::new()
        .route("/containers", get(list).post(create))
        .route("/containers/status", get(status))
        .route("/containers/images", get(images).post(pull))
        .route("/containers/images/cancel", post(cancel_pull))
        .route("/containers/images/{image}", delete(delete_image))
        .route("/containers/systems", get(systems))
        .route("/containers/volumes", get(volumes).post(create_volume))
        .route("/containers/volumes/{name}", delete(delete_volume))
        .route("/containers/{id}", get(look).put(update).delete(remove))
        .route("/containers/{id}/power/{action}", post(power))
        .route("/containers/{id}/logs", get(logs))
        .route("/containers/{id}/metrics", get(usage))
        .route("/containers/{id}/terminal", post(open_terminal))
        .route("/containers/{id}/terminal/{term}", get(read_terminal).post(write_terminal).put(size_terminal).delete(close_terminal))
        .route("/containers/{id}/snapshots", post(snapshot))
        .route("/containers/{id}/snapshots/{name}", delete(delete_snapshot))
        .route("/containers/{id}/snapshots/{name}/rollback", post(rollback))
        .route("/containers/{id}/copy", post(copy))
        .route("/containers/{id}/backups", post(back_up))
        .route("/containers/{id}/backups/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_backup(id).map(|_| StatusCode::NO_CONTENT)))
}

/// A machine is not looked for among the containers, so neither is it said that it exists.
fn known(id: u32) -> Result<u32> {
    if is_box(id) { Ok(id) } else { Err(Error::not_found(format!("Container {id} does not exist"))) }
}

async fn list(State(app): State<App>) -> Json<Value> {
    let access = &me().access;
    Json(app.manager.boxes_view(|id| access.sees(id)))
}

async fn status(State(app): State<App>) -> Result<Json<Status>> {
    app.manager.ask_box(Ask::Status {}, 60).await.map(Json)
}

async fn look(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    app.manager.box_view(known(id)?).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewContainer {
    settings: BoxSettings,
    /// Name or checksum of an image that is already on the node.
    image: String,
}

async fn create(State(app): State<App>, Json(n): Json<NewContainer>) -> Result<Accepted> {
    check_reach(None, &n.settings)?;
    app.manager.check_addresses(None, &[], &written(&n.settings))?;
    Ok(app.run(&format!("create container {}", n.settings.name), None, |m| async move { m.new_box(Ask::Create { settings: n.settings, image: n.image }, 1800).await.map(|id| note("new", id)) }))
}

/// Addresses and volumes are of the whole node: whoever may not change every container keeps what
/// there was. New cards only go to the networks that whoever asks may use.
pub(crate) fn check_reach(before: Option<&BoxSettings>, after: &BoxSettings) -> Result<()> {
    let refuse = |message: String| Err(Error { status: StatusCode::FORBIDDEN, message });
    let had = before.map_or(&[][..], |b| b.networks.as_slice());
    for n in after.networks.iter().filter(|n| !had.contains(n)) {
        let (what, kept, name) = match n {
            // Its ports are of the node.
            BoxNetwork::Nat { .. } => (What::Node, false, "NAT".into()),
            BoxNetwork::Named { network, .. } => (What::Network(network), had.iter().any(|h| matches!(h, BoxNetwork::Named { network: w, .. } if w == network)), format!("the network {network}")),
        };
        if !kept && !me().access.may(NetworkUse, what) {
            return refuse(format!("You may not use {name}"));
        }
    }
    let was = before.map(written).unwrap_or_default();
    let mounted = |v: &str| before.is_some_and(|b| b.mounts.iter().any(|m| m.volume == v));
    if me().access.may(VmConfigure, What::Node) || written(after).iter().all(|f| was.contains(f)) && after.mounts.iter().all(|m| mounted(&m.volume)) {
        return Ok(());
    }
    refuse("Only an administrator of the whole node can fix addresses or give another volume to a container".into())
}

async fn update(State(app): State<App>, Path(id): Path<u32>, Json(settings): Json<BoxSettings>) -> Result<Accepted> {
    let now = app.manager.box_view(known(id)?).await?;
    let now: BoxSettings = serde_json::from_value(now["settings"].clone())?;
    check_reach(Some(&now), &settings)?;
    app.manager.check_addresses(Some(id), &written(&now), &written(&settings))?;
    Ok(app.run("configure", Some(id), |m| async move { m.change_box::<()>(Ask::Update { id, settings }, 60).await }))
}

async fn remove(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run("delete", Some(id), |m| async move { m.delete_box(id).await }))
}

async fn power(State(app): State<App>, Path((id, action)): Path<(u32, String)>) -> Result<Accepted> {
    known(id)?;
    Ok(match action.as_str() {
        "start" => app.run("start", Some(id), |m| async move { m.start_box(id).await }),
        "shutdown" => app.run("shut down", Some(id), |m| async move { m.stop_box(id, 30).await }),
        "stop" => app.run("force stop", Some(id), |m| async move { m.stop_box(id, 0).await }),
        "restart" => app.run("restart", Some(id), |m| async move { m.restart_box(id, 30).await }),
        _ => return Err(Error::bad("The action must be start, shutdown, stop or restart")),
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LogFrom {
    /// The `next` of the last answer; without it, the last part.
    after: Option<u64>,
}

async fn logs(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<LogFrom>) -> Result<Json<Piece>> {
    app.manager.ask_box(Ask::Logs { id: known(id)?, after: q.after }, 30).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct UsageRange {
    /// `hour`, `day`, `week`, `month` or `year`, up to now.
    range: String,
}

async fn usage(State(app): State<App>, Path(id): Path<u32>, Query(q): Query<UsageRange>) -> Result<Json<Value>> {
    app.manager.usage(Some(known(id)?), &q.range).await.map(Json)
}

// ---- Terminal ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermSize {
    rows: u16,
    cols: u16,
}

async fn open_terminal(State(app): State<App>, Path(id): Path<u32>, Json(s): Json<TermSize>) -> Result<Json<Value>> {
    let term: String = app.manager.ask_box(Ask::TermOpen { id: known(id)?, rows: s.rows, cols: s.cols }, 45).await?;
    Ok(Json(json!({ "term": term })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermFrom {
    /// The `next` of the last answer.
    #[serde(default)]
    at: u64,
}

/// Waits up to 20 seconds for something to say.
async fn read_terminal(State(app): State<App>, Path((id, term)): Path<(u32, String)>, Query(q): Query<TermFrom>) -> Result<Json<Piece>> {
    app.manager.ask_box(Ask::TermRead { id: known(id)?, term, at: q.at }, 40).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TermInput {
    /// What was typed, in base64.
    data: String,
}

async fn write_terminal(State(app): State<App>, Path((id, term)): Path<(u32, String)>, Json(i): Json<TermInput>) -> Result<StatusCode> {
    app.manager.ask_box::<()>(Ask::TermWrite { id: known(id)?, term, data: i.data }, 20).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn size_terminal(State(app): State<App>, Path((id, term)): Path<(u32, String)>, Json(s): Json<TermSize>) -> Result<StatusCode> {
    app.manager.ask_box::<()>(Ask::TermSize { id: known(id)?, term, rows: s.rows, cols: s.cols }, 20).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn close_terminal(State(app): State<App>, Path((id, term)): Path<(u32, String)>) -> Result<StatusCode> {
    app.manager.ask_box::<()>(Ask::TermClose { id: known(id)?, term }, 20).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---- Snapshots, copies and backups ----

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BoxName {
    name: String,
}

async fn snapshot(State(app): State<App>, Path(id): Path<u32>, Json(n): Json<BoxName>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run(&format!("create snapshot {}", n.name), Some(id), |m| async move { m.change_box::<()>(Ask::Snapshot { id, name: n.name }, 3600).await }))
}

async fn delete_snapshot(State(app): State<App>, Path((id, name)): Path<(u32, String)>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run(&format!("delete snapshot {name}"), Some(id), |m| async move { m.change_box::<()>(Ask::SnapshotDelete { id, name }, 120).await }))
}

async fn rollback(State(app): State<App>, Path((id, name)): Path<(u32, String)>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run(&format!("return to snapshot {name}"), Some(id), |m| async move { m.change_box::<()>(Ask::Rollback { id, name }, 3600).await }))
}

async fn copy(State(app): State<App>, Path(id): Path<u32>, Json(n): Json<BoxName>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run(&format!("copy to {}", n.name), Some(id), |m| async move { m.new_box(Ask::Copy { id, name: n.name }, 3600).await.map(|id| note("new", id)) }))
}

async fn back_up(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run("back up", Some(id), |m| async move { m.backup(id, false).await }))
}

// ---- Images and volumes ----

async fn images(State(app): State<App>) -> Result<Json<Vec<Image>>> {
    app.manager.ask_box(Ask::Images {}, 30).await.map(Json)
}

async fn systems(State(app): State<App>) -> Result<Json<Vec<System>>> {
    app.manager.ask_box(Ask::Systems {}, 60).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewImage {
    /// Like `docker.io/library/nginx:latest` or `system:debian/trixie`.
    reference: String,
    /// Only for this download: they are not kept.
    #[serde(default)]
    user: String,
    #[serde(default)]
    password: String,
}

async fn pull(State(app): State<App>, Json(n): Json<NewImage>) -> Accepted {
    // As it was understood, so that nothing else ends in the list of tasks.
    let name = oxhive_box::reference::parse(&n.reference).map_or_else(|_| "an image".into(), |r| r.to_string());
    app.run(&format!("download {name}"), None, |m| async move { m.ask_box::<Image>(Ask::Pull { reference: n.reference, user: n.user, password: n.password }, 7200).await.map(drop) })
}

async fn cancel_pull(State(app): State<App>) -> Result<StatusCode> {
    app.manager.ask_box::<()>(Ask::PullCancel {}, 20).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_image(State(app): State<App>, Path(image): Path<String>) -> Accepted {
    app.run("delete a container image", None, |m| async move { m.ask_box::<()>(Ask::ImageDelete { image }, 60).await })
}

async fn volumes(State(app): State<App>) -> Result<Json<Vec<Volume>>> {
    app.manager.ask_box(Ask::Volumes {}, 30).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewVolume {
    name: String,
    size_gib: u64,
}

async fn create_volume(State(app): State<App>, Json(n): Json<NewVolume>) -> Accepted {
    app.run(&format!("create volume {}", n.name), None, |m| async move { m.ask_box::<()>(Ask::VolumeCreate { name: n.name, size_gib: n.size_gib }, 300).await })
}

async fn delete_volume(State(app): State<App>, Path(name): Path<String>) -> Accepted {
    app.run(&format!("delete volume {name}"), None, |m| async move { m.ask_box::<()>(Ask::VolumeDelete { name }, 120).await })
}
