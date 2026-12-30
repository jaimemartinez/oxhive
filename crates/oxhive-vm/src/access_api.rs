//! Routes about who may do what: roles, groups, what is given to each one, and why.

use crate::access::{Given, GroupOfPeople, Permission, Tagged, What};
use crate::api::App;
use crate::auth::{Change, GroupChange, Lost, PersonChange, RoleChange};
use crate::error::{Error, Result};
use crate::users_api::{change, me};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn tagged(app: &App) -> Tagged {
    let mut out = Tagged::default();
    let machines = app.manager.list().into_iter().map(|v| (v.id(), v.settings().tags.clone()));
    for (id, tags) in machines.chain(app.manager.tagged_boxes()) {
        for t in tags {
            out.vms.entry(t).or_default().insert(id);
        }
    }
    for (id, tags) in app.manager.tagged_volumes() {
        for t in tags {
            out.volumes.entry(t).or_default().insert(id.clone());
        }
    }
    out
}

/// What was accepted for some tag and the module no longer has.
fn lost(app: &App) -> Lost {
    let (mut boxes, mut volumes) = app.auth.accepted();
    boxes.retain(|id| app.manager.is_lost_box(*id));
    volumes.retain(|id| app.manager.is_lost_volume(id));
    Lost { boxes, volumes }
}

fn exists(app: &App, vm: u32) -> Result<()> {
    if app.manager.has_box(vm) {
        return Ok(());
    }
    app.manager.view(vm).map(drop).map_err(|_| Error::bad(format!("Machine {vm} does not exist")))
}

/// A number that is free today would give access to whatever machine takes it later.
fn check_grants(app: &App, grants: &[Given]) -> Result<()> {
    let named = grants.iter().filter_map(|g| if let crate::access::Over::Machines { machines } = &g.on { Some(machines) } else { None });
    named.flatten().try_for_each(|id| exists(app, *id))
}

fn check_change(app: &App, c: &Change) -> Result<()> {
    if let Some(g) = c.group.as_ref().and_then(|g| g.to.as_ref()) {
        check_grants(app, &g.grants)?;
    }
    if let Some(p) = &c.person {
        check_grants(app, p.grants.as_deref().unwrap_or_default())?;
        p.access.iter().try_for_each(|a| crate::users_api::check_vms(app, &me().access, a))?;
    }
    Ok(())
}

pub async fn view(State(app): State<App>) -> Result<Json<Value>> {
    let mut v = app.auth.grants(&tagged(&app), &lost(&app))?;
    let mut whose = app.manager.accepted_tags();
    for t in v["tags"].as_array_mut().into_iter().flatten() {
        t["accepted"] = json!(t["tag"].as_str().and_then(|n| whose.remove(n)).unwrap_or_default());
    }
    v["untold"] = json!(app.manager.access_untold());
    Ok(Json(v))
}

pub async fn preview(State(app): State<App>, Json(c): Json<Change>) -> Result<Json<Value>> {
    check_change(&app, &c)?;
    let (tagged, machines): (_, Vec<u32>) = (tagged(&app), app.manager.list().iter().map(|v| v.id()).chain(app.manager.box_ids()).collect());
    let auth = app.auth.clone();
    let mut v = tokio::task::spawn_blocking(move || auth.preview(c, &tagged, &machines)).await??;
    v["cut_off"] = json!(app.manager.cut_off().await);
    Ok(Json(v))
}

