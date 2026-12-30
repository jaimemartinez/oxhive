//! Both ends of the conversation with `oxhive-ha`: the orders that it gives about the protected
//! machines, and the bridge that takes its state to the browser. As with `oxhive-watch`, the
//! secret is its own token, which it leaves in the data folder and never reaches the browser.

use crate::api::{Accepted, App};
use crate::audit::{Actor, Doing};
use crate::error::{Error, Result};
use crate::access::{Permission::VmPower, What};
use crate::guard;
use crate::manager::door;
use crate::modules::{call, outcome};
use crate::users_api::me;
use anyhow::Context;
use axum::{
    Json, Router,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State},
    http::{StatusCode, header},
    middleware::{Next, from_fn_with_state},
    response::{IntoResponse, Response},
    routing::{delete, get, post, put},
};
use oxhive_placement::promise::Given;
use serde::Deserialize;
use serde_json::{Value, json};
use std::net::SocketAddr;
use std::time::Duration;
use subtle::ConstantTimeEq;

fn read(app: &App, file: &str) -> anyhow::Result<String> {
    let path = app.manager.data.join("ha").join(file);
    Ok(std::fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?.trim().into())
}

// ---- What it asks ----

#[derive(Deserialize)]
struct Look {
    /// The memory with which this node is in the cluster.
    given_mib: Option<u64>,
    #[serde(default)]
    chosen: bool,
}

/// Outside the sessions of the interface: no user, whoever they are, can give these orders.
pub fn feed(app: &App) -> Router<App> {
    Router::new()
        .route("/ha/machines", get(async |State(a): State<App>, Query(q): Query<Look>| Json(a.manager.ha_look(q.given_mib.map(|mib| Given { mib, chosen: q.chosen })))))
        .route("/ha/machines/{id}/{what}", post(order))
        .layer(DefaultBodyLimit::max(16 * 1024))
        .route_layer(from_fn_with_state(app.clone(), only_ha))
}

/// Errors as its contract wants them: below 500, that nothing was done and nothing will be.
struct No(StatusCode, String);

impl IntoResponse for No {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "message": self.1 }))).into_response()
    }
}

impl From<Error> for No {
    fn from(e: Error) -> Self {
        Self(e.status, e.message)
    }
}

