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
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::Duration;

/// Time to prove that the node can still be reached before a change undoes itself.
pub(crate) const CONFIRM_SECS: u64 = 60;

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
    /// Those of its machine in the firewall of the networks that are only of the node. An earlier module does not say it.
    #[serde(default)]
    pub groups: BTreeSet<String>,
    /// Absent if it has no interface, or that module does not count them.
    #[serde(default)]
    pub connections: Option<Connections>,
}

/// The connections of one card, as the module that counts them says it.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Connections {
    pub limit: u32,
    pub refused: u64,
    #[serde(default)]
    pub ago: Option<u64>,
}

/// The interface for a card on a bridge of the node, or why there is none.
#[derive(Clone, Debug, Deserialize)]
pub struct Joined {
    pub vm: u32,
    pub mac: String,
    pub tap: Option<String>,
    pub mtu: u32,
    pub error: Option<String>,
    #[serde(default)]
    pub connections: Option<Connections>,
}

#[derive(Debug, Deserialize)]
pub struct Outside {
    pub cards: Vec<Joined>,
    /// Of machines that have not ended yet: they are taken away later.
    pub left: usize,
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

fn has_nft(root: &std::path::Path) -> bool {
    let nft = std::fs::metadata(root.join("usr/sbin/nft"));
    #[cfg(unix)]
    let runs = nft.is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    #[cfg(not(unix))]
    let runs = nft.is_ok();
    runs
}

/// Why systemd skips its unit, which has a condition and so does not fail: it is on, and what it needs is not there.
fn skipped(root: &std::path::Path) -> bool {
    !has_nft(root) && root.join("etc/systemd/system/multi-user.target.wants/oxhive-net.service").symlink_metadata().is_ok()
}

/// The package leaves it off, so whoever finds this has to know how to turn it on.
fn absent(root: &std::path::Path) -> String {
    let first = if has_nft(root) { "" } else { "apt update && apt install nftables && " };
    let (why, how) = if skipped(root) { (": it needs the package nftables, which is not installed", "restart") } else { ("", "enable --now") };
    format!("{ABSENT}{why}. \"Networks\" has the button that turns it on, or run \"{first}systemctl {how} oxhive-net\" in a terminal of the node, as root")
}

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
                unavailable(absent(std::path::Path::new("/")))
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
            Err(e) if e.message.starts_with(ABSENT) => json!({ "state": "absent", "skipped": skipped(std::path::Path::new("/")) }),
            Err(e) => json!({ "state": "error", "message": e.message }),
        }
    }
}

// ---- Routes ----

pub(crate) fn net(app: &App) -> Result<Net> {
    app.manager.net().ok_or_else(|| unavailable("The network module is not configured on this node"))
}

