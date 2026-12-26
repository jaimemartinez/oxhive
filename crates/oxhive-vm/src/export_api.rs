//! Machines and disks that somebody takes to another platform. See `manager/export.rs`.

use crate::api::{Accepted, App};
use crate::error::Result;
use crate::manager::NewExport;
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, State},
    http::{HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use serde_json::Value;

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/vms/{id}/export", get(look).post(export))
        .route("/vms/{id}/export/file", get(file))
        .route("/vms/{id}/export/cancel", post(async |State(a): State<App>, Path(id): Path<u32>| a.manager.cancel_export(id).map(|_| StatusCode::NO_CONTENT)))
}

async fn look(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(app.manager.export_view(id).await?))
}

async fn export(State(app): State<App>, Path(id): Path<u32>, Json(new): Json<NewExport>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("export", Some(id), move |m| async move { m.export(id, new).await }))
}

/// Its name is made of safe characters, and the browser is told how long it is: it knows then if
/// something is missing.
async fn file(State(app): State<App>, Path(id): Path<u32>) -> Result<Response> {
    let out = app.manager.fetch_export(id)?;
    let (name, size) = (HeaderValue::from_str(&format!("attachment; filename=\"{}\"", out.name))?, out.size);
    let mut res = Response::new(Body::from_stream(out.stream()));
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    h.insert(header::CONTENT_DISPOSITION, name);
    h.insert(header::CONTENT_LENGTH, size.into());
    Ok(res)
}