async fn only_ha(State(app): State<App>, ConnectInfo(from): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let h = req.headers();
    // A browser or a proxy always leaves one of these.
    let relayed = [header::ORIGIN, header::COOKIE, header::FORWARDED].iter().any(|n| h.contains_key(n)) || ["x-forwarded-for", "sec-fetch-site"].iter().any(|n| h.contains_key(*n));
    if relayed || !from.ip().to_canonical().is_loopback() {
        return No(StatusCode::NOT_FOUND, "Unknown route".into()).into_response();
    }
    let given = h.get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    let token = read(&app, "api.token").unwrap_or_default();
    if token.is_empty() || !given.is_some_and(|g| bool::from(g.ct_eq(token.as_bytes()))) {
        return No(StatusCode::UNAUTHORIZED, "Missing or wrong token".into()).into_response();
    }
    if !app.manager.ha_ready() {
        // Not a refusal: the machines that were running are still being looked at.
        return No(StatusCode::SERVICE_UNAVAILABLE, "The VM manager is starting".into()).into_response();
    }
    next.run(req).await
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct HaOrder {
    identity: String,
    epoch: Option<u64>,
    until: Option<u64>,
    to: Option<HaNode>,
    /// Which cluster asks, and how far its log goes.
    log: Option<String>,
    applied: u64,
    /// For the list of tasks.
    why: String,
}

#[derive(Deserialize)]
struct HaNode {
    id: u64,
    name: String,
}

async fn order(State(app): State<App>, Path((id, what)): Path<(u32, String)>, Json(o): Json<HaOrder>) -> std::result::Result<Json<Value>, No> {
    // Whoever asked may hang up, and what is halfway has to end.
    let done = tokio::spawn(Doing::new(Actor::Ha, None, None).run(async move { obey(app, id, what, o).await })).await;
    done.unwrap_or_else(|_| Err(No(StatusCode::INTERNAL_SERVER_ERROR, "it failed halfway".into()))).map(Json)
}

async fn obey(app: App, id: u32, what: String, o: HaOrder) -> std::result::Result<Value, No> {
    let m = &app.manager;
    if let Some(log) = &o.log {
        m.ha_is_of(log, o.applied);
    }
    let missing = || No(StatusCode::UNPROCESSABLE_ENTITY, "Something is missing in the order".into());
    let epoch = o.epoch.ok_or_else(missing);
    let whose = Some(o.identity.as_str()).filter(|i| !i.is_empty());
    match what.as_str() {
        "can-start" => return Ok(m.ha_can_start(id, &o.identity).await),
        "can-move" => return Ok(m.ha_can_move(id, &o.to.ok_or_else(missing)?.name).await),
        "start" => {
            let (epoch, until) = (epoch?, o.until.ok_or_else(missing)?);
            let (tx, rx) = tokio::sync::oneshot::channel();
            let (said, heard) = tokio::sync::oneshot::channel();
            let manager = m.clone();
            app.tasks.spawn("start by high availability", Some(id), "oxhive", async move {
                let r = manager.ha_begin(id, &o.identity, epoch, until, Some(said)).await;
                let _ = tx.send(r.as_ref().map(|_| ()).map_err(|e| No(e.status, e.message.clone())));
                match r {
                    Ok(brought) => Ok(manager.tell_brought(id, brought).await),
                    Err(e) => Err(e),
                }
            });
            tokio::select! {
                biased;
                r = rx => r.map_err(|_| No(StatusCode::INTERNAL_SERVER_ERROR, "it failed halfway".into()))??,
                Ok(()) = heard => return Ok(json!({ "starting": true })),
            }
        }
        "extend" => m.ha_extend(id, whose, epoch?, o.until.ok_or_else(missing)?).await?,
        "mark" => m.ha_mark(id, whose, epoch?).await?,
        "shutdown" => {
            m.ha_shutdown(id, whose).await?;
            app.tasks.spawn("shut down by high availability", Some(id), "oxhive", async { Ok::<_, Error>(()) });
        }
        "stop" => {
            if m.ha_stop(id, whose, epoch?).await? {
                let why = Some(o.why.trim()).filter(|w| !w.is_empty()).map(|w| format!("Because {}", w.chars().filter(|c| !c.is_control()).take(300).collect::<String>()));
                app.tasks.spawn("stop by high availability", Some(id), "oxhive", async move { Ok::<_, Error>(why) });
            }
        }
        "hold" => {
            m.ha_hold(id, whose).await?;
            app.tasks.spawn("pause a second copy by high availability", Some(id), "oxhive", async { Ok::<_, Error>(()) });
        }
        "free" => {
            if let Err(e) = m.ha_free(id, whose, epoch?).await {
                // Whoever asked for the move may be looking at the list of tasks, or have asked from another page.
                if o.to.is_some() && e.message == crate::manager::NOT_LET_GO {
                    let why = Error { status: e.status, message: e.message.clone() };
                    app.tasks.spawn("move by high availability", Some(id), "oxhive", async move { Err::<(), _>(why) });
                }
                return Err(e.into());
            }
        }
        "migrate" => {
            let to = o.to.ok_or_else(missing)?;
            m.ha_migrate(&app.tasks, id, whose, to.id, &to.name).await?;
        }
        _ => return Err(No(StatusCode::NOT_FOUND, "Unknown order".into())),
    }
    Ok(json!({}))
}

// ---- The bridge to the browser ----

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/ha", get(status))
        .route("/ha/machines/{id}", put(protect).delete(unprotect))
        .route("/ha/machines/{id}/places", post(places))
        .route("/ha/machines/{id}/move", post(move_to).delete(stay_here))
        .route("/ha/machines/{id}/start-elsewhere", post(start_elsewhere))
        .route("/ha/plan", post(plan))
        .route("/ha/maintenance", post(maintain))
        .route("/ha/maintenance/{node}", delete(async |State(a): State<App>, Path(node): Path<u64>| {
            ask(&a, "DELETE", &format!("/v1/maintenance/{node}"), None).await.map(|_| StatusCode::NO_CONTENT)
        }))
        .route("/ha/maintenance/{node}/restart", post(restart))
}

fn access(app: &App) -> Option<anyhow::Result<(SocketAddr, String)>> {
    let addr = read(app, "api.addr").ok()?;
    Some((|| {
        let token = read(app, "api.token")?;
        anyhow::ensure!(token.bytes().all(|b| b.is_ascii_graphic()), "the token of high availability is damaged");
        Ok((addr.parse().context("the address of high availability is damaged")?, token))
    })())
}

