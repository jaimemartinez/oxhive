//! Local HTTP API. Everything except `/healthz` needs the token of this module.

use crate::clock;
use crate::core::{Core, Status};
use crate::driver::Failure;
use crate::model::Wanted;
use crate::plan::Plan;
use crate::runner::Ha;
use crate::shared::Say;
use axum::extract::{DefaultBodyLimit, Path, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;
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
        .route("/v1/ha", get(async |State(h): App| -> Json<Status> { Json(h.core().status(clock::now())) }))
        .route("/v1/machines/{id}", put(protect).delete(unprotect))
        .route("/v1/machines/{id}/wanted", put(want))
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

async fn ready(State(h): App) -> Response {
    let problems = h.core().problems(clock::now());
    let status = if problems.is_empty() { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
    (status, Json(json!({ "problems": problems }))).into_response()
}

/// The decisions change the same records all the time: if one of them went first, the request is
/// thought over again with what there is now.
async fn send(h: &Ha, request: impl Fn(&Core) -> Result<Say, String>) -> Result<StatusCode, Error> {
    let mut tries = 5;
    loop {
        let say = request(&h.core()).map_err(conflict)?;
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

/// Of this node: only it can ask its VM manager.
async fn plan(State(h): App) -> Result<Json<Plan>, Error> {
    for _ in 0..100 {
        let plan = {
            let mut core = h.core();
            core.want_plan(clock::now());
            core.plan(clock::now())
        };
        if let Some(p) = plan {
            return Ok(Json(p));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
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
}

async fn start(State(h): App, Json(s): Json<Start>) -> Result<StatusCode, Error> {
    send(&h, |c| c.start_maintenance(&s.plan, s.accept_risk, clock::now())).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Restart {
    machine: u32,
}

async fn restart(State(h): App, Path(node): Path<u64>, Json(r): Json<Restart>) -> Result<StatusCode, Error> {
    send(&h, |c| c.accept_restart(node, r.machine)).await
}

async fn end(State(h): App, Path(node): Path<u64>) -> Result<StatusCode, Error> {
    send(&h, |c| c.stop_maintenance(node)).await
}
