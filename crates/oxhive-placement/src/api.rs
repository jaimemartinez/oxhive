//! Stateless HTTP API without sessions: it only computes on what it receives.
use crate::model::InputError;
use axum::Json;
use axum::Router;
use axum::extract::{DefaultBodyLimit, State, rejection::JsonRejection};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use std::sync::Arc;
use tokio::sync::Semaphore;

pub const MAX_BODY: usize = 16 << 20;
/// Concurrent computations; the rest wait, and `/healthz` always answers.
const PARALLEL: usize = 2;

pub fn router() -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/v1/place", post(|s, b| run(s, b, crate::place)))
        .route("/v1/maintenance", post(|s, b| run(s, b, crate::maintenance)))
        .route("/v1/rebalance", post(|s, b| run(s, b, crate::rebalance)))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(Arc::new(Semaphore::new(PARALLEL)))
}

async fn run<Q, A>(
    State(slots): State<Arc<Semaphore>>,
    body: Result<Json<Q>, JsonRejection>,
    f: fn(Q) -> Result<A, InputError>,
) -> Response
where
    Q: DeserializeOwned + Send + 'static,
    A: Serialize + Send + 'static,
{
    let q = match body {
        Ok(Json(q)) => q,
        Err(e) if e.status() == StatusCode::PAYLOAD_TOO_LARGE => {
            return error(e.status(), format!("the request exceeds {} MiB", MAX_BODY >> 20));
        }
        Err(e) => return error(e.status(), format!("invalid request: {}", e.body_text())),
    };
    let Ok(slot) = slots.acquire_owned().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "shutting down".into());
    };
    // The slot travels with the computation: if the client leaves, it stays taken until done.
    let done = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        f(q).map(|a| Json(a).into_response())
    });
    match done.await {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => error(StatusCode::UNPROCESSABLE_ENTITY, e.0),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "internal computation failure".into()),
    }
}

fn error(status: StatusCode, msg: String) -> Response {
    (status, Json(json!({ "error": msg }))).into_response()
}
