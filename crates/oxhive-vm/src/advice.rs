//! Both ends of the conversation with `oxhive-advice`: what it may read, with a token of its own
//! that only opens a few doors, and the bridge that takes its answers to the browser. It never
//! does anything here: what it advises is asked for by a person, through the usual routes.

use crate::manager::careful::{has_looked, mark, still};
use crate::api::App;
use crate::auth::Identity;
use crate::error::{Error, Result};
use crate::modules::{call, outcome};
use crate::users::{Access, Role};
use crate::users_api::{bearer, me};
use anyhow::Context;
use axum::{
    Json, Router,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use subtle::ConstantTimeEq;

/// All that the module needs, always to look.
const READS: [&str; 9] = ["/node", "/vms", "/storage", "/isos", "/backups", "/fleet", "/node/metrics", "/vms/{id}/metrics", "/vms/{id}/snapshots"];

fn read(app: &App, file: &str) -> anyhow::Result<String> {
    let path = app.manager.data.join("advice").join(file);
    Ok(std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?.trim().into())
}

/// The module itself, if it is who asks and only for what it reads. Without it there is no token.
pub fn reader(app: &App, headers: &HeaderMap, method: &str, path: &str) -> Option<Identity> {
    if method != "GET" || !READS.contains(&path) {
        return None;
    }
    let (given, token) = (bearer(headers)?, read(app, "reader.token").ok()?);
    let same = token.len() >= 32 && bool::from(given.as_bytes().ct_eq(token.as_bytes()));
    same.then(|| Identity { user: "oxhive-advice".into(), access: Access { role: Role::Viewer, vms: None }.into(), session: None, token: Some("reader".into()) })
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/advice", get(advice))
        .route("/advice/costs", get(async |State(a): State<App>| Json(costs(&a).await)))
        .route("/advice/report", get(report))
        .route("/advice/what-if", post(what_if))
        .route("/advice/settings", put(set_costs))
        .route("/advice/refresh", post(refresh))
        .route("/advice/{key}/dismiss", post(dismiss).delete(async |State(a): State<App>, Path(key): Path<String>| {
            change(a, format!("bring back the advice {}", clean(&key)?), "DELETE", format!("/v1/advice/{}/dismiss", clean(&key)?), Value::Null).await
        }))
}

/// It ends up in the first line of a request.
fn clean(s: &str) -> Result<&str> {
    let ok = (1..=100).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.:".contains(&b)) && !s.contains("..");
    if ok { Ok(s) } else { Err(Error::not_found("That advice does not exist")) }
}

fn access(app: &App) -> Option<anyhow::Result<(SocketAddr, String)>> {
    let addr = read(app, "api.addr").ok()?;
    Some((|| {
        let token = read(app, "api.token")?;
        anyhow::ensure!(token.bytes().all(|b| b.is_ascii_graphic()), "the token of the advice module is damaged");
        Ok((addr.parse().context("the address of the advice module is damaged")?, token))
    })())
}

fn reach(app: &App) -> Result<(SocketAddr, String)> {
    Ok(access(app).ok_or_else(|| Error::not_found("The advice module is not running"))??)
}

/// With the revision of its settings, which the module does not know about.
async fn costs(app: &App) -> Value {
    let mut v = show(app, "/v1/costs", Duration::from_secs(5)).await;
    if let Some(revision) = v.pointer("/data/settings").map(mark) {
        v["data"]["revision"] = revision.into();
    }
    v
}

async fn set_costs(State(app): State<App>, Json(s): Json<Value>) -> Result<(StatusCode, Json<Value>)> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let (addr, token) = reach(&app)?;
    Ok(app.run("change the prices and groups of the costs", None, |_| async move {
        let _one = ONE.lock().await;
        if has_looked() {
            let (status, reply) = call(addr, "GET", "/v1/costs", &token, "", Duration::from_secs(5)).await?;
            if !(200..300).contains(&status) {
                return Err(refused(status, &reply));
            }
            still(&serde_json::from_slice::<Value>(&reply)?["settings"])?;
        }
        let (status, reply) = call(addr, "PUT", "/v1/settings", &token, &s.to_string(), Duration::from_secs(5)).await?;
        if (200..300).contains(&status) { Ok(()) } else { Err(refused(status, &reply)) }
    }))
}

/// It gives up looking after 10 s, and answers with what it had.
const LOOKING: Duration = Duration::from_secs(15);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sight {
    /// Look again before answering, unless it has just looked and nothing changed since.
    #[serde(default)]
    fresh: bool,
}

