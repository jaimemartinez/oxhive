//! HTTP API, only on this machine and with a token: `oxhive-vm` decides who may ask what.

use crate::service::Service;
use crate::store::Settings;
use crate::whatif::Question;
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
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
        .route("/v1/advice", get(advice))
        .route("/v1/costs", get(async |State(s): App| Json(s.costs())))
        .route("/v1/what-if", post(what_if))
        .route("/v1/price", post(async |State(s): App, Json(q): Json<Sizes>| Json(s.price(&q.machines))))
        .route("/v1/advice/{key}/dismiss", post(dismiss).delete(async |State(s): App, Path(key): Path<String>| done(s.restore(&key))))
        .route("/v1/settings", put(async |State(s): App, Json(new): Json<Settings>| done(s.set(new))))
        .route("/v1/refresh", post(async |State(s): App, Json(r): Json<Refresh>| {
            s.refresh(r.vm);
            StatusCode::NO_CONTENT
        }))
        .route("/v1/report", get(report))
        .route_layer(from_fn_with_state(Arc::<str>::from(token), require_token))
        .layer(DefaultBodyLimit::max(256 * 1024));
    Router::new()
        .route("/healthz", get(async |State(s): App| if s.healthy() { (StatusCode::OK, "ok") } else { (StatusCode::SERVICE_UNAVAILABLE, "not looking") }))
        .merge(private)
        .with_state(service)
}

fn done(r: Result<(), String>) -> Response {
    match r {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(m) => refuse(m),
    }
}

fn refuse(message: String) -> Response {
    (StatusCode::BAD_REQUEST, Json(json!({ "message": message }))).into_response()
}

#[derive(Deserialize)]
struct Sizes {
    machines: Vec<crate::cost::Size>,
}

#[derive(Deserialize)]
struct Refresh {
    vm: Option<u32>,
}

#[derive(Deserialize)]
struct Dismiss {
    by: String,
    #[serde(default)]
    reason: String,
}

/// With `fresh`, it looks again before answering.
#[derive(Deserialize)]
struct Sight {
    #[serde(default)]
    fresh: bool,
}

async fn advice(State(s): App, Query(q): Query<Sight>) -> Json<Value> {
    if q.fresh {
        s.fresh().await;
    }
    Json(s.view())
}

async fn dismiss(State(s): App, Path(key): Path<String>, Json(d): Json<Dismiss>) -> Response {
    done(s.dismiss(&key, &d.by, &d.reason))
}

async fn what_if(State(s): App, Json(q): Json<Question>) -> Response {
    s.fresh().await;
    // With many machines it takes a while, and the rest must go on.
    match tokio::task::spawn_blocking(move || s.ask(&q)).await {
        Ok(Ok(a)) => Json(a).into_response(),
        Ok(Err(m)) => refuse(m),
        Err(_) => refuse("The answer could not be worked out".into()),
    }
}

#[derive(Deserialize)]
struct Which {
    what: String,
}

async fn report(State(s): App, Query(q): Query<Which>) -> Response {
    match s.report(&q.what) {
        Some(text) => ([(header::CONTENT_TYPE, "text/csv; charset=utf-8")], text).into_response(),
        None => refuse("There is no such report, or nothing was read yet".into()),
    }
}
