//! Changing the version of Oxhive on this node. `oxhive-update` does it, and goes on while this module
//! is restarted. The design is in docs/UPDATES.md.

use crate::api::App;
use crate::audit::note;
use crate::error::{Error, Result};
use crate::manager::unread::SERVICES;
use crate::rollout;
use axum::{Json, Router, body::{Body, Bytes}, extract::{DefaultBodyLimit, Query, State}, http::StatusCode, routing::{get, post, put}};
use futures_util::StreamExt;
use oxhive_update::client;
use oxhive_update::proto::{Ask, Fault, MAX_PACKAGE, Release, Status};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::io::Read;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::sync::mpsc;

/// Checking a package takes a while on a slow drive.
const LIMIT: Duration = Duration::from_secs(180);

/// What arrives from the network, for who reads and waits.
struct Arriving(mpsc::Receiver<Bytes>, Bytes);

impl Read for Arriving {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        while self.1.is_empty() {
            match self.0.blocking_recv() {
                Some(b) => self.1 = b,
                None => return Ok(0),
            }
        }
        let n = out.len().min(self.1.len());
        out[..n].copy_from_slice(&self.1.split_to(n));
        Ok(n)
    }
}

async fn ask<T: DeserializeOwned + Send + 'static>(app: &App, ask: Ask, mut package: impl Read + Send + 'static, limit: Duration) -> std::result::Result<T, Fault> {
    let socket = app.manager.update_service();
    tokio::task::spawn_blocking(move || client::ask(&socket, &ask, &mut package, limit)).await.unwrap_or_else(|e| Err(Fault::Failed(e.to_string())))
}

fn said(f: Fault) -> Error {
    let m = f.to_string();
    let mut c = m.chars();
    Error::conflict(c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect::<String>()))
}

/// To be merged with the routes that need a session.
pub fn bridge() -> Router<App> {
    Router::new()
        .route("/updates", get(status))
        .route("/updates/package", put(upload).layer(DefaultBodyLimit::disable()).delete(discard))
        .route("/updates/start", post(start))
        .route("/updates/back", post(back))
        .route("/updates/nodes", post(rollout::start).delete(rollout::stop))
}

/// `state` is `ok`, `absent` (nothing updates this node) or `error`.
async fn status(State(app): State<App>) -> Json<Value> {
    Json(match ask::<Status>(&app, Ask::Status {}, std::io::empty(), Duration::from_secs(10)).await {
        Ok(s) => json!({ "state": "ok", "data": s, "unread_by_previous": match &s.previous { Some(p) => Some(not_read_by(&app, p).await), None => None }, "running": env!("CARGO_PKG_VERSION"), "nodes": rollout::view(&app) }),
        Err(Fault::Absent(m)) => json!({ "state": "absent", "message": m, "running": env!("CARGO_PKG_VERSION") }),
        Err(e) => json!({ "state": "error", "message": e.to_string(), "running": env!("CARGO_PKG_VERSION") }),
    })
}

