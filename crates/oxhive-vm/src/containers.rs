//! The routes about containers. `oxhive-box` decides what is valid; here only who may ask.

use crate::api::{Accepted, App, Resize};
use crate::access::{Permission::*, What};
use crate::audit::note;
use crate::audit_api::{Of, clashes, theirs};
use crate::error::{Error, Result};
use crate::join::{self, Joined};
use crate::manager::Manager;
use crate::model::check_tags;
use crate::projects::{Bound, Size, Step};
use crate::tasks;
use crate::manager::boxes::written;
use crate::users_api::{gives_access, me};
use axum::{Json, Router, extract::{Path, Query, State}, http::StatusCode, routing::{delete, get, post, put}};
use oxhive_box::proto::{Ask, BoxNetwork, Image, Piece, Protocols, Settings as BoxSettings, Status, System, is_box};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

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
        .route("/containers/volumes/{name}/resize", post(grow_volume))
        .route("/containers/volumes/{name}/tags", put(tag_volume))
        .route("/containers/{id}", get(look).put(update).delete(remove))
        .route("/containers/{id}/tags", put(tag_container))
        .route("/containers/{id}/power/{action}", post(power))
        .route("/containers/{id}/logs", get(logs))
        .route("/containers/{id}/metrics", get(usage))
        .route("/containers/{id}/terminal", post(open_terminal))
        .route("/containers/{id}/terminal/{term}", get(read_terminal).post(write_terminal).put(size_terminal).delete(close_terminal))
        .route("/containers/{id}/snapshots", post(snapshot))
        .route("/containers/{id}/snapshots/{name}", delete(delete_snapshot))
        .route("/containers/{id}/snapshots/{name}/rollback", post(rollback))
        .route("/containers/{id}/copy", post(copy))
        .route("/containers/{id}/connect", post(connect))
        .route("/containers/{id}/backups", post(back_up))
        .route("/containers/{id}/backups/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_backup(id).map(|_| StatusCode::NO_CONTENT)))
}

/// A machine is not looked for among the containers, so neither is it said that it exists.
fn known(id: u32) -> Result<u32> {
    if is_box(id) { Ok(id) } else { Err(Error::not_found(format!("Container {id} does not exist"))) }
}

/// Whether whoever asks may change the firewall.
fn rules() -> bool {
    me().access.may(NetworksManage, What::Node)
}

async fn list(State(app): State<App>) -> Json<Value> {
    let access = &me().access;
    Json(app.manager.boxes_view(|id| access.sees(id), rules()))
}

async fn status(State(app): State<App>) -> Result<Json<Status>> {
    app.manager.ask_box(Ask::Status {}, 60).await.map(Json)
}

async fn look(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    app.manager.box_view(known(id)?, rules()).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewContainer {
    settings: BoxSettings,
    /// Name or checksum of an image that is already on the node.
    image: String,
    /// Like those of a machine. The module does not know them.
    #[serde(default)]
    tags: Vec<String>,
}

async fn create(State(app): State<App>, Json(n): Json<NewContainer>) -> Result<Accepted> {
    check_reach(None, &n.settings)?;
    app.manager.check_addresses(None, &[], &written(&n.settings))?;
    check_tags(&n.tags)?;
    let (auth, accept) = (app.auth.clone(), gives_access());
    Ok(app.run(&format!("create container {}", n.settings.name), None, move |m| async move {
        let id = m.new_box(Ask::Create { settings: n.settings, image: n.image }, 1800).await?;
        if !n.tags.is_empty() {
            let done = tokio::task::spawn_blocking(move || {
                m.set_box_tags(id, n.tags.clone())?;
                if accept { auth.accept(id, &n.tags) } else { Ok(()) }
            }).await?;
            done.map_err(|e| Error { message: format!("Container {id} was created, but not all of its tags could be put: {}", e.message), ..e })?;
        }
        note("new", id);
        Ok(())
    }))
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
    // The kernel and the room of the node, which are of everybody on it.
    let opens = after.protocols == Some(Protocols::Any) && before.is_none_or(|b| b.protocols == Some(Protocols::Usual));
    let more = after.connection_limit.is_some_and(|l| before.and_then(|b| b.connection_limit) != Some(l));
    if (opens || more) && !me().access.may(VmConfigure, What::Node) {
        return refuse("Only an administrator of the whole node can choose the limit of open connections of a container, or let it use any protocol".into());
    }
    let was = before.map(written).unwrap_or_default();
    let mounted = |v: &str| before.is_some_and(|b| b.mounts.iter().any(|m| m.volume == v));
    if me().access.may(VmConfigure, What::Node) || written(after).iter().all(|f| was.contains(f)) && after.mounts.iter().all(|m| mounted(&m.volume)) {
        return Ok(());
    }
    refuse("Only an administrator of the whole node can fix addresses or give another volume to a container".into())
}

/// The next tags of a container or a volume.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TagsOfBox {
    tags: Vec<String>,
    /// Those that you were shown. With them only what you put or took away changes, and the others stay as they are now.
    #[serde(default)]
    seen: Option<Vec<String>>,
}

