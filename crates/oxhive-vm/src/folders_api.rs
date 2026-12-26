//! Folders of the node inside the machines. See `manager/folders.rs`.

use crate::api::{Accepted, App};
use crate::audit_api::{Of, clashes, theirs};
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
    /// Those that you were shown. With them, what others changed since is kept, and only a folder that both
    /// changed is refused, with 409 and the same answer as the settings of a machine.
    #[serde(default)]
    seen: Option<Vec<SharedFolder>>,
}

async fn look(State(app): State<App>, Path(id): Path<u32>) -> Result<Json<Value>> {
    Ok(Json(app.manager.folders_view(id).await?))
}

async fn change(State(app): State<App>, Path(id): Path<u32>, Json(new): Json<NewFolders>) -> Result<Accepted> {
    app.manager.view(id)?;
    check_folders(&new.folders)?;
    let mut others = vec![];
    if let Some(seen) = &new.seen {
        let now = app.manager.folders_in_front(id)?;
        let (all, joined) = crate::join::folders(seen, &now, &new.folders);
        if let Some(no) = clashes(&app, Of::Machine(id), &joined, now, all).await {
            return Ok(no);
        }
        others = theirs(&app, Of::Machine(id), &joined).await;
    }
    let (status, mut answer) = app.run("share folders with", Some(id), move |m| async move { m.join_folders(id, new.seen, new.folders).await });
    if !others.is_empty() {
        answer["theirs"] = others.into();
    }
    Ok((status, answer))
}