/// `known` is false if that version does not say what it understands: then little can be said.
/// `services` are the ones of several machines that it would not give; null if they cannot be known. `exits` are the same of
/// the rules for what leaves the machines. Those in `held`
/// could not move while they run, and those in `plainer` would be without some of their limits or guarantees.
async fn not_read_by(app: &App, version: &Release) -> Value {
    let services = if version.machines.iter().any(|w| w == SERVICES) { Some(vec![]) } else { crate::networks::given(app).await };
    let known = !version.machines.is_empty();
    json!({ "known": known, "machines": if known { app.manager.too_new_for(&version.machines) } else { vec![] }, "services": services, "exits": app.manager.exits_lost_by(&version.machines).await,
        "plainer": if known { app.manager.plainer_for(&version.machines) } else { vec![] }, "suspended": app.manager.lost_by(&version.machines), "held": app.manager.held_by(&version.machines), "roles": app.auth.unknown_to(&version.machines), "copied": app.manager.copies_lost_by(&version.machines) })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Package {
    /// Its bytes, to know that it arrived whole.
    size: u64,
    /// The text of its .minisig file.
    signature: String,
}

async fn upload(State(app): State<App>, Query(p): Query<Package>, body: Body) -> Result<Json<Release>> {
    free(&app)?;
    if p.size > MAX_PACKAGE || p.signature.len() > 2000 {
        return Err(Error::bad("That is not a package of Oxhive with its signature"));
    }
    // Kept here too, to give it to the other nodes. Those before are of no use any more.
    let dir = rollout::folder(&app);
    let _ = tokio::fs::remove_dir_all(&dir).await;
    tokio::fs::create_dir_all(&dir).await?;
    let part = dir.join("part");
    let mut copy = tokio::fs::File::create(&part).await?;
    let (send, arrive) = mpsc::channel(8);
    let work = ask::<Release>(&app, Ask::Put { size: p.size, signature: p.signature.clone() }, Arriving(arrive, Bytes::new()), LIMIT);
    let feed = async move {
        let mut stream = body.into_data_stream();
        let mut kept = 0;
        // If it is cut, the service sees that it is not whole.
        while let Some(Ok(b)) = stream.next().await {
            kept += b.len() as u64;
            if kept > p.size || copy.write_all(&b).await.is_err() || send.send(b).await.is_err() { break }
        }
        let _ = copy.sync_all().await;
        // What is left is read and forgotten, so that the browser gets the reason.
        drop(send);
        while let Some(Ok(_)) = stream.next().await {}
    };
    let (r, ()) = tokio::join!(work, feed);
    let r = match r {
        Ok(r) => r,
        Err(e) => {
            let _ = tokio::fs::remove_dir_all(&dir).await;
            return Err(said(e));
        }
    };
    let name = plain(&r.version)?;
    tokio::fs::write(dir.join(format!("{name}.minisig")), &p.signature).await?;
    tokio::fs::rename(&part, dir.join(format!("{name}.deb"))).await?;
    note("version", r.version.as_str());
    Ok(Json(r))
}

/// A version that can be the name of a file.
pub fn plain(version: &str) -> Result<&str> {
    let good = !version.is_empty() && version.len() < 100 && !version.starts_with('.') && version.bytes().all(|b| b.is_ascii_alphanumeric() || b".+~-".contains(&b));
    good.then_some(version).ok_or_else(|| Error::bad("That is not a version"))
}

/// For the address of a request.
pub fn quoted(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

/// The package that is here is the one that the other nodes are getting.
fn free(app: &App) -> Result<()> {
    if rollout::busy(app) { Err(Error::conflict("Several nodes are being updated with the version that is here")) } else { Ok(()) }
}

async fn discard(State(app): State<App>) -> Result<StatusCode> {
    free(&app)?;
    let _ = tokio::fs::remove_dir_all(rollout::folder(&app)).await;
    ask::<()>(&app, Ask::Drop {}, std::io::empty(), LIMIT).await.map_err(said)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartUpdate {
    version: String,
    /// It is known that there is no way back, because the format of the data changes.
    #[serde(default)]
    no_return: bool,
}

async fn start(State(app): State<App>, Json(b): Json<StartUpdate>) -> Result<StatusCode> {
    ask::<()>(&app, Ask::Start { version: b.version, no_return: b.no_return }, std::io::empty(), LIMIT).await.map_err(said)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReturnTo {
    version: String,
}

async fn back(State(app): State<App>, Json(b): Json<ReturnTo>) -> Result<StatusCode> {
    ask::<()>(&app, Ask::Back { version: b.version }, std::io::empty(), LIMIT).await.map_err(said)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_arrives_in_pieces_is_read_whole() {
        let (send, arrive) = mpsc::channel(8);
        for b in ["ab", "", "cde"] {
            send.blocking_send(Bytes::from(b)).unwrap();
        }
        drop(send);
        let mut out = String::new();
        Arriving(arrive, Bytes::new()).read_to_string(&mut out).unwrap();
        assert_eq!(out, "abcde");
        assert_eq!(said(Fault::Refused("it is old".into())).to_string(), "It is old");
    }
}
