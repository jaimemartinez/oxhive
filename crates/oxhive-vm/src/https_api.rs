//! The HTTPS certificate of this node: what it is, and asking the authority for another one.

use crate::api::{Accepted, App};
use crate::error::{Error, Result};
use crate::tasks::now;
use crate::tls::Certs;
use axum::{Extension, Json, extract::State};
use serde_json::Value;
use std::sync::Arc;

/// Only there if this node serves HTTPS itself.
type Https = Option<Extension<Arc<Certs>>>;

pub async fn view(https: Https) -> Json<Value> {
    Json(https.map_or(Value::Null, |Extension(c)| c.view(now() as i64)))
}

pub async fn renew(State(app): State<App>, https: Https) -> Result<Accepted> {
    let Extension(certs) = https.ok_or_else(|| Error::conflict("This node does not serve HTTPS"))?;
    let asking = certs.ask_now(now() as i64)?;
    Ok(app.run("ask for an HTTPS certificate", None, move |_| asking))
}
