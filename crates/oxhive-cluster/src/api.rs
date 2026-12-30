//! Local HTTP API: loopback only, using the token in the `api.token` file.

use crate::memory::{self, Choice};
use crate::model::{COPIES, Code, MAX_RECORD, Rejection};
use crate::node::{Failure, Node, OwnLease};
use crate::third::choose::Wanted;
use crate::third::place::Place;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::path::PathBuf;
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

/// And how the memory of this node was chosen, which only this node knows.
#[derive(Serialize)]
struct Here<T> {
    #[serde(flatten)]
    shared: T,
    memory: Choice,
}

/// `dir` is the folder of this node.
pub fn routes(node: Arc<Node>, token: String, dir: PathBuf) -> Router {
    let look = Arc::new(move |n: &Node| {
        let mut shared = n.shared();
        // They are asked for one by one: this is read every second and a half.
        shared.records.retain(|k, _| !k.starts_with(COPIES));
        memory::latest(&shared.records, shared.status.nodes.iter_mut().map(|n| &mut n.info));
        // If it cannot be read, its registration is what is left.
        Here { shared, memory: memory::read(&dir).map_or(Choice::Before, |(c, _)| c) }
    });
    let again = look.clone();
    let protected = Router::new()
        .route("/v1/cluster", get(move |State(n): App| {
            let Here { shared, memory } = look(&n);
            async move { Json(Here { shared: shared.status, memory }) }
        }))
        .route("/v1/state", get(move |State(n): App| {
            let all = again(&n);
            async move { Json(all) }
        }))
        .route("/v1/records", get(async |State(n): App, Query(q): Query<Which>| Json(n.records(&q.prefix, q.names))))
        // In JSON, quotes take twice as much.
        .route("/v1/records/{key}", put(put_record).layer(DefaultBodyLimit::max(2 * MAX_RECORD + 1024)))
        .route("/v1/nodes/{id}/maintenance", put(maintenance))
        .route("/v1/nodes/{id}/removal", get(async |State(n): App, Path(id): Path<u64>| n.removal(id).await.map(Json)))
        .route("/v1/nodes/{id}", delete(remove))
        .route("/v1/third", get(async |State(n): App| Json(n.offers().await)).put(choose_third).delete(async |State(n): App| n.no_third().await.map(|_| StatusCode::NO_CONTENT)))
        .route("/v1/places", put(places))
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
struct Choose {
    wanted: Wanted,
    by: String,
}

async fn choose_third(State(n): App, Json(c): Json<Choose>) -> Result<StatusCode, Failure> {
    n.choose_third(c.wanted, &c.by).await.map(|_| StatusCode::NO_CONTENT)
}

/// The locations of this node, by its VM manager.
async fn places(State(n): App, Json(all): Json<Vec<Place>>) -> Result<StatusCode, Failure> {
    match n.set_places(all) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(e) => Err(Failure::Rejection(Rejection { code: Code::Conflict, message: format!("the locations could not be written down: {e:#}") })),
    }
}

#[derive(Deserialize)]
struct Which {
    prefix: String,
    /// Without what they say.
    #[serde(default)]
    names: bool,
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
