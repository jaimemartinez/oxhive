//! Local HTTP API. Everything except `/healthz` needs the token of this module.

use crate::clock;
use crate::core::{Core, Place, Status};
use crate::driver::Failure;
use crate::model::{Accepted, Wanted};
use crate::plan::Plan;
use crate::runner::{Ha, unix};
use crate::shared::Say;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;

type App = State<Arc<Ha>>;

pub struct Error(StatusCode, String);

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "message": self.1 }))).into_response()
    }
}

fn conflict(message: String) -> Error {
    Error(StatusCode::CONFLICT, message)
}

pub fn router(ha: Arc<Ha>, token: &str) -> Router {
    let protected = Router::new()
        .route("/readyz", get(ready))
        .route("/v1/ha", get(status))
        .route("/v1/machines/{id}", put(protect).delete(unprotect))
        .route("/v1/machines/{id}/wanted", put(want))
        .route("/v1/machines/{id}/places", post(places))
        .route("/v1/machines/{id}/move", post(move_to).delete(stay_here))
        .route("/v1/machines/{id}/start-elsewhere", post(start_elsewhere))
        .route("/v1/maintenance/plan", post(plan))
        .route("/v1/maintenance", post(start))
        .route("/v1/maintenance/{node}", delete(end))
        .route("/v1/maintenance/{node}/restart", post(restart))
        .fallback(async || StatusCode::NOT_FOUND)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(from_fn_with_state(Arc::<str>::from(token), require_token));
    Router::new().route("/healthz", get(async || "ok")).merge(protected).with_state(ha)
}

async fn require_token(State(token): State<Arc<str>>, r: Request, next: Next) -> Response {
    let given = r.headers().get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    if token.is_empty() || !given.is_some_and(|g| bool::from(g.ct_eq(token.as_bytes()))) {
        return Error(StatusCode::UNAUTHORIZED, "missing or wrong token (see api.token)".into()).into_response();
    }
    next.run(r).await
}

async fn status(State(h): App) -> Json<Status> {
    let mut s = h.core().status(clock::now());
    let past = h.past.lock().unwrap_or_else(|e| e.into_inner());
    for m in &mut s.machines {
        m.stopped = past.last(&m.record.identity, unix());
    }
    Json(s)
}

