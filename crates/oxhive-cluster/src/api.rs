//! Local HTTP API: loopback only, using the token in the `api.token` file.

use crate::model::{Code, MAX_RECORD, Rejection};
use crate::node::{Status, Failure, Node, OwnLease, Shared};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;
use subtle::ConstantTimeEq;

type App = State<Arc<Node>>;

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        let (status, code) = match &self {
            Failure::NoQuorum => (StatusCode::SERVICE_UNAVAILABLE, "no_quorum"),
            Failure::Uncertain => (StatusCode::GATEWAY_TIMEOUT, "uncertain"),
            Failure::Rejection(Rejection { code, .. }) => match code {
                Code::Invalid => (StatusCode::BAD_REQUEST, "invalid"),
                Code::NotFound => (StatusCode::NOT_FOUND, "not_found"),
                Code::Conflict => (StatusCode::CONFLICT, "conflict"),
            },
        };
        (status, Json(json!({ "error": code, "message": self.to_string() }))).into_response()
    }
}

pub fn routes(node: Arc<Node>, token: String) -> Router {
    let protected = Router::new()
        .route("/v1/cluster", get(status))
        .route("/v1/state", get(async |State(n): App| -> Json<Shared> { Json(n.shared()) }))
        // In JSON, quotes take twice as much.
        .route("/v1/records/{key}", put(put_record).layer(DefaultBodyLimit::max(2 * MAX_RECORD + 1024)))
        .route("/v1/nodes/{id}/maintenance", put(maintenance))
        .route("/v1/nodes/{id}/removal", get(async |State(n): App, Path(id): Path<u64>| n.removal(id).await.map(Json)))
        .route("/v1/nodes/{id}", delete(remove))
        .route("/v1/leases", put(renew_all).layer(DefaultBodyLimit::max(512 * 1024)))
        .route("/v1/leases/{vm}", post(acquire).put(renew).delete(release))
        .route("/v1/rise", post(async |State(n): App, Json(r): Json<Rise>| n.rise(r.above).await.map(|_| StatusCode::NO_CONTENT)))
        .route("/v1/invites", post(create_invite))
        .fallback(async || StatusCode::NOT_FOUND)
        .layer(DefaultBodyLimit::max(16 * 1024))
        .layer(from_fn_with_state(Arc::<str>::from(token), require_token));
    Router::new().route("/healthz", get(async || "ok")).merge(protected).with_state(node)
}

/// While the node opens its database, which on a busy drive takes long: alive, and nothing more.
pub fn starting() -> Router {
    let body = || Json(json!({ "error": "starting", "message": "the node is starting" }));
    Router::new().route("/healthz", get(async || "ok")).fallback(async move || (StatusCode::SERVICE_UNAVAILABLE, body()))
}

async fn require_token(State(token): State<Arc<str>>, r: Request, next: Next) -> Response {
    let given = r.headers().get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    if token.is_empty() || !given.is_some_and(|d| bool::from(d.ct_eq(token.as_bytes()))) {
        let body = json!({ "error": "unauthorized", "message": "missing or wrong token (see api.token)" });
        return (StatusCode::UNAUTHORIZED, Json(body)).into_response();
    }
    next.run(r).await
}

async fn status(State(n): App) -> Json<Status> {
    Json(n.status())
}

#[derive(Deserialize)]
struct Maintenance {
    active: bool,
}

async fn maintenance(State(n): App, Path(id): Path<u64>, Json(m): Json<Maintenance>) -> Result<StatusCode, Failure> {
    n.set_maintenance(id, m.active).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Remove {
    /// Who, for the ones that ask later why it is not there.
    by: String,
}

async fn remove(State(n): App, Path(id): Path<u64>, Json(r): Json<Remove>) -> Result<StatusCode, Failure> {
    n.remove(id, &r.by).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PutRecord {
    /// Without a value, it is deleted.
    value: Option<String>,
    expect: u64,
}

async fn put_record(State(n): App, Path(key): Path<String>, Json(r): Json<PutRecord>) -> Result<Json<Value>, Failure> {
    let version = n.put_record(&key, r.value, r.expect).await?;
    Ok(Json(json!({ "version": version })))
}

#[derive(Deserialize)]
struct Rise {
    above: u64,
}

#[derive(Deserialize)]
struct Acquire {
    duration_ms: u64,
}

async fn acquire(State(n): App, Path(vm): Path<String>, Json(p): Json<Acquire>) -> Result<Json<OwnLease>, Failure> {
    n.acquire(&vm, Duration::from_millis(p.duration_ms)).await.map(Json)
}

#[derive(Deserialize)]
struct Epoch {
    epoch: u64,
}

async fn renew(State(n): App, Path(vm): Path<String>, Json(e): Json<Epoch>) -> Result<Json<OwnLease>, Failure> {
    n.renew(&vm, e.epoch).await.map(Json)
}

/// Epoch of each lease. Each one is answered as if it had been asked alone.
async fn renew_all(State(n): App, Json(leases): Json<BTreeMap<String, u64>>) -> Json<BTreeMap<String, Value>> {
    let names: Vec<String> = leases.keys().cloned().collect();
    let said = |r: Result<OwnLease, Failure>| match r {
        Ok(l) => json!(l),
        Err(e) => json!({ "refused": matches!(e, Failure::Rejection(_)), "message": e.to_string() }),
    };
    let all = n.renew_all(leases.into_iter().collect()).await.into_iter().map(said);
    Json(names.into_iter().zip(all).collect())
}

async fn release(State(n): App, Path(vm): Path<String>, Query(e): Query<Epoch>) -> Result<StatusCode, Failure> {
    n.release(&vm, e.epoch).await.map(|_| StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct CreateInvite {
    minutes: u64,
}

async fn create_invite(State(n): App, Json(i): Json<CreateInvite>) -> Result<Json<Value>, Failure> {
    let minutes = i.minutes.clamp(1, 60);
    let inv = n.create_invite(Duration::from_secs(minutes * 60))?;
    Ok(Json(json!({ "invite": inv.text(), "minutes": minutes })))
}