impl TagsOfBox {
    fn over(&self, now: &[String]) -> Vec<String> {
        self.seen.as_ref().map_or_else(|| self.tags.clone(), |seen| join::tags(seen, now, &self.tags).0)
    }
}

async fn tag_container(State(app): State<App>, Path(id): Path<u32>, Json(t): Json<TagsOfBox>) -> Result<StatusCode> {
    let _one = app.manager.changing_box().await;
    app.manager.box_view(known(id)?, false).await?;
    let had = app.manager.box_tags(id).unwrap_or_default();
    let tags = t.over(&had);
    check_tags(&tags)?;
    let bound = Bound::on(&app, id);
    bound.check_tags(&tags)?;
    // Only those that whoever asks has just put: the others may be there without anybody accepting them.
    let new: Vec<_> = tags.iter().filter(|x| gives_access() && !had.contains(x)).cloned().collect();
    let changed = join::changed_tags(&had, &tags);
    let (m, auth) = (app.manager.clone(), app.auth.clone());
    tokio::task::spawn_blocking(move || {
        // It may have entered a project since.
        bound.check_tags(&tags)?;
        auth.untag(id, &tags)?;
        m.set_box_tags(id, tags)?;
        auth.accept(id, &new)?;
        // The tags it has now decide, whoever else was changing them.
        match m.box_tags(id) {
            Some(now) => auth.untag(id, &now),
            None => Ok(()),
        }
    }).await??;
    note("changed", changed);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangedContainer {
    /// The settings that you were shown before changing them. It is the same as with those of a machine: what others changed
    /// since is kept, and what both changed answers 409. That somebody changed the value of a secret is not seen.
    #[serde(default)]
    seen: Option<BoxSettings>,
    #[serde(flatten)]
    settings: BoxSettings,
}

impl ChangedContainer {
    fn over(&self, now: &BoxSettings) -> (BoxSettings, Joined) {
        self.seen.as_ref().map_or_else(|| (self.settings.clone(), Joined::default()), |seen| join::container(seen, now, &self.settings))
    }
}

pub(crate) async fn settings_of(m: &Manager, id: u32) -> Result<BoxSettings> {
    Ok(serde_json::from_value(m.box_view(id, false).await?["settings"].clone())?)
}

async fn update(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<ChangedContainer>) -> Result<Accepted> {
    let now = settings_of(&app.manager, known(id)?).await?;
    let (settings, joined) = b.over(&now);
    if let Some(no) = clashes(&app, Of::Container(id), &joined, &now, &settings).await {
        return Ok(no);
    }
    check_reach(Some(&now), &settings)?;
    app.manager.check_addresses(Some(id), &written(&now), &written(&settings))?;
    let becomes = |s: &BoxSettings| Step::Becomes(Size::of_box(s.cpu.into(), s.memory_mib, s.disk_gib));
    let bound = Bound::on(&app, id);
    bound.check(becomes(&settings))?;
    let others = theirs(&app, Of::Container(id), &joined).await;
    let (status, mut answer) = app.run("configure", Some(id), move |m| async move {
        let _one = m.changing_box().await;
        let now = settings_of(&m, id).await?;
        let (settings, joined) = b.over(&now);
        if let Some(why) = joined.why_not() {
            return Err(Error::conflict(why));
        }
        m.check_addresses(Some(id), &written(&now), &written(&settings))?;
        let _turn = bound.turn(becomes(&settings)).await?;
        let changed = join::changed_container(&now, &settings);
        // Who may give it what is new is asked again there, with what it has then.
        m.change_box::<()>(Ask::Update { id, settings }, 60).await?;
        note("changed", changed);
        Ok(())
    });
    if !others.is_empty() {
        answer["theirs"] = others.into();
    }
    Ok((status, answer))
}

async fn remove(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run("delete", Some(id), |m| async move {
        let on = m.is_on_networks(id);
        m.delete_box(id).await?;
        Ok(if on { m.tell_gone().await } else { None })
    }))
}

/// It was restored while its original may still be on another node.
async fn connect(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    known(id)?;
    Ok(app.run("connect to its networks", Some(id), |m| async move { m.connect_box(id).await }))
}

