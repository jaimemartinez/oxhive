//! Routes of remote access, and the loop that keeps `oxhive-net` in step with the users.

use crate::manager::careful::mark;
use crate::api::App;
use crate::audit::note;
use crate::vpn::{COMPANY_DAYS, IDLE_DAYS, RemoteAccess, Wanted, from_hex};
use crate::error::{Error, Result};
use crate::passkeys::At;
use crate::users_api::{Address, Proof, change, me};
use axum::{
    Json, Router,
    extract::{ConnectInfo, Path, State},
    routing::{delete, get, put},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

/// What changes without telling, like the tags of a machine, is looked at this often.
const LOOK: Duration = Duration::from_secs(5);
/// Told again even if it is the same: the module may have lost it.
const AGAIN: Duration = Duration::from_secs(60);

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/account/devices", get(own).post(add))
        .route("/account/devices/{device}", delete(remove))
        .route("/vpn", get(all))
        .route("/vpn/settings", put(settings))
        .route("/vpn/{user}/{device}", delete(cut))
}

/// Machines and containers: they share their numbers.
fn machines(app: &App) -> BTreeMap<u32, String> {
    app.manager.names().into_iter().chain(app.manager.box_names()).collect()
}

async fn tell(app: &App) -> std::result::Result<Value, String> {
    let wanted = || app.auth.let_in(&machines(app).into_keys().collect::<Vec<_>>());
    app.auth.gate().tell(app.manager.net(), wanted).await
}

/// Never ends. Whoever loses something is out as soon as it is written down.
pub async fn keep(app: App) {
    let changed = app.auth.devices_changed();
    let (mut told, mut said): (Option<(Value, Instant)>, _) = (None, String::new());
    loop {
        let want = app.auth.let_in(&machines(&app).into_keys().collect::<Vec<_>>());
        if let Some(want) = want
            && told.as_ref().is_none_or(|(w, at)| *w != want || at.elapsed() > AGAIN)
        {
            let trouble = tell(&app).await.err().unwrap_or_default();
            if !trouble.is_empty() && trouble != said {
                eprintln!("WARNING: remote access is not as it was asked: {trouble}");
            }
            // One that failed is tried again on the next turn.
            told = trouble.is_empty().then(|| (want, Instant::now()));
            said = trouble;
        }
        tokio::select! {
            _ = changed.notified() => {}
            _ = tokio::time::sleep(LOOK) => {}
        }
    }
}

/// How it is now, and why it is not known if it is not.
async fn door(app: &App) -> (Value, Option<String>) {
    let Some(net) = app.manager.net() else { return (Value::Null, Some("The network module is not configured on this node".into())) };
    match net.call("GET", "/v1/vm/door", &Value::Null, 15).await {
        Ok(v) => (v, None),
        Err(e) if e.status.as_u16() == 404 => (Value::Null, Some("The network module of this node is of an earlier version, without remote access".into())),
        Err(e) => (Value::Null, Some(e.message)),
    }
}

/// Adds to each device when it was last there and what went through.
fn seen(devices: &mut [Value], door: &Value) {
    let there: BTreeMap<_, _> = door["devices"].as_array().into_iter().flatten().filter_map(|d| Some((from_hex(d["key"].as_str()?)?, d))).collect();
    for d in devices {
        let s = d["key"].as_str().and_then(|k| there.get(k));
        for f in ["last", "received", "sent"] {
            d[f] = s.map_or(Value::Null, |s| s[f].clone());
        }
        d["in"] = json!(s.is_some());
    }
}

/// The cards that whoever asks reaches in the open networks, and the ranges of those networks.
fn reach(app: &App, door: &Value) -> (Vec<Value>, BTreeMap<String, Vec<String>>) {
    let names = machines(app);
    let mine = app.auth.may_reach(&me().user, &names.keys().copied().collect::<Vec<_>>());
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let id = |c: &Value| c["vm"].as_u64().and_then(|n| u32::try_from(n).ok()).filter(|n| mine.contains(n));
    let cards: Vec<_> = list(&door["cards"]).into_iter().filter_map(|mut c| {
        c["name"] = json!(names.get(&id(&c)?)?);
        Some(c)
    }).collect();
    let open = list(&door["places"]).into_iter().filter(|p| cards.iter().any(|c| c["network"] == p["network"]));
    let ranges = open.filter_map(|p| Some((p["network"].as_str()?.to_owned(), list(&p["cidrs"]).iter().filter_map(|c| c.as_str().map(str::to_owned)).collect()))).collect();
    (cards, ranges)
}

