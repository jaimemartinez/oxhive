//! Both ends of the conversation with `oxhive-balance`: what it may ask, with a token of its own that only
//! opens a few doors, and the bridge that takes its answers to the browser. It moves a machine through the same
//! routes as a person, with its name in the activity, and only does it if somebody chose that it does.

use crate::api::App;
use crate::auth::Identity;
use crate::error::{Error, Result};
use crate::modules::{call, outcome};
use crate::users::{Access, Role};
use crate::users_api::bearer;
use anyhow::Context;
use axum::{
    Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::{get, post, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use subtle::ConstantTimeEq;

const READS: [&str; 10] = ["/node", "/containers", "/advice/costs", "/storage", "/tasks", "/tasks/{id}", "/vms", "/nodes", "/node/metrics", "/vms/{id}/metrics"];
/// Whether a machine could be moved. It changes nothing, but a person needs to be an administrator to ask it.
const CHECK: &str = "/vms/{id}/migrate/check";
/// Moving one, by itself or through high availability.
const MOVES: [&str; 2] = ["/vms/{id}/migrate", "/ha/machines/{id}/move"];

fn read(app: &App, file: &str) -> anyhow::Result<String> {
    let path = app.manager.data.join("balance").join(file);
    Ok(std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?.trim().into())
}

/// The module itself, if it is who asks and only for what it needs. Without it there is no token.
pub fn reader(app: &App, headers: &HeaderMap, method: &str, path: &str) -> Option<Identity> {
    let role = match method {
        "GET" if READS.contains(&path) => Role::Viewer,
        "POST" if path == CHECK || MOVES.contains(&path) => Role::Administrator,
        _ => return None,
    };
    let (given, token) = (bearer(headers)?, read(app, "reader.token").ok()?);
    let same = token.len() >= 32 && bool::from(given.as_bytes().ct_eq(token.as_bytes()));
    same.then(|| itself(role))
}

fn itself(role: Role) -> Identity {
    Identity { user: "oxhive-balance".into(), access: Access { role, vms: None }.into(), session: None, token: Some("reader".into()) }
}

/// Whether who asks may read the names of those who have a machine. What the module learns is written where everybody who
/// sees the balance reads it, so it only gets how many they are.
pub fn may_name(who: &Identity) -> bool {
    who.access.rules() && !(who.user == "oxhive-balance" && who.token.as_deref() == Some("reader"))
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/balance", get(show))
        .route("/balance/rules", put(set_rules))
        .route("/balance/rules/check", post(check_rules))
        .route("/balance/settings", put(set_limit))
        .route("/balance/way", put(set_way))
        .route("/balance/dismiss", post(dismiss))
        .route("/balance/restore", post(restore))
}

fn access(app: &App) -> Option<anyhow::Result<(SocketAddr, String)>> {
    let addr = read(app, "api.addr").ok()?;
    Some((|| {
        let token = read(app, "api.token")?;
        anyhow::ensure!(token.bytes().all(|b| b.is_ascii_graphic()), "the token of the balance module is damaged");
        Ok((addr.parse().context("the address of the balance module is damaged")?, token))
    })())
}

async fn show(State(app): State<App>) -> Json<Value> {
    Json(match access(&app) {
        None => json!({ "state": "absent" }),
        Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
        Some(Ok((addr, token))) => outcome(call(addr, "GET", "/v1/balance", &token, "", Duration::from_secs(5)).await),
    })
}

async fn ask(app: &App, method: &str, path: &str, body: Value) -> Result<Value> {
    let gone = || Error::conflict("The service that keeps the rules between machines is not running on this node, or does not answer");
    let (addr, token) = access(app).ok_or_else(gone)??;
    // It writes in the cluster, which gives up by itself before this.
    let (status, reply) = call(addr, method, path, &token, &body.to_string(), Duration::from_secs(40)).await.map_err(|_| gone())?;
    let v: Value = serde_json::from_slice(&reply).unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(v);
    }
    // A 401 would look like an expired browser session.
    let status = StatusCode::from_u16(status).ok().filter(|s| *s != StatusCode::UNAUTHORIZED).unwrap_or(StatusCode::BAD_GATEWAY);
    Err(Error { status, message: v["message"].as_str().unwrap_or("The rules service did not understand it").into() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteRules {
    /// All of them: the ones that are missing are deleted.
    rules: Value,
    /// The `version` that was read with them. If somebody has changed them since, it is refused.
    version: u64,
}

async fn set_rules(State(app): State<App>, Json(r): Json<WriteRules>) -> Result<StatusCode> {
    ask(&app, "PUT", "/v1/rules", json!({ "rules": r.rules, "version": r.version })).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DraftRules {
    /// All of them, as they would be.
    rules: Value,
}

async fn check_rules(State(app): State<App>, Json(r): Json<DraftRules>) -> Result<Json<Value>> {
    ask(&app, "POST", "/v1/rules/check", json!({ "rules": r.rules })).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct WorkLimit {
    /// Percent of its processor from which a node has too much work: 50 to 95.
    limit: u32,
}

async fn set_limit(State(app): State<App>, Json(l): Json<WorkLimit>) -> Result<StatusCode> {
    ask(&app, "PUT", "/v1/settings", json!({ "limit": l.limit })).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BalanceWay {
    /// What is advised is also done. Otherwise, it is only said.
    itself: bool,
    /// Only between these minutes of the day, in UTC. At any time without them.
    #[serde(default)]
    from: Option<u32>,
    #[serde(default)]
    to: Option<u32>,
    /// Also the machines that high availability protects, which are without protection while they move.
    #[serde(default)]
    protected: bool,
    /// A machine that its last move stopped for longer than these milliseconds is only moved for a rule that must be met. 1000 by default.
    #[serde(default)]
    pause: Option<u64>,
}

async fn set_way(State(app): State<App>, Json(w): Json<BalanceWay>) -> Result<StatusCode> {
    ask(&app, "PUT", "/v1/way", json!({ "itself": w.itself, "from": w.from, "to": w.to, "protected": w.protected, "pause": w.pause.unwrap_or(1000) })).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveAdvice {
    /// The `key` of a proposal.
    proposal: String,
}

async fn dismiss(State(app): State<App>, Json(m): Json<MoveAdvice>) -> Result<StatusCode> {
    ask(&app, "POST", "/v1/dismiss", json!({ "key": m.proposal })).await.map(|_| StatusCode::NO_CONTENT)
}

async fn restore(State(app): State<App>) -> Result<StatusCode> {
    ask(&app, "POST", "/v1/restore", Value::Null).await.map(|_| StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_module_is_told_how_many_and_never_who() {
        let module = itself(Role::Administrator);
        assert!(module.access.rules() && !may_name(&module));
        // A person with that name is still a person.
        assert!(may_name(&Identity { session: Some("s".into()), token: None, ..module.clone() }));
        assert!(!may_name(&Identity { session: Some("s".into()), token: None, ..itself(Role::Viewer) }));
    }
}