async fn advice(State(app): State<App>, Query(q): Query<Sight>) -> Json<Value> {
    Json(if q.fresh { show(&app, "/v1/advice?fresh=true", LOOKING).await } else { show(&app, "/v1/advice", Duration::from_secs(5)).await })
}

async fn show(app: &App, path: &str, wait: Duration) -> Value {
    match access(app) {
        None => json!({ "state": "absent" }),
        Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
        Some(Ok((addr, token))) => outcome(call(addr, "GET", path, &token, "", wait).await),
    }
}

/// What it says when it refuses. Its codes are not the ones of the user.
fn refused(status: u16, reply: &[u8]) -> Error {
    let message = serde_json::from_slice::<Value>(reply).ok().and_then(|v| v["message"].as_str().map(str::to_owned));
    let status = if status == 400 { StatusCode::BAD_REQUEST } else { StatusCode::BAD_GATEWAY };
    Error { status, message: message.unwrap_or_else(|| "The advice module did not understand it".into()) }
}

/// What machines of some sizes would cost. Nothing if the module is not there, or is of before it knew.
pub(crate) async fn price(app: &App, sizes: &Value) -> Option<Value> {
    let (addr, token) = access(app)?.ok()?;
    let (status, reply) = call(addr, "POST", "/v1/price", &token, &sizes.to_string(), Duration::from_secs(5)).await.ok()?;
    if status == 200 { serde_json::from_slice(&reply).ok() } else { None }
}

/// It changes nothing, so it answers at once and is not a task.
async fn what_if(State(app): State<App>, Json(q): Json<Value>) -> Result<Json<Value>> {
    let (addr, token) = reach(&app)?;
    let (status, reply) = call(addr, "POST", "/v1/what-if", &token, &q.to_string(), LOOKING + Duration::from_secs(20)).await?;
    if status != 200 {
        return Err(refused(status, &reply));
    }
    Ok(Json(serde_json::from_slice(&reply)?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sheet {
    /// `machines` or `advice`.
    what: String,
}

async fn report(State(app): State<App>, Query(q): Query<Sheet>) -> Result<Response> {
    let what = Some(q.what.as_str()).filter(|w| ["machines", "advice"].contains(w)).ok_or_else(|| Error::bad("The report is machines or advice"))?;
    let (addr, token) = reach(&app)?;
    let (status, reply) = call(addr, "GET", &format!("/v1/report?what={what}"), &token, "", Duration::from_secs(20)).await?;
    if status != 200 {
        return Err(refused(status, &reply));
    }
    let name = format!("attachment; filename=\"oxhive-{what}.csv\"");
    Ok(([(header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()), (header::CONTENT_DISPOSITION, name)], reply).into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Reread {
    /// Only this machine and the node; without it, everything.
    #[serde(default)]
    vm: Option<u32>,
}

async fn refresh(State(app): State<App>, Json(r): Json<Reread>) -> Result<(StatusCode, Json<Value>)> {
    change(app, "look again at what can be advised".into(), "POST", "/v1/refresh".into(), json!({ "vm": r.vm })).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutAway {
    #[serde(default)]
    reason: String,
}

async fn dismiss(State(app): State<App>, Path(key): Path<String>, Json(d): Json<PutAway>) -> Result<(StatusCode, Json<Value>)> {
    let body = json!({ "by": me().user, "reason": d.reason });
    change(app, format!("put away the advice {}", clean(&key)?), "POST", format!("/v1/advice/{}/dismiss", clean(&key)?), body).await
}

/// As a task, so that it is on record who did it.
async fn change(app: App, action: String, method: &'static str, path: String, body: Value) -> Result<(StatusCode, Json<Value>)> {
    let (addr, token) = reach(&app)?;
    let body = if body.is_null() { String::new() } else { body.to_string() };
    Ok(app.run(&action, None, |_| async move {
        let (status, reply) = call(addr, method, &path, &token, &body, Duration::from_secs(5)).await?;
        if (200..300).contains(&status) { Ok(()) } else { Err(refused(status, &reply)) }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_strange_reaches_the_request() {
        assert!(clean("ends:location:tank").is_ok());
        for bad in ["", "a b", "a\r\nX: y", "../x", "a/b", "a?b", "ñ"] {
            assert!(clean(bad).is_err(), "{bad:?}");
        }
        assert_eq!((refused(400, br#"{"message":"No"}"#).message.as_str(), refused(401, b"x").status), ("No", StatusCode::BAD_GATEWAY));
    }
}
