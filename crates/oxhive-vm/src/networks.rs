//! Client of `oxhive-net`, the only module with privileges over the network of the node, and the
//! routes about networks. The module decides what is valid; here only who may ask.

use crate::access::{Permission::*, What};
use crate::api::{Accepted, App};
use crate::error::{Error, Result};
use crate::manager::shared::NewShared;
use crate::model::{Network, Settings};
use crate::shared::SharedEdit;
use crate::users_api::me;
use axum::{Json, extract::{Path, State}, http::StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

/// Time to prove that the node can still be reached before a change undoes itself.
const CONFIRM_SECS: u64 = 60;

/// Where the module is.
#[derive(Clone, Debug)]
pub enum Net {
    /// The kernel tells it who we are: there is no secret.
    Socket(PathBuf),
    /// For trials: with its token, we could do anything it can.
    Tcp { addr: SocketAddr, token_file: PathBuf },
}

/// What the module gives for a card.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Plugged {
    pub vm: u32,
    pub network: String,
    pub tap: Option<String>,
    pub mtu: u32,
    pub error: Option<String>,
    /// Only for the card of a container, or of a machine that runs or is about to.
    #[serde(default)]
    pub given: Option<Given>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Given {
    /// An older module does not say it.
    #[serde(default)]
    pub asked: Answers,
    pub address: Option<Ipv4Addr>,
    pub prefix: u8,
    pub router: Option<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub zone: Option<String>,
    pub name: Option<String>,
    pub address6: Option<Ipv6Addr>,
    pub router6: Option<Ipv6Addr>,
}

/// Whether somebody answers a machine that asks for its address.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answers {
    Always,
    #[default]
    Perhaps,
    Never,
}

const ABSENT: &str = "The network module (oxhive-net) is not running on this node";

fn unavailable(m: impl Into<String>) -> Error {
    Error { status: StatusCode::SERVICE_UNAVAILABLE, message: m.into() }
}

fn cannot_connect(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>().is_some_and(|e| matches!(e.kind(), ErrorKind::ConnectionRefused | ErrorKind::NotFound))
}

impl Net {
    async fn exchange(&self, method: &str, path: &str, body: &str, limit: Duration) -> anyhow::Result<(u16, Vec<u8>)> {
        match self {
            Self::Tcp { addr, token_file } => {
                let token = tokio::fs::read_to_string(token_file).await?;
                crate::modules::call(*addr, method, path, token.trim(), body, limit).await
            }
            #[cfg(unix)]
            Self::Socket(path_) => {
                crate::modules::exchange(async { Ok(tokio::net::UnixStream::connect(path_).await?) }, "localhost", method, path, "", body, limit).await
            }
            #[cfg(not(unix))]
            Self::Socket(_) => Err(std::io::Error::from(ErrorKind::NotFound).into()),
        }
    }

    pub async fn call(&self, method: &str, path: &str, body: &Value, limit: u64) -> Result<Value> {
        let body = if body.is_null() { String::new() } else { body.to_string() };
        let (status, reply) = self.exchange(method, path, &body, Duration::from_secs(limit)).await.map_err(|e| {
            if cannot_connect(&e) {
                unavailable(ABSENT)
            } else {
                unavailable(format!("The network module (oxhive-net) is not answering: {e:#}"))
            }
        })?;
        let value = serde_json::from_slice::<Value>(&reply).ok();
        if status == 200 {
            return value.ok_or_else(|| unavailable("The network module gave an unexpected reply"));
        }
        let message = value.and_then(|v| v["error"].as_str().map(str::to_owned));
        // A 401 would look like an expired browser session, and a 403 like a missing role.
        let status = StatusCode::from_u16(status).ok().filter(|s| !matches!(s.as_u16(), 401 | 403)).unwrap_or(StatusCode::BAD_GATEWAY);
        Err(Error { status, message: message.unwrap_or_else(|| "The network module refused".into()) })
    }

    async fn state(&self) -> Value {
        match self.call("GET", "/v1/vm/state", &Value::Null, 15).await {
            Ok(data) => json!({ "state": "ok", "data": data }),
            Err(e) if e.message == ABSENT => json!({ "state": "absent" }),
            Err(e) => json!({ "state": "error", "message": e.message }),
        }
    }
}

// ---- Routes ----

fn net(app: &App) -> Result<Net> {
    app.manager.net().ok_or_else(|| unavailable("The network module is not configured on this node"))
}

/// Fixing addresses and turning protections off affects the other machines of the network, so
/// having only some machines is not enough: what there was may only be kept, and a new one had nothing.
pub fn check_protection(before: Option<&Settings>, after: &Settings) -> Result<()> {
    if me().access.may(VmConfigure, What::Node) {
        return Ok(());
    }
    let special = |n: &Network| matches!(n, Network::Named { addresses, any_address, dhcp_server, .. } if !addresses.is_empty() || *any_address || *dhcp_server);
    let new = after.networks.iter().map(|c| &c.network).filter(|n| special(n));
    if new.into_iter().all(|n| before.is_some_and(|b| b.networks.iter().any(|c| c.network == *n))) {
        return Ok(());
    }
    let message = "Only an administrator of the whole node can fix addresses or turn off the protection of a card".into();
    Err(Error { status: StatusCode::FORBIDDEN, message })
}

