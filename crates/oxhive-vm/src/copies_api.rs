//! The routes of the copies of a machine that is running. Those of one that is off are in `api.rs`.

use crate::api::{Accepted, App};
use crate::audit::note;
use crate::error::Result;
use crate::manager::{NewCopies, door};
use crate::users_api::modest;
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::post,
};
use serde_json::Value;

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/vms/{id}/copies", post(make))
        .route("/vms/{id}/copies/separate", post(separate_all))
        .route("/vms/{id}/separate", post(separate))
}

async fn make(State(app): State<App>, Path(id): Path<u32>, Json(b): Json<NewCopies>) -> Result<Accepted> {
    app.manager.view(id)?;
    let modest = modest();
    let action = format!("copy as it is now to {}", b.name.escape_debug());
    Ok(app.run(&action, Some(id), move |m| async move {
        let (made, said) = m.copy_running(id, b, modest).await?;
        note("new", if let [one] = made[..] { Value::from(one) } else { Value::from(made) });
        let all: Vec<String> = [Some(said).filter(|s| !s.is_empty()), door::protected()].into_iter().flatten().collect();
        Ok::<_, crate::error::Error>(Some(all.join(". ")).filter(|s| !s.is_empty()))
    }))
}

async fn separate(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("separate from the machine that it was copied from", Some(id), move |m| async move { m.separate(id).await }))
}

async fn separate_all(State(app): State<App>, Path(id): Path<u32>) -> Result<Accepted> {
    app.manager.view(id)?;
    Ok(app.run("separate its copies", Some(id), move |m| async move { m.separate_copies(id).await }))
}