async fn ready(State(h): App) -> Response {
    let problems = h.core().problems(clock::now());
    let status = if problems.is_empty() { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (status, Json(json!({ "problems": problems }))).into_response()
}

/// What is known was asked up to a second ago, and somebody may have just started the machine: before saying no, it is
/// looked at again.
async fn sure<T>(h: &Ha, request: impl Fn(&mut Core) -> Result<T, String>) -> Result<T, Error> {
    let begun = clock::now();
    loop {
        let (said, fresh) = {
            let mut core = h.core();
            (request(&mut core), core.look_again(begun))
        };
        match said {
            Err(_) if !fresh && clock::now() < begun + 3_000 => tokio::time::sleep(Duration::from_millis(50)).await,
            said => return said.map_err(conflict),
        }
    }
}

/// The decisions change the same records all the time: if one of them went first, the request is
/// thought over again with what there is now.
async fn send(h: &Ha, request: impl Fn(&Core) -> Result<Say, String>) -> Result<StatusCode, Error> {
    let mut tries = 5;
    loop {
        let say = sure(h, |c| request(c)).await?;
        tries -= 1;
        match h.write(say).await {
            Ok(()) => return Ok(StatusCode::NO_CONTENT),
            Err(Failure::Refused(e)) if tries > 0 && e.contains("has changed") => tokio::time::sleep(Duration::from_millis(1_200)).await,
            Err(Failure::Refused(e)) => return Err(conflict(e)),
            Err(Failure::Unknown(e)) => {
                return Err(Error(StatusCode::GATEWAY_TIMEOUT, format!("it is not known whether it was done: {e}")));
            }
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Protect {
    #[serde(default)]
    order: u32,
}

/// Of a machine of this node; if it is already protected, only its order changes.
async fn protect(State(h): App, Path(id): Path<u32>, Json(p): Json<Protect>) -> Result<StatusCode, Error> {
    send(&h, |c| if c.is_protected(id) { c.reorder(id, p.order) } else { c.protect(id, p.order, clock::now()) }).await
}

async fn unprotect(State(h): App, Path(id): Path<u32>) -> Result<StatusCode, Error> {
    send(&h, |c| c.unprotect_request(id)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Want {
    running: bool,
}

async fn want(State(h): App, Path(id): Path<u32>, Json(w): Json<Want>) -> Result<StatusCode, Error> {
    send(&h, |c| c.want(id, if w.running { Wanted::Running } else { Wanted::Stopped })).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Move {
    to: u64,
    #[serde(default)]
    restart: bool,
    #[serde(default)]
    accept_power_cut: bool,
    /// Who asks.
    by: String,
}

/// Of any machine: its node does it. How it goes is in the status, as the `wish` of the machine.
async fn move_to(State(h): App, Path(id): Path<u32>, Json(m): Json<Move>) -> Result<StatusCode, Error> {
    let yes = Accepted { stops: m.restart, cut: m.accept_power_cut.then_some(id).into_iter().collect(), ..Default::default() };
    send(&h, |c| c.move_to(id, m.to, &yes, &m.by, clock::now())).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stay {
    /// Who asks.
    by: String,
}

/// Its move has not begun, and it is not wanted any more.
async fn stay_here(State(h): App, Path(id): Path<u32>, Json(s): Json<Stay>) -> Result<StatusCode, Error> {
    send(&h, |c| c.stay_here(id, &s.by)).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Gone {
    /// The node on which it no longer runs, as the person has seen it.
    node: u64,
    /// Who says so.
    by: String,
}

async fn start_elsewhere(State(h): App, Path(id): Path<u32>, Json(g): Json<Gone>) -> Result<StatusCode, Error> {
    send(&h, |c| c.start_elsewhere(id, g.node, &g.by, clock::now())).await
}

/// Where a protected machine of this node could be moved. It changes nothing.
async fn places(State(h): App, Path(id): Path<u32>) -> Result<Json<Vec<Place>>, Error> {
    let mut last = None;
    for _ in 0..100 {
        let places = sure(&h, |c| {
            c.want_places(id, clock::now());
            c.places(id, clock::now())
        });
        match places.await? {
            Some(p) if p.iter().all(|p| !p.late) => return Ok(Json(p)),
            p => last = p.or(last),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if let Some(p) = last {
        return Ok(Json(p));
    }
    Err(Error(StatusCode::SERVICE_UNAVAILABLE, "the VM manager has not answered whether it can be moved".into()))
}

#[derive(Deserialize)]
struct Leaving {
    /// For a node that is not coming back.
    #[serde(default)]
    leave: bool,
}

/// Of this node: only it can ask its VM manager.
async fn plan(State(h): App, Query(q): Query<Leaving>) -> Result<Json<Plan>, Error> {
    let mut last = None;
    for _ in 0..100 {
        let plan = {
            let mut core = h.core();
            core.want_plan(clock::now());
            core.plan_for(clock::now(), q.leave)
        };
        // What is not known yet is waited for a while.
        match plan {
            Some(p) if p.undecided.is_empty() => return Ok(Json(p)),
            p => last = p.or(last),
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    if let Some(p) = last {
        return Ok(Json(p));
    }
    Err(Error(StatusCode::SERVICE_UNAVAILABLE, "the VM manager has not answered everything the plan needs".into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    /// The `id` of the plan that the person has seen.
    plan: String,
    #[serde(default)]
    accept_risk: bool,
    /// Of the machines in `stops`: that they are shut down.
    #[serde(default)]
    accept_stops: bool,
    /// Those whose power is cut if they do not shut down in time. The others go on running then.
    #[serde(default)]
    accept_power_cut: BTreeSet<u32>,
    #[serde(default)]
    leave: BTreeSet<u32>,
    #[serde(default)]
    stop: BTreeSet<u32>,
    /// Who asks that the node leaves the cluster for ever once it is empty.
    #[serde(default)]
    leaves_for: Option<String>,
}

async fn start(State(h): App, Json(s): Json<Start>) -> Result<StatusCode, Error> {
    let yes = Accepted { risk: s.accept_risk, stops: s.accept_stops, cut: s.accept_power_cut, leave: s.leave, stop: s.stop };
    send(&h, |c| c.start_emptying(&s.plan, &yes, s.leaves_for.clone(), clock::now())).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    machine: u32,
    #[serde(default)]
    accept_power_cut: bool,
}

async fn restart(State(h): App, Path(node): Path<u64>, Json(r): Json<Restart>) -> Result<StatusCode, Error> {
    send(&h, |c| c.accept_restart(node, r.machine, r.accept_power_cut)).await
}

async fn end(State(h): App, Path(node): Path<u64>) -> Result<StatusCode, Error> {
    send(&h, |c| c.stop_maintenance(node)).await
}