/// To those who only have some machines, just what they need to choose a network for them.
fn for_some(v: &Value) -> Value {
    if v["state"] != "ok" {
        return json!({ "state": v["state"], "message": "The network module is not answering" });
    }
    let list = v["data"]["intent"]["networks"].as_array().cloned().unwrap_or_default();
    // What was given apart is not told to the rest.
    let mine = |n: &&Value| me().access.told(NetworkUse, What::Network(n["name"].as_str().unwrap_or_default()));
    let list: Vec<_> = list.iter().filter(mine).map(|n| json!({ "name": n["name"], "cidrs": n["cidrs"] })).collect();
    json!({ "state": "ok", "data": { "intent": { "networks": list }, "shared": v["data"]["shared"] } })
}

pub async fn list(State(app): State<App>) -> Json<Value> {
    let mut v = match app.manager.net() {
        Some(net) => net.state().await,
        None => json!({ "state": "absent" }),
    };
    if v["state"] == "ok" {
        v["data"]["shared"] = app.manager.shared_names();
    }
    Json(if me().access.everywhere() { v } else { for_some(&v) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    /// The one given by `GET /networks`.
    revision: String,
    intent: Value,
    #[serde(default)]
    accept_risk: bool,
}

/// What would change, without changing anything.
pub async fn preview(State(app): State<App>, Json(e): Json<Edit>) -> Result<Json<Value>> {
    let body = json!({ "revision": e.revision, "intent": e.intent });
    net(&app)?.call("POST", "/v1/vm/preview", &body, 30).await.map(Json)
}

/// Unless it only touches the firewall, `GET /networks` then shows it as pending, and it undoes
/// itself if nobody confirms it.
pub async fn change(State(app): State<App>, Json(e): Json<Edit>) -> Result<Accepted> {
    let net = net(&app)?;
    let body = json!({ "change": { "revision": e.revision, "intent": e.intent }, "accept_risk": e.accept_risk, "confirm_secs": CONFIRM_SECS });
    Ok(app.run("change networks", None, |m| async move {
        net.call("POST", "/v1/vm/change", &body, 90).await?;
        m.check_ports();
        Ok(())
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Confirm {
    id: String,
}

pub async fn confirm(State(app): State<App>, Json(c): Json<Confirm>) -> Result<Accepted> {
    let net = net(&app)?;
    Ok(app.run("keep the network change", None, |m| async move {
        net.call("POST", "/v1/vm/confirm", &json!({ "id": c.id }), 30).await?;
        m.check_ports();
        Ok(())
    }))
}

pub async fn revert(State(app): State<App>) -> Result<Accepted> {
    let net = net(&app)?;
    Ok(app.run("undo the network change", None, |m| async move {
        net.call("POST", "/v1/vm/revert", &json!({}), 90).await?;
        m.check_ports();
        Ok(())
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    from: String,
    to: String,
    service: String,
}

pub async fn explain(State(app): State<App>, Json(q): Json<Question>) -> Result<Json<Value>> {
    let (net, body) = (net(&app)?, json!({ "from": q.from, "to": q.to, "service": q.service }));
    // An address that was taken away a moment ago would still count.
    let told = app.manager.ports_told().await;
    let mut answer = net.call("POST", "/v1/vm/explain", &body, 15).await?;
    if let Err(e) = told {
        // Until a change is kept nothing else can be told, but the answer is already with it.
        if net.call("GET", "/v1/vm/state", &Value::Null, 15).await?["pending"].is_null() {
            return Err(Error { message: format!("The networks are changing, and the answer could be of before. Ask again in a moment. {}", e.message), ..e });
        }
        answer["changing"] = json!(true);
    }
    Ok(Json(answer))
}

/// Asking starts the count, and it stops by itself when nobody asks.
pub async fn talks(State(app): State<App>) -> Result<Json<Value>> {
    net(&app)?.call("GET", "/v1/vm/talks", &Value::Null, 30).await.map(Json)
}

// ---- Networks between nodes ----

pub async fn shared(State(app): State<App>) -> Json<Value> {
    Json(app.manager.shared_view().await)
}

pub async fn create_shared(State(app): State<App>, Json(n): Json<NewShared>) -> Accepted {
    app.run("create a network between nodes", None, |m| async move { m.create_shared(n).await.map(drop) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SharedChange {
    /// The one given by `GET /networks/shared`.
    revision: String,
    change: SharedEdit,
}

pub async fn edit_shared(State(app): State<App>, Path(id): Path<String>, Json(c): Json<SharedChange>) -> Accepted {
    app.run("change a network between nodes", None, |m| async move { m.edit_shared(&id, &c.revision, c.change) })
}

pub async fn accept_shared(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    app.run("accept a network between nodes", None, |m| async move { m.accept_shared(&id).await })
}

pub async fn leave_shared(State(app): State<App>, Path(id): Path<String>) -> Accepted {
    app.run("leave a network between nodes", None, |m| async move { m.leave_shared(&id) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    revision: String,
    /// Fingerprint of the one that has the other version.
    node: String,
    /// Whether the version of this node stays.
    ours: bool,
}

pub async fn resolve_shared(State(app): State<App>, Path(id): Path<String>, Json(c): Json<Choice>) -> Accepted {
    app.run("choose a version of a network between nodes", None, |m| async move { m.resolve_shared(&id, &c.revision, &c.node, c.ours) })
}