/// Whether this node is in maintenance, or being emptied for it. If neither the cluster nor high
/// availability answers, nobody can have asked for it now.
pub(crate) async fn emptying(app: &App) -> bool {
    let cluster = app.modules.cluster().await;
    let me = &cluster["data"]["id"];
    if !me.is_null() && cluster["data"]["nodes"].as_array().is_some_and(|l| l.iter().any(|n| n["id"] == *me && n["maintenance"] == true)) {
        return true;
    }
    let ha = state(app).await;
    let d = &ha["data"];
    d["node"].as_u64().is_some_and(|id| !d["maintenance"][id.to_string()].is_null())
}

pub async fn state(app: &App) -> Value {
    match access(app) {
        None => json!({ "state": "absent" }),
        Some(Err(e)) => json!({ "state": "error", "message": format!("{e:#}") }),
        Some(Ok((addr, token))) => outcome(call(addr, "GET", "/v1/ha", &token, "", Duration::from_secs(2)).await),
    }
}

async fn status(State(app): State<App>) -> Json<Value> {
    let (ha, here) = tokio::join!(state(&app), app.manager.sharing());
    let missing = if guard::available() { Value::Null } else { json!(guard::MISSING) };
    let containers: Vec<_> = app.manager.running_boxes().into_iter().map(|(id, name)| json!({ "id": id, "name": name })).collect();
    Json(json!({ "ha": ha, "here": here, "missing": missing, "containers": containers }))
}

/// `oxhive-ha` only knows of machines. Containers do not move, so whoever empties a node has to know
/// which ones it leaves there, and accept it.
async fn plan(State(app): State<App>) -> Result<Json<Value>> {
    let mut v = ask(&app, "POST", "/v1/maintenance/plan", None).await?;
    // Fresh, and if the module does not answer, those that were known.
    let _ = app.manager.look_at_boxes().await;
    let stay = app.manager.running_boxes();
    if !stay.is_empty() {
        let names = stay.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ");
        let text = if stay.len() == 1 {
            format!("The container {names} cannot move to another node. It goes on running here, and it stops when this node is switched off")
        } else {
            format!("These containers cannot move to another node: {names}. They go on running here, and they stop when this node is switched off")
        };
        match v["risks"].as_array_mut() {
            Some(l) => l.push(json!(text)),
            None => v["risks"] = json!([text]),
        }
        v["id"] = json!(format!("{}{}", v["id"].as_str().unwrap_or_default(), staying(&stay)));
    }
    let (less, left) = what_is_lost(&app, &v).await;
    // Apart too, for whoever updates several nodes.
    v["people"] = json!(left);
    if let Some(l) = v["warnings"].as_array_mut() {
        l.extend(left.into_iter().chain(less).map(Value::from));
    }
    Ok(Json(v))
}

/// Which machines of a plan would have fewer backups or snapshots where they go, and who would lose them. `oxhive-ha`
/// does not know of that, and it prevents nothing.
pub(crate) async fn what_is_lost(app: &App, plan: &Value) -> (Vec<String>, Vec<String>) {
    let steps: Vec<(u32, u64)> = plan["steps"].as_array().into_iter().flatten().filter_map(|s| Some((u32::try_from(s["id"].as_u64()?).ok()?, s["to"].as_u64()?))).collect();
    if steps.is_empty() {
        return Default::default();
    }
    let Ok(ha) = ask(app, "GET", "/v1/ha", None).await else { return Default::default() };
    let names = crate::balance::may_name(&me());
    let name = |id: u64| ha["nodes"].as_array().into_iter().flatten().find(|n| n["id"] == id).and_then(|n| n["name"].as_str()).map(String::from);
    let look = steps.into_iter().filter_map(|(id, to)| Some((id, name(to)?))).map(|(id, to)| async move {
        let limit = Duration::from_secs(10);
        tokio::join!(tokio::time::timeout(limit, app.manager.rules_there(id, &to)), who_loses(app, id, &to, names))
    });
    let (less, left): (Vec<_>, Vec<_>) = futures_util::future::join_all(look).await.into_iter().map(|(l, p)| (l.unwrap_or_default(), p)).unzip();
    (less.concat(), left.into_iter().flatten().collect())
}