async fn power(State(app): State<App>, Path((id, action)): Path<(u32, String)>) -> Result<Accepted> {
    known(id)?;
    Ok(match action.as_str() {
        "start" => app.run("start", Some(id), |m| async move { m.start_box_asked(id).await }),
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
    let bound = Bound::on(&app, id);
    app.manager.check_snapshots(id, bound.snapshots())?;
    Ok(app.run(&format!("create snapshot {}", n.name), Some(id), move |m| async move { m.snapshot_box(id, n.name, || bound.snapshots()).await }))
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
    Ok(app.run(&format!("copy to {}", n.name), Some(id), |m| async move {
        let new = m.new_box(Ask::Copy { id, name: n.name }, 3600).await?;
        m.copy_tags(id, new).await;
        note("new", new);
        Ok(())
    }))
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
    /// Like `linux/386`, of those that `GET /containers/status` says. Without it, that of the node.
    platform: Option<String>,
}

async fn pull(State(app): State<App>, Json(n): Json<NewImage>) -> Result<Accepted> {
    n.platform.as_deref().map(oxhive_box::platform::parse).transpose().map_err(|e| Error::bad(e.message))?;
    // As it was understood, so that nothing else ends in the list of tasks.
    let name = oxhive_box::reference::parse(&n.reference).map_or_else(|_| "an image".into(), |r| r.to_string());
    Ok(app.run(&format!("download {name}"), None, |m| async move {
        let at = Arc::new(Pull::default());
        tasks::follow(&at, Some("POST /containers/images/cancel".into()));
        let mut work = std::pin::pin!(m.ask_box::<Image>(Ask::Pull { reference: n.reference, user: n.user, password: n.password, platform: n.platform }, 7200));
        // The module only says how far it is to who asks.
        loop {
            tokio::select! {
                done = &mut work => return done.map(drop),
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            if let Ok(Status { pulling: Some(p), .. }) = m.ask_box::<Status>(Ask::Status {}, 10).await {
                at.done.store(p.done, Ordering::Relaxed);
                at.total.store(p.total, Ordering::Relaxed);
            }
        }
    }))
}

/// How far the download of an image is.
#[derive(Default)]
struct Pull {
    done: AtomicU64,
    total: AtomicU64,
}

impl tasks::Count for Pull {
    fn told(&self) -> Option<tasks::Progress> {
        Some(tasks::Progress { done: self.done.load(Ordering::Relaxed), total: self.total.load(Ordering::Relaxed), ..Default::default() })
    }
}

async fn cancel_pull(State(app): State<App>) -> Result<StatusCode> {
    app.manager.ask_box::<()>(Ask::PullCancel {}, 20).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_image(State(app): State<App>, Path(image): Path<String>) -> Accepted {
    app.run("delete a container image", None, |m| async move { m.ask_box::<()>(Ask::ImageDelete { image }, 60).await })
}

async fn volumes(State(app): State<App>) -> Result<Json<Vec<Value>>> {
    app.manager.volumes_view().await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewVolume {
    name: String,
    size_gib: u64,
    #[serde(default)]
    tags: Vec<String>,
}

async fn create_volume(State(app): State<App>, Json(n): Json<NewVolume>) -> Result<Accepted> {
    check_tags(&n.tags)?;
    let (auth, accept) = (app.auth.clone(), gives_access());
    Ok(app.run(&format!("create volume {}", n.name), None, move |m| async move {
        m.change_volumes(Ask::VolumeCreate { name: n.name.clone(), size_gib: n.size_gib }, 300).await?;
        if n.tags.is_empty() {
            return Ok(());
        }
        let done = tokio::task::spawn_blocking(move || {
            let id = m.volume_id(&n.name).ok_or_else(|| Error::conflict("the module does not show it"))?;
            m.set_volume_tags(&id, n.tags.clone())?;
            if accept { auth.accept_volume(&id, &n.tags) } else { Ok(()) }
        }).await?;
        done.map_err(|e: Error| Error { message: format!("The volume was created, but not all of its tags could be put: {}", e.message), ..e })
    }))
}

async fn tag_volume(State(app): State<App>, Path(name): Path<String>, Json(t): Json<TagsOfBox>) -> Result<StatusCode> {
    let _one = app.manager.changing_box().await;
    app.manager.look_at_volumes().await?;
    let id = app.manager.volume_id(&name).ok_or_else(|| Error::not_found("That volume does not exist"))?;
    let had = app.manager.tags_of_volume(&id).unwrap_or_default();
    let tags = t.over(&had);
    check_tags(&tags)?;
    let new: Vec<_> = tags.iter().filter(|x| gives_access() && !had.contains(x)).cloned().collect();
    let (m, auth) = (app.manager.clone(), app.auth.clone());
    tokio::task::spawn_blocking(move || {
        auth.untag_volume(&id, &tags)?;
        m.set_volume_tags(&id, tags)?;
        auth.accept_volume(&id, &new)?;
        match m.tags_of_volume(&id) {
            Some(now) => auth.untag_volume(&id, &now),
            None => Ok(()),
        }
    }).await??;
    Ok(StatusCode::NO_CONTENT)
}

async fn grow_volume(State(app): State<App>, Path(name): Path<String>, Json(to): Json<Resize>) -> Accepted {
    // Longer than what the tool that does it may take.
    app.run(&format!("grow volume {name}"), None, |m| async move { m.change_volumes(Ask::VolumeGrow { name, size_gib: to.size_gib }, 1300).await })
}

async fn delete_volume(State(app): State<App>, Path(name): Path<String>) -> Accepted {
    let auth = app.auth.clone();
    app.run(&format!("delete volume {name}"), None, move |m| async move {
        m.look_at_volumes().await?;
        let id = m.volume_id(&name);
        m.change_volumes(Ask::VolumeDelete { name }, 120).await?;
        // Only now: until it goes, it counts.
        let Some(id) = id else { return Ok(()) };
        tokio::task::spawn_blocking(move || {
            m.forget_volume_tags(&id);
            auth.untag_volume(&id, &[])
        }).await?
    })
}
