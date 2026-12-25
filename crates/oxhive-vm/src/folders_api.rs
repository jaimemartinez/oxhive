//! Folders of the node inside the machines. See `manager/folders.rs`.

use crate::api::{Accepted, App};
use crate::error::Result;
use crate::model::{SharedFolder, check_folders};
use axum::{
    Json, Router,
    extract::{Path, State},
    routing::get,
};
use serde::Deserialize;
use serde_json::Value;

pub fn bridge() -> Router<App> {
    Router::new()
        .route("/vms/{id}/folders", get(look).put(change))
}

/// All that it will have: whichever is not here is taken away.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewFolders {
    folders: Vec<SharedFolder>,
}

async fn look(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(app.manager.folders_view(id).await?))
}

async fn change(State(app): State<App>, Path(id): Path<u32>, Json(new): Json<NewFolders>) -> Result<Accepted> {
    app.manager.view(id)?;
    check_folders(&new.folders)?;
    Ok(app.run("share folders with", Some(id), move |m| async move { m.set_folders(id, new.folders).await }))
}