/// The services of several machines that this node gives, by name. None if it cannot be known.
pub async fn given(app: &App) -> Option<Vec<String>> {
    let Some(net) = app.manager.net() else { return Some(vec![]) };
    let all = net.call("GET", "/v1/vm/fronts", &Value::Null, 5).await.ok()?;
    Some(all["fronts"].as_array()?.iter().filter_map(|f| f["name"].as_str().map(String::from)).collect())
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

/// All of it, for whoever sees the whole node.
pub(crate) async fn state(app: &App) -> Value {
    let mut v = match app.manager.net() {
        Some(net) => net.state().await,
        None => json!({ "state": "absent" }),
    };
    if v["state"] == "ok" {
        v["data"]["shared"] = app.manager.shared_names();
        v["data"]["left_groups"] = app.manager.left_groups_view();
    }
    v
}

pub async fn list(State(app): State<App>) -> Json<Value> {
    let v = state(&app).await;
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
    let net = net(&app)?;
    app.manager.check_groups(&net, &e.intent).await?;
    let body = json!({ "revision": e.revision, "intent": e.intent });
    net.call("POST", "/v1/vm/preview", &body, 30).await.map(Json)
}

/// Unless it only touches the firewall, `GET /networks` then shows it as pending, and it undoes
/// itself if nobody confirms it.
pub async fn change(State(app): State<App>, Json(e): Json<Edit>) -> Result<Accepted> {
    let net = net(&app)?;
    app.manager.check_groups(&net, &e.intent).await?;
    let body = json!({ "change": { "revision": e.revision, "intent": e.intent }, "accept_risk": e.accept_risk, "confirm_secs": CONFIRM_SECS });
    Ok(app.run("change networks", None, |m| async move {
        net.call("POST", "/v1/vm/change", &body, 90).await?;
        m.networks_changed();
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
        m.networks_changed();
        Ok(())
    }))
}

/// Somebody decided that it does not go in them. Putting it in them is a change of the networks.
pub async fn forget_groups(State(app): State<App>, Path(id): Path<u32>) -> Result<StatusCode> {
    app.manager.forget_groups(id)?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn revert(State(app): State<App>) -> Result<Accepted> {
    let net = net(&app)?;
    Ok(app.run("undo the network change", None, |m| async move {
        net.call("POST", "/v1/vm/revert", &json!({}), 90).await?;
        m.networks_changed();
        Ok(())
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    pub from: String,
    pub to: String,
    pub service: String,
}

pub async fn explain(State(app): State<App>, Json(q): Json<Question>) -> Result<Json<Value>> {
    let (mut answer, changing) = settled(&app, "/v1/vm/explain", &json!({ "from": q.from, "to": q.to, "service": q.service })).await?;
    if changing {
        answer["changing"] = json!(true);
    }
    Ok(Json(answer))
}

/// The answer to a question about the networks, and whether it is with a change that nobody has kept yet.
pub(crate) async fn settled(app: &App, path: &str, body: &Value) -> Result<(Value, bool)> {
    let net = net(app)?;
    // An address that was taken away a moment ago would still count.
    let told = app.manager.ports_told().await;
    let answer = net.call("POST", path, body, 15).await?;
    let Err(e) = told else { return Ok((answer, false)) };
    // Until a change is kept nothing else can be told, but the answer is already with it.
    if net.call("GET", "/v1/vm/state", &Value::Null, 15).await?["pending"].is_null() {
        return Err(Error { message: format!("The networks are changing, and the answer could be of before. Ask again in a moment. {}", e.message), ..e });
    }
    Ok((answer, true))
}

/// Asking starts the count, and it stops by itself when nobody asks.
pub async fn talks(State(app): State<App>) -> Result<Json<Value>> {
    net(&app)?.call("GET", "/v1/vm/talks", &Value::Null, 30).await.map(Json)
}

/// Services that several machines give together, and how each of those machines is.
pub async fn services(State(app): State<App>) -> Result<Json<Value>> {
    net(&app)?.call("GET", "/v1/vm/fronts", &Value::Null, 15).await.map(Json)
}

/// The networks where what goes by is kept.
pub async fn seen_where(State(app): State<App>) -> Result<Json<Value>> {
    net(&app)?.call("GET", "/v1/vm/seen", &Value::Null, 15).await.map(Json)
}

pub async fn seen(State(app): State<App>, Path(network): Path<String>) -> Result<Json<Value>> {
    net(&app)?.call("POST", "/v1/vm/seen/read", &json!({ "network": network }), 60).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Turn {
    on: bool,
}

pub async fn turn_seen(State(app): State<App>, Path(network): Path<String>, Json(t): Json<Turn>) -> Result<Json<Value>> {
    net(&app)?.call("PUT", "/v1/vm/seen", &json!({ "network": network, "on": t.on }), 15).await.map(Json)
}

pub async fn forget_seen(State(app): State<App>, Path(network): Path<String>) -> Result<Json<Value>> {
    net(&app)?.call("POST", "/v1/vm/seen/forget", &json!({ "network": network }), 60).await.map(Json)
}

/// What was seen of the machines of a wide rule, the narrow ones that are proposed for it, and what those of the draft would have stopped.
pub async fn draft(State(app): State<App>, Path(rule): Path<String>) -> Result<Json<Value>> {
    net(&app)?.call("POST", "/v1/vm/draft/read", &json!({ "rule": rule }), 60).await.map(Json)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Drafted {
    rules: Vec<Value>,
}

/// It changes nothing in what may pass.
pub async fn write_draft(State(app): State<App>, Path(rule): Path<String>, Json(d): Json<Drafted>) -> Result<Json<Value>> {
    net(&app)?.call("PUT", "/v1/vm/draft", &json!({ "rule": rule, "rules": d.rules }), 60).await.map(Json)
}

pub async fn drop_draft(State(app): State<App>, Path(rule): Path<String>) -> Result<Json<Value>> {
    net(&app)?.call("PUT", "/v1/vm/draft", &json!({ "rule": rule, "rules": null }), 60).await.map(Json)
}

pub async fn past(State(app): State<App>) -> Result<Json<Value>> {
    net(&app)?.call("GET", "/v1/vm/past", &Value::Null, 15).await.map(Json)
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
    app.run("change a network between nodes", None, |m| async move {
        // A machine made a moment ago is already a card of its network.
        let _ = m.ports_told().await;
        m.edit_shared(&id, &c.revision, c.change)
    })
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn a_service_that_systemd_skips_is_told() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("oxhive-skipped-{}", crate::auth::random_hex(6).unwrap()));
        let (wants, sbin) = (root.join("etc/systemd/system/multi-user.target.wants"), root.join("usr/sbin"));
        std::fs::create_dir_all(&wants).unwrap();
        std::fs::create_dir_all(&sbin).unwrap();
        // Nobody turned it on: that is another thing to say.
        assert!(!skipped(&root));
        let wanted = "run \"apt update && apt install nftables && systemctl enable --now oxhive-net\" in";
        assert!(absent(&root).contains(wanted), "{}", absent(&root));
        std::os::unix::fs::symlink("/usr/lib/systemd/system/oxhive-net.service", wants.join("oxhive-net.service")).unwrap();
        assert!(skipped(&root) && absent(&root).contains("nftables && systemctl restart oxhive-net\""), "{}", absent(&root));
        std::fs::write(sbin.join("nft"), "").unwrap();
        std::fs::set_permissions(sbin.join("nft"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(skipped(&root));
        std::fs::set_permissions(sbin.join("nft"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!skipped(&root));
        // Without what is there already.
        assert!(absent(&root).contains("run \"systemctl enable --now oxhive-net\" in"), "{}", absent(&root));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Those that the package leaves off on purpose, which its units say, and nobody forgets one that comes later.
    #[test]
    #[cfg(target_os = "linux")]
    fn whoever_finds_a_module_off_is_told_how_to_turn_it_on() {
        let (nobody, limit) = (std::path::Path::new("/none/vm.sock"), Duration::from_secs(1));
        let said = [
            ("box", oxhive_box::client::NOT_RUNNING.to_string()),
            ("folders", oxhive_folders::client::ask::<Value>(nobody, &oxhive_folders::proto::Ask::List {}, limit).unwrap_err().message),
            ("net", absent(std::path::Path::new("/"))),
            ("volumes", oxhive_volumes::client::ask::<Value>(nobody, &oxhive_volumes::proto::Ask::Pools {}, limit).unwrap_err().message),
        ];
        for (name, text) in &said {
            assert!(text.contains(&format!("(oxhive-{name}) is not running on this node")) && text.contains(&format!(" oxhive-{name}\" in a terminal of the node")), "{text}");
        }
        let mut off: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/systemd"))
            .unwrap()
            .map(|f| f.unwrap().path())
            .filter(|f| std::fs::read_to_string(f).unwrap().starts_with("# Not enabled on install"))
            .map(|f| f.file_stem().unwrap().to_str().unwrap().trim_start_matches("oxhive-").to_string())
            .collect();
        off.sort();
        assert_eq!(off, said.map(|(name, _)| name));
    }
}
