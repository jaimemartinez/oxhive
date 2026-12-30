//! The routes of the scheduled actions and the reactions. What they do is in `manager/actions.rs`.

use crate::api::App;
use crate::error::{Error, Result};
use crate::audit_api::{Of, clashes, theirs};
use crate::manager::actions::{Asker, Changed, NewAction};
use crate::users_api::me;
use crate::watch;
use axum::{
    Json, Router,
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/actions", get(list).post(add))
        .route("/actions/preview", post(preview))
        .route("/actions/{rule}", put(change).delete(remove))
        .route("/actions/{rule}/pause", post(pause))
        .route("/actions/{rule}/skip", post(skip))
        .route("/actions/{rule}/dismiss", post(dismiss))
        .route("/actions/{rule}/try", post(try_it))
        .route("/alerts/destinations/{name}/everyone", put(share))
        .route("/vms/{id}/actions", get(of_machine))
}

fn asking<T>(f: impl FnOnce(&Asker) -> T) -> T {
    let me = me();
    f(&Asker { name: &me.user, rights: &me.access, here: me.session.is_some() && !me.is_remote() })
}

/// What was said when they were done, for whoever only sees some machines.
fn modest(app: &App, mut v: Value) -> Value {
    if !me().access.everywhere() {
        app.manager.hide_folders(&mut v, &["wrong"]);
        for r in v.get_mut("rules").and_then(Value::as_array_mut).into_iter().flatten() {
            app.manager.hide_folders(r, &["last", "left", "times", "halted"]);
        }
        for n in v.get_mut("next").and_then(Value::as_array_mut).into_iter().flatten() {
            app.manager.hide_folders(n, &["trouble"]);
        }
    }
    v
}

async fn list(State(app): State<App>) -> Json<Value> {
    // Without them the alerts are no events and nobody can be told.
    let alerts = watch::alerts(&app.manager.data).await;
    Json(modest(&app, asking(|who| {
        let mut out = app.manager.actions_view(who);
        out["alerts"] = alerts["state"].clone();
        out["destinations"] = app.manager.destinations_for(&alerts["data"]["destinations"], who).into();
        out
    })))
}

/// One that is not there would never be told. If the alerts do not answer it is not known, and it is said when its time comes.
async fn is_there(app: &App, n: &NewAction) -> Result<()> {
    let Some(to) = n.destination() else { return Ok(()) };
    let alerts = watch::alerts(&app.manager.data).await;
    match alerts["data"]["destinations"].as_array() {
        Some(all) if all.iter().all(|d| d["name"] != to) => Err(Error::bad("There is no destination of the alerts with that name")),
        _ => Ok(()),
    }
}

async fn add(State(app): State<App>, Json(n): Json<NewAction>) -> Result<Json<Value>> {
    is_there(&app, &n).await?;
    Ok(Json(json!({ "id": asking(|who| app.manager.add_action(&n, who))? })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionPreview {
    action: NewAction,
    /// The one that is being changed, which is not compared with itself.
    #[serde(default)]
    rule: Option<String>,
}

async fn preview(State(app): State<App>, Json(p): Json<ActionPreview>) -> Result<Json<Value>> {
    Ok(Json(asking(|who| app.manager.preview_action(&p.action, p.rule.as_deref(), who, &app.tasks))?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ChangedAction {
    /// The rule that you were shown before changing it, in the same words. What others changed since is kept, and is said in
    /// `theirs`. What both changed is not saved, nor anything else: it answers 409, like the settings of a machine.
    #[serde(default)]
    seen: Option<NewAction>,
    #[serde(flatten)]
    action: NewAction,
}

async fn change(State(app): State<App>, Path(rule): Path<String>, Json(b): Json<ChangedAction>) -> Result<Response> {
    is_there(&app, &b.action).await?;
    Ok(match asking(|who| app.manager.set_action(&rule, &b.action, b.seen.as_ref(), who))? {
        Changed::Saved(j) if j.theirs.is_empty() => StatusCode::NO_CONTENT.into_response(),
        Changed::Saved(j) => Json(json!({ "theirs": theirs(&app, Of::Rule(&rule), &j).await })).into_response(),
        Changed::Clash(j, both) => clashes(&app, Of::Rule(&rule), &j, &both.0, &both.1).await.ok_or_else(|| Error::conflict("The rule changed in the meantime"))?.into_response(),
    })
}

async fn remove(State(app): State<App>, Path(rule): Path<String>) -> Result<StatusCode> {
    asking(|who| app.manager.remove_action(&rule, who)).map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionPause {
    paused: bool,
}

async fn pause(State(app): State<App>, Path(rule): Path<String>, Json(p): Json<ActionPause>) -> Result<StatusCode> {
    asking(|who| app.manager.pause_action(&rule, p.paused, who)).map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActionSkip {
    /// The `at` of its next time, or null to do it after all.
    #[serde(deserialize_with = "Option::deserialize")]
    at: Option<u64>,
}

async fn skip(State(app): State<App>, Path(rule): Path<String>, Json(s): Json<ActionSkip>) -> Result<StatusCode> {
    asking(|who| app.manager.skip_action(&rule, s.at, who)).map(|_| StatusCode::NO_CONTENT)
}

async fn dismiss(State(app): State<App>, Path(rule): Path<String>) -> Result<StatusCode> {
    asking(|who| app.manager.dismiss_action(&rule, who)).map(|_| StatusCode::NO_CONTENT)
}

async fn try_it(State(app): State<App>, Path(rule): Path<String>) -> Result<Json<Value>> {
    let me = me();
    let who = Asker { name: &me.user, rights: &me.access, here: me.session.is_some() && !me.is_remote() };
    Ok(Json(json!({ "said": app.manager.try_action(&rule, &who, &app.tasks).await? })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Shared {
    /// Whether everybody who makes rules may send messages to it.
    everyone: bool,
}

async fn share(State(app): State<App>, Path(name): Path<String>, Json(s): Json<Shared>) -> Result<StatusCode> {
    app.manager.share_destination(watch::clean(&name)?, s.everyone)?;
    Ok(StatusCode::NO_CONTENT)
}

async fn of_machine(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(modest(&app, asking(|who| app.manager.actions_of(id, who))?)))
}

/// Does them when their time comes, for as long as the server lives.
pub async fn keep(app: App) {
    let parts = app.clone();
    let emptying = Arc::new(move || {
        let app = parts.clone();
        Box::pin(async move { crate::ha_api::emptying(&app).await }) as std::pin::Pin<Box<dyn Future<Output = bool> + Send>>
    });
    app.manager.clone().schedule_actions(app.tasks.clone(), emptying).await;
}