async fn who_loses(app: &App, id: u32, to: &str, names: bool) -> Option<String> {
    let said = tokio::time::timeout(Duration::from_secs(10), app.manager.left_there(id, to, names)).await;
    said.unwrap_or_else(|_| Some(format!("Machine {id}: it is not known who would lose it on {to}, which does not answer in time")))
}

/// Goes at the end of the identifier of a plan, which is only good while they are the same.
fn staying(l: &[(u32, String)]) -> String {
    if l.is_empty() { String::new() } else { format!("~{}", l.iter().map(|(id, _)| id.to_string()).collect::<Vec<_>>().join(",")) }
}

pub(crate) async fn ask(app: &App, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
    let gone = || Error::conflict("High availability is not running on this node, or does not answer");
    let (addr, token) = access(app).ok_or_else(gone)??;
    let body = body.map(|b| b.to_string()).unwrap_or_default();
    // It writes in the cluster, and thinks it over if something changes meanwhile.
    let (status, reply) = call(addr, method, path, &token, &body, Duration::from_secs(40)).await.map_err(|_| gone())?;
    let v: Value = serde_json::from_slice(&reply).unwrap_or_default();
    if (200..300).contains(&status) {
        return Ok(v);
    }
    // A 401 would look like an expired browser session.
    let status = StatusCode::from_u16(status).ok().filter(|s| *s != StatusCode::UNAUTHORIZED).unwrap_or(StatusCode::BAD_GATEWAY);
    Err(Error { status, message: v["message"].as_str().unwrap_or("High availability refused it").into() })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Protect {
    /// Those with lower numbers start first.
    #[serde(default)]
    order: u32,
}

async fn protect(State(app): State<App>, Path(id): Path<u32>, Json(p): Json<Protect>) -> Result<StatusCode> {
    if !guard::available() {
        return Err(Error::conflict(guard::MISSING));
    }
    ask(&app, "PUT", &format!("/v1/machines/{id}"), Some(json!({ "order": p.order }))).await.map(|_| StatusCode::NO_CONTENT)
}

async fn unprotect(State(app): State<App>, Path(id): Path<u32>) -> Result<StatusCode> {
    ask(&app, "DELETE", &format!("/v1/machines/{id}"), None).await.map(|_| StatusCode::NO_CONTENT)
}

async fn places(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    let mut v = ask(&app, "POST", &format!("/v1/machines/{id}/places"), None).await?;
    let names = crate::balance::may_name(&me());
    let all: Vec<_> = v.as_array().into_iter().flatten().map(|p| p["name"].as_str().unwrap_or_default().to_string()).collect();
    let left = futures_util::future::join_all(all.iter().map(|to| who_loses(&app, id, to, names))).await;
    for (p, people) in v.as_array_mut().into_iter().flatten().zip(left) {
        p["people"] = json!(people);
    }
    Ok(Json(v))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MoveProtected {
    /// The number of a node of the cluster.
    to: u64,
    /// If it cannot move while it runs, shut it down and start it there. It also takes the permission to start and stop the machine.
    #[serde(default)]
    restart: bool,
    /// With `restart`: if it has not shut down after 90 s, cut its power. Without it, it goes on running where it is.
    #[serde(default)]
    accept_power_cut: bool,
}

async fn move_to(State(app): State<App>, Path(id): Path<u32>, Json(m): Json<MoveProtected>) -> Result<StatusCode> {
    if m.restart {
        door::also_or(VmPower, What::Machine(id), "You can move it without restarting it")?;
    }
    let by = crate::users_api::me().user.clone();
    ask(&app, "POST", &format!("/v1/machines/{id}/move"), Some(json!({ "to": m.to, "restart": m.restart, "accept_power_cut": m.accept_power_cut, "by": by }))).await.map(|_| StatusCode::NO_CONTENT)
}

async fn stay_here(State(app): State<App>, Path(id): Path<u32>) -> Result<StatusCode> {
    let by = crate::users_api::me().user.clone();
    ask(&app, "DELETE", &format!("/v1/machines/{id}/move"), Some(json!({ "by": by }))).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartElsewhere {
    /// The number in `left_on`: the node on which it no longer runs.
    node: u64,
    /// It has to be `true`: that node is off, or the machine was stopped there, and it is not going to run there again. If it still runs, two copies write on the same disk and damage it.
    #[serde(default)]
    it_is_off_there: bool,
}

async fn start_elsewhere(State(app): State<App>, Path(id): Path<u32>, Json(s): Json<StartElsewhere>) -> Result<StatusCode> {
    door::also(VmPower, What::Machine(id))?;
    if !s.it_is_off_there {
        return Err(Error::conflict("If it still runs there, two copies would write on the same disk and damage it: confirm first that it is off there"));
    }
    let by = crate::users_api::me().user.clone();
    ask(&app, "POST", &format!("/v1/machines/{id}/start-elsewhere"), Some(json!({ "node": s.node, "by": by }))).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Maintain {
    /// The `id` of the plan that was shown.
    plan: String,
    /// Needed if the plan has risks.
    #[serde(default)]
    accept_risk: bool,
    /// Needed if the plan shuts machines down, which are those in its `stops`. This, `stop` and `accept_power_cut` also take the permission to start and stop machines.
    #[serde(default)]
    accept_stops: bool,
    /// The numbers of those whose power is cut if they have not shut down after 90 s. The others go on running then, and the maintenance waits and says which one it is.
    #[serde(default)]
    accept_power_cut: Vec<u32>,
    /// The numbers of those in `undecided` or `stops` that go on running here. The node is not ready to be switched off meanwhile.
    #[serde(default)]
    leave: Vec<u32>,
    /// The numbers of those in `undecided` that are shut down and started on another node, although it is not known whether they could be moved running.
    #[serde(default)]
    stop: Vec<u32>,
}

async fn maintain(State(app): State<App>, Json(m): Json<Maintain>) -> Result<StatusCode> {
    if m.accept_stops || !m.stop.is_empty() || !m.accept_power_cut.is_empty() {
        door::also_or(VmPower, What::Node, "You can begin a maintenance that shuts no machine down")?;
    }
    let _ = app.manager.look_at_boxes().await;
    let stay = app.manager.running_boxes();
    let plan = m.plan.split('~').next().unwrap_or_default();
    if m.plan[plan.len()..] != staying(&stay) {
        return Err(Error::conflict("The containers that run on this node have changed since that plan was made: look at it again"));
    }
    if !stay.is_empty() && !m.accept_risk {
        return Err(Error::conflict("Some containers stay on this node and stop with it: accept it to go on"));
    }
    ask(&app, "POST", "/v1/maintenance", Some(json!({ "plan": plan, "accept_risk": m.accept_risk, "accept_stops": m.accept_stops, "accept_power_cut": m.accept_power_cut, "leave": m.leave, "stop": m.stop }))).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    /// The number of the machine that waits.
    machine: u32,
    /// Cut its power if it has not shut down after 90 s. Needed for one that was already asked to and does not do it.
    #[serde(default)]
    accept_power_cut: bool,
}

async fn restart(State(app): State<App>, Path(node): Path<u64>, Json(r): Json<Restart>) -> Result<StatusCode> {
    door::also(VmPower, What::Machine(r.machine))?;
    ask(&app, "POST", &format!("/v1/maintenance/{node}/restart"), Some(json!({ "machine": r.machine, "accept_power_cut": r.accept_power_cut }))).await.map(|_| StatusCode::NO_CONTENT)
}

/// The button of a protected machine: it starts wherever it can, which may not be here.
pub fn start(app: &App, id: u32) -> Accepted {
    let a = app.clone();
    app.run("start", Some(id), async move |_| {
        ask(&a, "PUT", &format!("/v1/machines/{id}/wanted"), Some(json!({ "running": true }))).await?;
        Ok("High availability will start it on one of its nodes".to_string())
    })
}

/// The button of one that was paused because another node had it too.
pub fn resume_held(app: &App, id: u32) -> Accepted {
    let a = app.clone();
    app.run("resume", Some(id), async move |m| {
        let ha = state(&a).await;
        if ha["state"] != "absent" {
            let list = ha["data"]["machines"].as_array().filter(|_| ha["state"] == "ok").ok_or_else(|| Error::conflict("High availability does not answer, so it is not known whether another node has this machine"))?;
            if list.iter().any(|v| v["id"] == id) {
                return Err(Error::conflict("High availability still protects this machine, and starts it on another node. Stop this one by force or, if this is the good one, take its protection away first"));
            }
        }
        m.let_held_go_on(id).await
    })
}