async fn own(State(app): State<App>) -> Json<Value> {
    let user = me().user.clone();
    let mut devices = app.auth.own_devices(&user);
    let s = app.auth.remote_access();
    if !s.on {
        return Json(json!({ "on": false, "devices": devices }));
    }
    let (door, problem) = door(&app).await;
    seen(&mut devices, &door);
    let (machines, networks) = reach(&app, &door);
    Json(json!({
        "on": true, "endpoint": s.endpoint(), "server": door["key"].as_str().and_then(from_hex), "devices": devices, "machines": machines, "networks": networks,
        "problem": problem, "days": if app.auth.by_provider(&user) { COMPANY_DAYS } else { IDLE_DAYS },
    }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NewDevice {
    name: String,
    /// Its public key, in base64. The private one stays on the device.
    key: String,
    /// Not asked of whoever signs in with a company account: they must have signed in within the last 15 minutes.
    #[serde(default)]
    proof: Proof,
}

async fn add(State(app): State<App>, ConnectInfo(addr): Address, At(at): At, Json(b): Json<NewDevice>) -> Result<Json<Value>> {
    let s = app.auth.remote_access();
    if !s.on {
        return Err(Error::conflict("Remote access is off on this node"));
    }
    let (door, problem) = door(&app).await;
    let server = match (door["key"].as_str().and_then(from_hex), problem) {
        (Some(k), None) => k,
        (_, why) => return Err(Error { status: axum::http::StatusCode::SERVICE_UNAVAILABLE, message: why.unwrap_or_else(|| "The network module gave an unexpected reply".into()) }),
    };
    let (_, networks) = reach(&app, &door);
    if networks.is_empty() {
        return Err(Error::conflict("There is no machine that you could reach yet: an administrator has to open its network to remote access"));
    }
    let told = networks.clone();
    let (password, second) = b.proof.split(at);
    let d = change(&app, move |auth, me| Ok(("add a device for remote access".into(), auth.add_device(addr.ip(), me, &password, &second, Wanted { name: &b.name, key: &b.key, networks })?))).await?;
    // Not the key: somebody may have pasted the private one there by mistake, and nothing tells them apart.
    note("address", d.address.to_string());
    let waiting = tell(&app).await.err();
    Ok(Json(json!({ "id": d.id, "address": d.address, "server": server, "endpoint": s.endpoint(), "networks": told, "waiting": waiting })))
}

/// Of whom, to say what was taken away before it is gone.
fn name_of(list: &[Value], id: &str) {
    if let Some(d) = list.iter().find(|d| d["id"] == id) {
        note("name", d["name"].clone());
    }
}

/// It is out at once, or it says why not yet: it is never shown as done before it is.
async fn gone(app: &App, owner: String, id: String) -> Result<Json<Value>> {
    change(app, move |auth, _| Ok(("remove a device from remote access".into(), auth.remove_device(&owner, &id)?))).await?;
    Ok(Json(json!({ "waiting": tell(app).await.err() })))
}

async fn remove(State(app): State<App>, Path(device): Path<String>) -> Result<Json<Value>> {
    let user = me().user.clone();
    name_of(&app.auth.own_devices(&user), &device);
    gone(&app, user, device).await
}

async fn cut(State(app): State<App>, Path((user, device)): Path<(String, String)>) -> Result<Json<Value>> {
    let of: Vec<_> = app.auth.every_device().into_iter().filter(|d| d["user"] == user.as_str()).collect();
    name_of(&of, &device);
    gone(&app, user, device).await
}

async fn all(State(app): State<App>) -> Json<Value> {
    let (door, problem) = door(&app).await;
    let mut devices = app.auth.every_device();
    seen(&mut devices, &door);
    let names = machines(&app);
    let cards: Vec<_> = door["cards"].as_array().into_iter().flatten().map(|c| {
        let mut c = c.clone();
        c["name"] = json!(c["vm"].as_u64().and_then(|n| names.get(&u32::try_from(n).ok()?)));
        c
    }).collect();
    // What the last order said, if it could not be done: until it can, what is here is only wanted.
    let waiting = app.auth.gate().last().and_then(|r| r.err());
    let settings = app.auth.remote_access();
    Json(json!({ "revision": mark(&settings), "settings": settings, "devices": devices, "places": door["places"], "cards": cards, "problems": door["problems"], "problem": problem, "waiting": waiting }))
}

async fn settings(State(app): State<App>, Json(b): Json<RemoteAccess>) -> Result<Json<Value>> {
    change(&app, move |auth, _| Ok(("change the settings of remote access".into(), auth.set_remote_access(b)?))).await?;
    Ok(Json(json!({ "waiting": tell(&app).await.err() })))
}