pub(crate) async fn save(app: &App, what: String, c: Change, seen: Option<String>) -> Result<StatusCode> {
    check_change(app, &c)?;
    let tagged = tagged(app);
    change(app, move |auth, _| Ok((what, auth.change_grants(c, &tagged, seen.as_deref())?))).await?;
    // A tag that begins to give something counts at once for those that have it.
    app.manager.sign_tags(None, &me().user);
    app.manager.settle_access().await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewRole {
    permissions: BTreeSet<Permission>,
    /// The one of `POST /access/preview`: if this no longer does the same, it is refused.
    #[serde(default)]
    seen: Option<String>,
}

pub async fn set_role(State(app): State<App>, Path(name): Path<String>, Json(b): Json<NewRole>) -> Result<StatusCode> {
    let c = Change { role: Some(RoleChange { name: name.clone(), permissions: Some(b.permissions) }), ..Default::default() };
    save(&app, format!("change role {}", name.escape_debug()), c, b.seen).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_role(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    let c = Change { role: Some(RoleChange { name: name.clone(), permissions: None }), ..Default::default() };
    save(&app, format!("delete role {}", name.escape_debug()), c, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGroup {
    members: BTreeSet<String>,
    grants: Vec<Given>,
    /// The one of `POST /access/preview`: if this no longer does the same, it is refused.
    #[serde(default)]
    seen: Option<String>,
}

pub async fn set_group(State(app): State<App>, Path(name): Path<String>, Json(b): Json<NewGroup>) -> Result<StatusCode> {
    let to = Some(GroupOfPeople { members: b.members, grants: b.grants });
    save(&app, format!("change group {}", name.escape_debug()), Change { group: Some(GroupChange { name, to }), ..Default::default() }, b.seen).await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn delete_group(State(app): State<App>, Path(name): Path<String>) -> Result<StatusCode> {
    save(&app, format!("delete group {}", name.escape_debug()), Change { group: Some(GroupChange { name, to: None }), ..Default::default() }, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewGrants {
    grants: Vec<Given>,
    /// The one of `POST /access/preview`: if this no longer does the same, it is refused.
    #[serde(default)]
    seen: Option<String>,
}

pub async fn set_person(State(app): State<App>, Path(name): Path<String>, Json(b): Json<NewGrants>) -> Result<StatusCode> {
    let c = Change { person: Some(PersonChange { name: name.clone(), access: None, grants: Some(b.grants) }), ..Default::default() };
    save(&app, format!("change what is given to {}", name.escape_debug()), c, b.seen).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Acceptance {
    tag: String,
    /// Machines and containers. They already have that tag, but somebody else put it.
    machines: BTreeSet<u32>,
    /// Volumes of containers with that tag, by name.
    #[serde(default)]
    volumes: BTreeSet<String>,
}

pub async fn accept(State(app): State<App>, Json(b): Json<Acceptance>) -> Result<StatusCode> {
    let tagged = tagged(&app);
    change(&app, move |auth, _| Ok((format!("accept machines with the tag {}", b.tag.escape_debug()), auth.accept_tag(&b.tag, &b.machines, &b.volumes, &tagged)?))).await?;
    app.manager.sign_tags(None, &me().user);
    app.manager.settle_access().await;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Missing {
    tag: String,
}

/// So that what is lost does not keep a project from being counted for ever.
pub async fn forget(State(app): State<App>, Json(b): Json<Missing>) -> Result<StatusCode> {
    // As the module has them now, not as of a while ago.
    app.manager.look_at_boxes().await?;
    app.manager.look_at_volumes().await?;
    let lost = lost(&app);
    change(&app, move |auth, _| Ok((format!("forget what is missing with the tag {}", b.tag.escape_debug()), auth.forget_lost(&b.tag, &lost)?))).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// About what: a machine, a network, a storage location, new machines of a project or, without any of them, the whole node.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Why {
    user: String,
    #[serde(default)]
    machine: Option<u32>,
    #[serde(default)]
    network: Option<String>,
    #[serde(default)]
    location: Option<String>,
    /// Instead of `location`, for the folder where disks go by default.
    #[serde(default)]
    data_folder: bool,
    #[serde(default)]
    project: Option<String>,
}

pub async fn explain(State(app): State<App>, Json(q): Json<Why>) -> Result<Json<Value>> {
    let what = match (q.machine, &q.network, &q.location, q.data_folder, &q.project) {
        (None, None, None, false, None) => What::Node,
        (Some(id), None, None, false, None) => {
            exists(&app, id)?;
            What::Machine(id)
        }
        (None, Some(n), None, false, None) => What::Network(n),
        (None, None, Some(l), false, None) => What::Location(Some(l)),
        (None, None, None, true, None) => What::Location(None),
        (None, None, None, false, Some(t)) => What::Project(t),
        _ => return Err(Error::bad("Ask about one thing")),
    };
    let mut v = app.auth.explain(&q.user, what)?;
    if let Some(id) = q.machine {
        // A tag on the machine that gives nothing yet is the first thing to look at.
        let all = app.auth.grants(&tagged(&app), &Lost::default())?;
        let waiting: Vec<_> = all["tags"].as_array().into_iter().flatten().filter(|t| t["waiting"].as_array().is_some_and(|l| l.contains(&json!(id)))).map(|t| t["tag"].clone()).collect();
        v["waiting"] = json!(waiting);
    }
    Ok(Json(v))
}
