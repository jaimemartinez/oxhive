//! HTTP API, only on this machine and with a token: `oxhive-vm` decides who may ask what.

use crate::service::{Refusal, Service};
use axum::extract::{DefaultBodyLimit, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use oxhive_placement::rules::Rule;
use serde::Deserialize;
use serde_json::json;
use std::sync::Arc;
use subtle::ConstantTimeEq;

type App = State<Arc<Service>>;

async fn require_token(State(token): State<Arc<str>>, r: Request, next: Next) -> Response {
    let given = r.headers().get(header::AUTHORIZATION).and_then(|v| v.as_bytes().strip_prefix(b"Bearer "));
    if token.is_empty() || !given.is_some_and(|g| bool::from(g.ct_eq(token.as_bytes()))) {
        return (StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, "Bearer")], "missing or wrong token\n").into_response();
    }
    next.run(r).await
}

pub fn router(service: Arc<Service>, token: &str) -> Router {
    let private = Router::new()
        .route("/v1/balance", get(async |State(s): App| Json(s.view())))
        .route("/v1/rules", put(async |State(s): App, Json(b): Json<Write>| done(s.set_rules(b.rules, b.version).await)))
        .route("/v1/rules/check", post(check))
        .route("/v1/settings", put(async |State(s): App, Json(b): Json<Limit>| done(s.set_limit(b.limit).await)))
        .route("/v1/way", put(async |State(s): App, Json(b): Json<Way>| done(s.set_way(b.itself, b.from, b.to, b.protected, b.pause).await)))
        .route("/v1/dismiss", post(async |State(s): App, Json(b): Json<Dismiss>| done(s.dismiss(&b.key).await)))
        .route("/v1/restore", post(async |State(s): App| done(s.restore().await)))
        .route_layer(from_fn_with_state(Arc::<str>::from(token), require_token))
        .layer(DefaultBodyLimit::max(256 * 1024));
    Router::new()
        .route("/healthz", get(async |State(s): App| if s.healthy() { (StatusCode::OK, "ok") } else { (StatusCode::SERVICE_UNAVAILABLE, "not looking") }))
        .merge(private)
        .with_state(service)
}

impl IntoResponse for Refusal {
    fn into_response(self) -> Response {
        let (status, message) = match self {
            Self::Bad(m) => (StatusCode::BAD_REQUEST, m),
            Self::Late(m) => (StatusCode::CONFLICT, m),
            Self::Away(m) => (StatusCode::SERVICE_UNAVAILABLE, m),
        };
        (status, Json(json!({ "message": message }))).into_response()
    }
}

fn done(r: Result<(), Refusal>) -> Response {
    r.map_or_else(IntoResponse::into_response, |()| StatusCode::NO_CONTENT.into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Write {
    rules: Vec<Rule>,
    /// The one that was read.
    version: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Limit {
    limit: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Way {
    itself: bool,
    from: Option<u32>,
    to: Option<u32>,
    protected: bool,
    pause: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Dismiss {
    key: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Draft {
    rules: Vec<Rule>,
}

async fn check(State(s): App, Json(b): Json<Draft>) -> Response {
    // With many rules it takes a while, and the rest must go on.
    match tokio::task::spawn_blocking(move || s.preview(b.rules)).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => e.into_response(),
        Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "message": "It could not be worked out" }))).into_response(),
    }
}
